# Sticky Session MVP — 执行计划

## 顺序依赖

1. **store.rs**（存储原语）→ 2. **config.rs**（配置）→ 3. **route_debug.rs**（选路集成，依赖前两者）→ 4. **gateway handlers**（接入）→ 5. **example.yaml** → 6. **测试与验证**。

## Checklist

### C1 — ProxyStore：sticky lease 存储原语（`crates/proxy-core/src/store.rs`）
- [ ] 新增 key 构造：`pub fn sticky_lease_key(client_ip: &str) -> String` → `format!("sticky:lease:{client_ip}")`（放 `gateway_proxy_cooldown_key` 附近，遵循现有 key 前缀约定）。
- [ ] `pub async fn get_sticky_lease(&self, client_ip: &str) -> anyhow::Result<Option<String>>`：Redis `GET`；**Redis 错误 fail-open 返回 `Ok(None)`**（不阻断选路，log 后返回 None）。
- [ ] `pub async fn set_sticky_lease(&self, client_ip: &str, dedup_key: &str, ttl_secs: u64) -> anyhow::Result<()>`：`SET key value EX ttl`（幂等，用于首次写 + 滑动续期）。Redis 错误仅 log 不 panic。
- [ ] `pub async fn del_sticky_lease(&self, client_ip: &str) -> anyhow::Result<()>`：`DEL`。Redis 错误仅 log。
- [ ] 单测：`sticky_lease_set_get_roundtrip`（SET 后 GET 回 value + TTL 非 -1）、`sticky_lease_delete`（DEL 后 GET None）。参考现有 `store.rs` 测试模式。

### C2 — 配置面（`crates/proxy-core/src/config.rs`）
- [ ] 新增 `StickySessionSettings`（`enabled: bool` default false，`ttl_secs: u64` default 300 via `default_sticky_ttl`），放在 `GatewaySettings` 前/后。
- [ ] `GatewaySettings` 增加 `#[serde(default)] pub sticky_session: StickySessionSettings`。
- [ ] `default_sticky_ttl()` 返回 `300u64`（与 `GATEWAY_FAILURE_COOLDOWN_SECS` 注释交叉引用）。

### C3 — 选路集成（`crates/proxy-core/src/route_debug.rs`）
- [ ] `StickyContext<'a> { pub client_ip: &'a str }` 结构。
- [ ] `UpstreamSelector` 增加字段 `sticky_settings: StickySessionSettings`（`new`/`with_metrics` 签名扩展，默认用 `StickySessionSettings::default()`）。
- [ ] `pub async fn select_sticky(&self, host: &str, protocol: &str, ctx: Option<StickyContext<'_>>) -> RouteSelection`：当 `ctx.is_some() && self.sticky_settings.enabled` 时启用 sticky，否则等价 `select_with_trace`。
- [ ] FreePool exit 解析（`resolve_exit`）增加 sticky 分支，流程见 design §3.2：
  - 候选获取后，读 lease；命中且在候选 → 置首位；命中但不在候选 → 视为无绑定；无绑定 → 首个候选写 lease（TTL=settings）。
  - 只在 `resolve_exit` 内做，Direct/WARP/Xray/NoProxy 分支不动。
- [ ] `pub async fn record_upstream_attempt_sticky(&self, upstream: &Upstream, status: GatewayAttemptStatus, ctx: Option<StickyContext<'_>>)`：复用 `record_upstream_attempt` 逻辑；新增 `Failure && Proxy && ctx` → `del_sticky_lease`（fail-open）。
- [ ] tracing：`sticky.hit` / `sticky.reason`（new/refresh/released）/ `sticky.client_ip` / `sticky.bound`。若 `GatewayRouteMetrics` 扩展成本低则加计数，否则仅 tracing（design §4 允许）。
- [ ] 单测（参考 `route_debug.rs` 现有 `#[cfg(test)] mod tests` 模式）：
  - `sticky_lease_hit_reroutes_to_bound_node`
  - `sticky_lease_miss_writes_new_lease`
  - `sticky_bound_node_absent_falls_back`
  - `sticky_disabled_noop`
  - Direct/WARP/Xray 在 sticky 开启下 exits 不变（回归）
- [ ] 需要可注入的 store 测试替身：检查 `route_debug.rs` 现有测试是否已有假 store 帮手；无则补一个最小内存 stub（实现 `get_sticky_lease`/`set_sticky_lease`/`del_sticky_lease` + 候选提供）。

### C4 — Gateway handler 接入
- [ ] `crates/proxy-gateway/src/http_connect.rs`：两处 `select_with_trace(host, "http")` 改 `select_sticky(host, "http", ctx)`，ctx 来自 `stream.peer_addr()`；失败回调改 `record_upstream_attempt_sticky`。
- [ ] `crates/proxy-gateway/src/socks5.rs`：`select_with_trace(host, "socks5")` 同样改造。
- [ ] handler 只传 ctx，**不判断 enabled**（开关收敛 selector 侧，design §3.4）。

### C5 — 配置示例（`config/settings.example.yaml`）
- [ ] `gateway:` 段补 `sticky_session:` 注释示例（默认关闭 + ttl 300），标注为实验性。

### C6 — 验证
- [ ] `cargo build` 通过。
- [ ] `cargo test` 全量零失败（含新增单测 + 现有回归）。
- [ ] `cargo clippy -- -D warnings` 零警告。
- [ ] `cargo fmt` 格式一致。

## Review Gates
- 每完成一个 C 步骤跑 `cargo check`（或 `cargo build`），确保不积累编译错误。
- C3 完成前跑 `cargo test -p proxy-core`，验证选路逻辑无回归。
- 提交前全量 `cargo test` + clippy + fmt。

## Rollback 点
- 每个 C 步骤独立可回退（git 未提交状态可 `git checkout` 单文件）。
- 若 sticky 集成破坏现有选路，删除 C3 的 sticky 分支 + C4 handler 改动即可回到原行为（enabled 默认 false 也保证零影响）。

## 参考
- PRD：`prd.md`（决策 S1-S5, D1-D3）
- 设计：`design.md`（§2 存储、§3 选路集成、§6 测试）
- Spec：`proxy-core` 与 `proxy-gateway` 的 `error-handling.md` / `quality-guidelines.md` / `logging-guidelines.md`（见 jsonl）
