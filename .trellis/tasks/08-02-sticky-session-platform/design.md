# Sticky Session MVP — 技术设计

## 1. 设计目标与范围

在现有 `UpstreamSelector` 选路链路上加入**源 IP → 固定池节点**的粘滞能力（MVP），lease 存 Redis + TTL + 滑动续期。不引入多平台/认证/出口 IP 探测。

范围边界（来自 PRD S1/S5）：
- 只影响 **FreePool exit**（池代理）。
- Direct / WARP / Xray / NoProxy 路径不变。
- `sticky.enabled=false`（默认）时行为与现状完全一致。

## 2. 数据模型与存储

### 2.1 Redis key
```
sticky:lease:{client_ip}   →   {proxy_dedup_key}
```
- `client_ip`：TCP peer 源 IP 字符串（`std::net::IpAddr::to_string()`）。
- value：proxy `dedup_key`（PRD D3），形如 `http:1.2.3.4:8080`（`models.rs` `dedup_key()` 已提供，协议前缀 + host:port）。
- TTL：默认 300s（PRD D2）。滑动续期 = 每次命中后重新 `SET` 同值 + 刷新过期时间。

### 2.2 存储层（`store.rs`）
在 `ProxyStore` 新增一组方法，遵循现有 key 前缀 + fail-open 错误风格：

```rust
// 查询 lease；Redis 错误返回 Ok(None)（fail-open，不阻断选路）
pub async fn get_sticky_lease(&self, client_ip: &str) -> anyhow::Result<Option<String>>;

// 设置或刷新 lease（覆盖写 + TTL）
pub async fn set_sticky_lease(&self, client_ip: &str, dedup_key: &str, ttl_secs: u64) -> anyhow::Result<()>;

// 删除 lease（绑定节点失败切换时清旧绑定）
pub async fn del_sticky_lease(&self, client_ip: &str) -> anyhow::Result<()>;
```

实现用 Redis 原语：`GET` / `SET key value EX ttl` / `DEL`。`set_sticky_lease` 的"刷新"即无条件 `SET ... EX`（幂等续期，符合 PRD D1"命中即续"）。

### 2.3 配置面（`config.rs` + `settings.example.yaml`）
`GatewaySettings` 增加子结构：

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StickySessionSettings {
    #[serde(default)]
    pub enabled: bool,            // 默认 false
    #[serde(default = "default_sticky_ttl")]
    pub ttl_secs: u64,            // 默认 300
}
```

`GatewaySettings` 增加 `#[serde(default)] pub sticky_session: StickySessionSettings`。`settings.example.yaml` 的 `gateway:` 段补上注释示例（默认关闭）。

## 3. 选路集成（`route_debug.rs`）

### 3.1 接口扩展
为不破坏现有 `select(host, protocol)` / `select_with_trace(host, protocol)` 契约，新增 sticky 感知的入口，内部复用核心逻辑：

```rust
pub struct StickyContext<'a> {
    pub client_ip: &'a str,
}

impl UpstreamSelector {
    /// 带 sticky 上下文的选路；client_ip 为 None 时等价于 select_with_trace。
    pub async fn select_sticky(&self, host: &str, protocol: &str, ctx: Option<StickyContext<'_>>)
        -> RouteSelection;
}
```

`select_sticky` 内部走与 `select_with_trace` 相同的 plan 构建 + exit 解析，仅当 `ctx` 提供且 `sticky.enabled` 时，在 **FreePool exit 解析**环节注入 sticky 逻辑。

### 3.2 FreePool exit 的 sticky 解析（核心流程）

在 `resolve_exit(FreePool, ...)` 的候选获取后：

```
candidates = try_pool_candidates(protocol, FREE_POOL_CANDIDATE_LIMIT, host)   // 现有逻辑
if sticky_enabled && ctx.is_some():
    lease_key = ctx.client_ip
    bound = store.get_sticky_lease(lease_key).await          // fail-open → None
    if let Some(bound_key) = bound:
        // 绑定节点在候选且可用 → 提到候选首位（粘滞命中）
        if candidates.iter().any(|p| p.dedup_key() == bound_key):
            candidates.retain(|p| p.dedup_key() != bound_key)
            candidates.insert(0, bound_proxy)
        else:
            // 绑定节点已不在候选（下线/失效）→ 视为无 lease，重新绑定
            bound = None
    if bound.is_none():
        // 无绑定：候选首个命中后写 lease（TTL 起步）
        if let Some(first) = candidates.first():
            store.set_sticky_lease(lease_key, first.dedup_key(), ttl).await  // fail-open
```

续期：上述"粘滞命中"分支已走 `set_sticky_lease`（刷新 TTL），满足 PRD D1"命中即续"。

**注意**：`resolve_exit` 当前返回 `ResolvedExit`，无 store/selector 之外副作用。sticky 需要读写 lease，因此 `resolve_exit` 需能访问 `self.store` 与 `self.sticky_settings`——它已是 `&self` 方法，可直接访问。需给 `UpstreamSelector` 增加 `sticky_settings` 字段。

### 3.3 失败切换（`record_upstream_attempt`）

现有 `record_upstream_attempt(upstream, Failure)` 已把失败的池节点写入 cooldown（`pool_proxy_failed_until` + Redis）。sticky 只需在其基础上**同步清掉该 client 的 lease**，让下一轮重新绑定。

```rust
// record_upstream_attempt 增加可选 sticky_ctx 参数，或新方法：
pub async fn record_upstream_attempt_sticky(&self, upstream, status, ctx: Option<StickyContext>) {
    // 现有逻辑不变
    // 新增：status==Failure && upstream 是 Proxy && ctx 存在
    //   → store.del_sticky_lease(ctx.client_ip)   // fail-open
}
```

这样失败后：cooldown 挡住旧节点 → 下一请求 FreePool 无绑定 → 候选首个（不再含冷却节点）→ 重新写 lease。实现 PRD S3"失败即换 + 更新 lease"。

### 3.4 Gateway handler 接入（`http_connect.rs` / `socks5.rs`）

两个 handler 均在持有 `TcpStream` 时调用 selector。接入点：

```rust
let client_ip = stream.peer_addr().ok().map(|addr| addr.ip().to_string());
// ctx 只表达"有客户端身份可用"；sticky.enabled 开关只在 selector 内部判断，
// 避免 handler 与 selector 两处开关不一致。
let ctx = client_ip.as_deref().map(|ip| StickyContext { client_ip: ip });
let selection = selector.select_sticky(host, protocol, ctx.as_ref()).await;
```

- **开关收敛到 selector 侧**：`select_sticky` / `record_upstream_attempt_sticky` 内部读取 `self.sticky_settings.enabled`，为 false 时走与 `select_with_trace` 完全等价的路径。handler 只负责传 `ctx`（可为 None），不判断 enabled。
- 各 handler 已持有 `Arc<UpstreamSelector>`，selector 内部持配置开关。
- 失败回调处改用 `record_upstream_attempt_sticky`。

## 4. 可观测（R5）

`route_debug.rs` 增加 structured tracing（log + 计数），低 cardinality：
- `tracing::debug!` 或 `info!`：`sticky.client_ip`、`sticky.hit`（bool）、`sticky.bound`（dedup_key，可选）、`sticky.reason`（new/refresh/released）。
- 可选的 Prometheus 计数：`sticky_lease_{hit,new,refresh,release}_total`（若现有 metrics 结构易接；否则 MVP 仅 tracing）。实现时看 `GatewayRouteMetrics` 是否适合扩展，不适合就只做 tracing，并在 design 注明。

## 5. 错误处理与兼容性

| 场景 | 处理 |
|------|------|
| Redis GET 失败 | fail-open：`Ok(None)`，走无 lease 路径，不阻断选路 |
| Redis SET/DEL 失败 | fail-open：仅 log，不影响本次选路结果 |
| sticky.enabled=false | 不构造 ctx，走原 `select_with_trace` 完全等价路径 |
| 绑定节点已下线/冷却 | retain 后找不到 → 视为无 lease 重新绑定 |
| client_ip 获取失败（peer_addr 错误） | `None` → 等同无 sticky |

## 6. 测试策略

### 单元测试（`route_debug.rs` 内）
- `sticky_lease_hit_reroutes_to_bound_node`：候选含绑定节点 → 命中并置首位。
- `sticky_lease_miss_writes_new_lease`：无绑定 → 首个候选写 lease。
- `sticky_bound_node_absent_falls_back`：绑定节点不在候选 → 重新绑定首个。
- `sticky_disabled_noop`：关闭时候选顺序不变。
- Direct/WARP/Xray 路径在 sticky 开启时仍按原 exits 解析（回归）。

> 注：`try_pool_candidates` / `resolve_exit` 依赖 store 返回候选。单测可用一个轻量 fake store 或对 store 方法做内存 stub（现有测试风格，看 `route_debug.rs` 是否有可复用的测试 store 帮手）。

### Store 单测（`store.rs` 内）
- `sticky_lease_set_get_roundtrip`：SET 后可 GET 回，TTL 生效（检查 `TTL` 命令返回值非 -1）。
- `sticky_lease_delete`：DEL 后 GET 为 None。

### 集成（可选，视测试基建）
- 若现有 gateway 测试有内存/假 store 集成模式，补一条"同 client_ip 两次 select → 同一 dedup_key"。

## 7. 边界与已知局限

- NAT 后共享公网 IP 的客户端互相挤占 lease（PRD Tradeoff）。
- "命中即续"导致拨号失败也会刷新 TTL；下轮失败切换才纠正（PRD D1 接受）。
- 只影响 FreePool；若未来需要池代理之外也粘滞，需扩展 `Upstream`/exit 语义。

## 8. 文件变更清单

| 文件 | 变更 |
|------|------|
| `crates/proxy-core/src/store.rs` | +3 方法（get/set/del sticky lease）|
| `crates/proxy-core/src/config.rs` | +`StickySessionSettings`、`GatewaySettings.sticky_session`、default fn |
| `crates/proxy-core/src/route_debug.rs` | `UpstreamSelector` +sticky 字段；`select_sticky`、`record_upstream_attempt_sticky`、`resolve_exit` sticky 分支；tracing/计数 |
| `crates/proxy-gateway/src/http_connect.rs` | 改用 `select_sticky` + sticky 失败回调 |
| `crates/proxy-gateway/src/socks5.rs` | 同上 |
| `config/settings.example.yaml` | gateway 段补 sticky 注释示例 |
| 测试 | `store.rs` + `route_debug.rs` 新增单测 |
