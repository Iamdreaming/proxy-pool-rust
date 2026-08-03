# WARP 自动注册与 sing-box 配置生成 — 技术设计

## 1. 架构概览

proxy-pool(Rust)接管 WARP 出口的完整生命周期:**注册 → 生成 sing-box 配置 → 通过 Docker API 编排 warp-N 容器 → 健康检查 → 接入现有 WarpBalancer**。

```
proxy-server 启动
  └─ WarpOrchestrator (新增, proxy-core/src/warp/orchestrator.rs)
       ├─ 加载持久化账号 state (deploy/warp/accounts/<id>.json)
       │   缺失/失效 → WarpRegistrar::register() 重新注册
       ├─ SingboxConfigGen::generate(account, socks5_port) → config.json
       ├─ Docker (bollard, /var/run/docker.sock) ensure 容器:
       │     image: sagernet/sing-box:<tag>
       │     cmd: run -c /etc/sing-box/config.json
       │     mount: 生成的 config.json
       │     network: compose 默认网络(按名访问)
       ├─ 更新共享 Arc<RwLock<Vec<WarpInstance>>>  ← WarpBalancer 直读
       └─ 周期 reconcile(复用 health.rs 失败阈值)
              持续不健康 → 重新注册新账号 + 重建容器
```

网关侧无改动:WarpBalancer 继续 round-robin healthy 实例,实例来源由静态配置改为 orchestrator 动态写入。

## 2. 模块边界(扩展 proxy-core/src/warp/)

WARP 模型/均衡器/健康检查已在 `proxy-core/src/warp/`(balancer.rs, health.rs, models)。**就地扩展**,不新建独立 crate(避免拆散 WARP 逻辑、避免新 crate 的 workspace 接线)。

新增子模块:

| 文件 | 职责 | 对照 proxy-xray |
|------|------|-----------------|
| `warp/register.rs` | WARP API 注册(X25519 密钥对 + Cloudflare API)→ `WarpAccount` | — (无 xray 对应) |
| `warp/account.rs` | `WarpAccount` 模型 + 持久化(load/save to `deploy/warp/accounts/<id>.json`) | models.rs |
| `warp/config_gen.rs` | `WarpAccount` → sing-box config.json(JSON 模板) | config_gen.rs |
| `warp/orchestrator.rs` | bollard 编排 warp-N 容器 + reconcile 循环 + 写入共享 instances | process.rs + outbound_sync.rs |
| `warp/health.rs` | 现有,扩展触发"重新注册"信号 | — |

`warp.rs` 增加 `pub mod register; pub mod account; pub mod config_gen; pub mod orchestrator;`。

## 3. 数据契约

### 3.1 WARP 注册 API(权威来源:`Mon-ius/XTPU/create-cloudflare-warp.sh`,已抓取核实)

```
POST https://api.cloudflareclient.com/v0a2025/reg
Headers:
  Content-Type: application/json
  (可选健壮性 Header: CF-Client-Version, User-Agent — monius 仅 Content-Type 即成功)
Body:
  {
    "tos":   "<UTC 时间戳, chrono 格式 %Y-%m-%dT%H:%M:%S%.3f-02:00>",
    "key":   "<本地 X25519 公钥, 32 字节 base64>",
    "referrer": "<空串或引用者 ID; MVP 空串>"
  }
Response (JSON):
  id          — account id
  token       — token id
  license     — license
  client_id   — base64 编码 3 字节 → sing-box `reserved`
  public_key  — peer(Cloudflare WARP 服务器)公钥 → sing-box `peer_public_key`
  v4          — 客户端 IPv4 → `local_address[0] = v4 + "/32"`
  v6          — 客户端 IPv6 → `local_address[1] = v6 + "/128"`
```

**密钥生成(Rust)**:`x25519-dalek` `SecretKey::random(&mut rng)` → `PublicKey::from(&secret)`;
私钥/公钥各 32 字节,`base64` 编码。私钥不入请求体(只在本地保存 → `private_key`)。

**映射到 sing-box wireguard outbound**:
```
"type": "wireguard",
"server": "engage.cloudflareclient.com",
"server_port": 2408,
"local_address":   [v4 + "/32", v6 + "/128"],
"private_key":     本地私钥 base64,
"peer_public_key": 响应 public_key,
"reserved":        [b0, b1, b2],   // base64-decode(client_id) 的 3 字节
"mtu":             1408
```

### 3.2 WarpAccount 持久化模型

```rust
struct WarpAccount {
    id: u32,                  // 实例 id, 与容器 warp-<id> 对应
    private_key: String,     // 本地 X25519 私钥 base64 (敏感)
    public_key: String,      // 本地公钥 base64 (注册时发送)
    account_id: String,      // 响应 id
    token: String,
    license: String,
    client_id: String,       // base64, 解码得 reserved
    peer_public_key: String, // 响应 public_key
    v4: String,
    v6: String,
    registered_at: i64,      // chrono Utc timestamp
}
```
持久化到 `deploy/warp/accounts/<id>.json`(原子写,同 config.rs 的 temp+replace 模式)。
注册成功的账号**必须落盘**,重启复用,避免反复注册(消耗 WARP 设备配额、IP 变动)。

### 3.3 sing-box 配置模板(生成的 config.json)

MVP 生成**干净最小可用**配置(不复制用户旧 config 的 NextDNS/自定义路由 `52.80.0.0/16` — 那是手调模板,非需求):

```json
{
  "log": { "level": "warn", "timestamp": true },
  "outbounds": [
    { "tag": "Proxy", "type": "wireguard",
      "server": "engage.cloudflareclient.com", "server_port": 2408,
      "local_address": ["<v4>/32", "<v6>/128"],
      "private_key": "<priv>", "peer_public_key": "<peer>",
      "reserved": [b0,b1,b2], "mtu": 1408 },
    { "tag": "direct", "type": "direct" },
    { "tag": "dns-out", "type": "dns" },
    { "tag": "block", "type": "block" }
  ],
  "dns": {
    "servers": [
      { "tag": "cf", "address": "https://1.1.1.1/dns-query", "detour": "Proxy" },
      { "tag": "local", "address": "local", "detour": "direct" }
    ],
    "final": "cf"
  },
  "route": {
    "rules": [
      { "protocol": "dns", "outbound": "dns-out" },
      { "ip_is_private": true, "outbound": "direct" }
    ],
    "final": "Proxy"
  },
  "inbounds": [
    { "type": "mixed", "tag": "mixed-in", "listen": "0.0.0.0",
      "listen_port": <socks5_port>, "sniff": true }
  ]
}
```
说明:`mixed` inbound 同时收 SOCKS5+HTTP;listen `0.0.0.0` 让 proxy-pool 容器经 docker 网络按名访问。DNS 用 Cloudflare DoH 经 WARP 出口(与 validate_target_url 的 cloudflare 一致)。

## 4. Docker 编排契约(bollard)

proxy-pool 运行镜像是 `debian:trixie-slim`,**无 docker CLI** → 必须用 `bollard`(纯 Rust,unix socket HTTP),不能 shell-out(否则要往 proxy-pool 镜像装 docker CLI,违反"不改镜像"目录)。
compose 已为 proxy-pool 挂 `/var/run/docker.sock`(docker-compose.yml:30),socket 现成。

**容器创建参数(对每个 warp-<id>)**:
- `Image`: `sagernet/sing-box:<tag>`(默认 `1.13.15`;国内可达性见 §9)
- `Cmd`: `["run", "-c", "/etc/sing-box/config.json"]`
- `Entrypoint`: 用镜像默认 `["sing-box"]`(`run -c ...` 经 Cmd 传入)
- `HostConfig.Binds`: `<config_dir>/warp-<id>.json:/etc/sing-box/config.json:ro`
- `HostConfig.NetworkMode`: compose 默认网络名(启动时探测/配置注入),便于按容器名访问
- `HostConfig.RestartPolicy`: `unless-stopped`
- `HostConfig.CapAdd`: `NET_ADMIN`(防御性,与 monius 一致;sing-box userspace wireguard 理论不需要,保留以便 ipv6 防火墙场景)
- `HostConfig.Sysctls`: `net.ipv6.conf.all.disable_ipv6=0`(与 monius 一致)
- `Labels`: `{"managed-by": "proxy-pool", "warp-instance-id": "<id>"}` ← orchestrator 藉此识别自有容器,清理失控/孤儿

**reconcile 逻辑**:
1. 列出带 `managed-by=proxy-pool` label 的容器 → 当前实况
2. 与 desired(`warp.auto_register.instances` 数量 + 持久化账号)对账
3. 多余容器 → 删;缺失 → 注册账号 + 写 config + 创建并启动
4. 启动后短暂等待,经 health 检查 SOCKS5;失败超阈值 → re-register + 重建

## 5. 配置 schema(settings.yaml 新增)

```yaml
warp:
  instances: []           # 旧的静态列表:当 auto_register.enabled=false 时仍可用(向后兼容)
  auto_register:
    enabled: true         # 总开关; false 则回退到静态 instances(现状行为)
    instances: 1          # desired 数量; 架构支持 N
    image: "sagernet/sing-box:1.13.15"
    server: "engage.cloudflareclient.com"
    server_port: 2408
    mtu: 1408
    socks5_port_start: 9091   # 实例端口递增分配起点
    config_dir: "deploy/warp/configs"
    accounts_dir: "deploy/warp/accounts"
    network: ""               # docker 网络名; 空自动用默认
    reconcile_interval_sec: 60
    reregister_after_fail_streak: 3   # 健康连续失败几次后重新注册
  # 现有 health_check_* / optimizer 保留(optimizer 仍占位)
```
在 `config.rs` 新增 `WarpAutoRegisterConfig` 结构 + `WarpSettings.auto_register` 字段 + 默认值 + `validate_settings` 端口/路径校验。`get_config`/`update_config` 因此自动支持(已是 serde 透明结构)。

## 6. 与现有 warp-1 / monius 的关系

**替换**:移除 `deploy/docker-compose.yml` 的 `warp-1` 静态服务块(line 57-70)。proxy-pool 启动时由 orchestrator 重建等价容器(名 `warp-1..N`,用官方 sing-box 镜像 + 我们的 config)。
迁移说明写入 `docs/`,操作者升级时:proxy-pool 镜像更新后首次启动,旧 monius warp-1 由 `docker compose down` 移除(或保留但被 orchestrator 创建的同名容器冲突 — 文档明确先 down 旧 warp-1)。

## 7. 生命周期与集成

- proxy-server `main.rs` 启动:若 `warp.auto_register.enabled`,spawn `WarpOrchestrator::run()`(tokio task),与现有 xray supervisor 并列。
- orchestrator 写入共享 `Arc<RwLock<Vec<WarpInstance>>>`(现状 WarpSettings.instances 加载的那个;改为 orchestrator 持有并更新)。
- 现有 `health.rs` 周期检查继续跑;失败计数达 `reregister_after_fail_streak` → 通过 channel/flag 通知 orchestrator re-register 该实例。
- WarpBalancer 无改动,继续消费 healthy 实例的 SOCKS5。
- MCP `warp_status` 可读性地展示 account/容器状态(扩展现有返回;**force re-register 触发器列为可选后续**,非 MVP)。

## 8. 错误处理与防回归

**核心防回归目标**:杜绝"注册失败 → 写出空字段 config → sing-box 启动即崩"。

- `register()` 拿到响应后**严格校验**所有字段非空(public_key、client_id、v4、v6 任一为空 → 返回 `Err`,不生成 config、不创建容器)。这直接修复用户碰到的崩溃根因。
- config_gen 单元测试断言 4 个字段被正确填入、`reserved` 为 3 字节数组。
- docker API 错误(image pull 失败、容器创建/启动失败)→ 记录并保持该实例不 healthy,不污染 WarpBalancer。
- API 非 2xx / 网络失败 → 指数退避重试有限次后放弃(避免对中国网络下偶发失败无限重试)。
- 库代码 `thiserror` 定义 `WarpRegisterError` / `WarpOrchestratorError`;应用层 anyhow。

## 9. 运维考量与回滚

- **镜像可达性**:国内拉 `sagernet/sing-box` 可能慢/受阻(本机测 docker hub 超时,Linux 服务器待验证)。缓解:支持 `auto_register.image` 指定镜像,操作者可换国内镜像代理(如 dockerproxy)或推到 `ghcr.nju.edu.cn`。design 标记此为运维风险,非阻塞 MVP。
- **Docker socket 安全**:proxy-pool 容器持 docker socket,已为现状(optimizer 设计已假设)。orchestrator 只动 `managed-by=proxy-pool` 标签容器,不触碰其它。
- **账号封禁**:WARP 可能封设备。re-register 会拿新身份/IP。account state 文件可手动删除强制重注册。
- **回滚**:设 `warp.auto_register.enabled=false` → 回退到静态 `warp.instances`(monius 行为)。先 `docker compose` 重建旧 monius warp-1,再禁用 auto_register。
- **dev 验证**:遵循 `docs/dev-validation.md`,不 SSH;构建走 GitHub Actions(`docker-build.yml`),GHCR+Watchtower 更新,只读 `warp_status`/HTTP 验证(详见 implement.md)。

## 10. 依赖变更

workspace `Cargo.toml` 新增:
- `x25519-dalek = "2"` (Curve25519/X25519 密钥对; 依赖 curve25519-dalek + rand_core, 与现有 rand 0.9 兼容性需在实现时核对 rand_core 版本)
- `bollard = "0.17"` (Docker API over unix socket)

`crates/proxy-core/Cargo.toml` 新增:
- `base64 = { workspace = true }`
- `x25519-dalek = { workspace = true }`
- `bollard = { workspace = true }`
- (reqwest / chrono / anyhow / thiserror / serde_json 已在)

## 11. 测试策略

- 单元(`#[cfg(test)]` in 各模块):
  - config_gen:字段映射正确性、reserved 3 字节解码、空字段 panic 防御
  - account:round-trip serde + 文件持久化
  - register:用 `mockito`/手写测试 server 模拟 API 响应(含空字段、非 2xx、超时),断言校验与重试
- 集成( gated behind `feature="warp-integ"` 或需 `DOCKER_HOST` 环境,跳过无 docker 环境):
  - orchestrator 端到端:注册 mock 账号 + 真实 bollard 起容器 + health 通过 → 收敛回滚
- happy-path + 关键 error-path 注册失败不写空 config(直接对应用户崩溃场景的回归测试)
- `cargo test` 零失败、`cargo clippy -- -D warnings` 零警告方可提交(项目硬规)

## 12. 关键权衡

- **就 `proxy-core/warp/` 扩展 vs 新建 crate**:选前者。WarpInstance/balancer/health 已在 proxy-core,网关直接消费;拆 crate 会割裂且需 workspace 接线。
- **bollard vs docker CLI shell-out**:选 bollard。proxy-pool 镜像无 docker CLI,shell-out 要改镜像;bollard 纯 Rust 无需改镜像。
- **官方 sing-box 镜像 vs 复用 monius 镜像覆盖 entrypoint**:选官方(用户决策)。彻底脱离 monius 的 shell 注册逻辑,契约清晰("我们出 config,镜像只跑")。代价:引入新镜像依赖 + 国内可达性风险(§9)。
- **生成 config 的 DNS/路由**:MVP 用 Cloudflare DoH 干净默认;用户旧 config 的 NextDNS/`52.80.0.0/16` 自定义路由**列为 MVP 外**(可在后续加 `auto_register.route_rules` 扩展点)。
