# Sticky Session MVP：源 IP → 固定节点选路

## Goal

借鉴 Resin 的粘滞路由（sticky routing）思想，在当前 proxy-pool-rust 落地一个**最小化 MVP**：同一客户端（以源 IP 为标识）在网关选路时优先命中同一个池代理节点，租约（lease）存 Redis 并带 TTL，验证「身份 → 固定节点」链路端到端打通。

**用户价值**：验证 sticky session 机制的可行性与网关集成方式，为后续完整版（Platform + Account 模型、出口 IP 探测、同 IP 故障切换、认证层）打地基。

## Background / Confirmed Facts

| 事实 | 证据 |
|------|------|
| 网关选路入口 `UpstreamSelector::select_with_trace(host, protocol)`，不携带客户端身份 | `route_debug.rs` `select_with_trace` |
| `Upstream` 枚举有 Direct / Proxy / Warp / Xray / WarpChain / NoProxy | `route_debug.rs` |
| 池节点候选来自 `store.get_top_candidates(proto, POOL_TOP_CANDIDATE_POOL, limit)`，FreePool exit 取 top 50 再取前若干 | `route_debug.rs` `try_pool_candidates` + `resolve_exit` |
| 选路是加权候选列表，首个 available 即命中，无固定绑定概念 | `route_debug.rs` `select_with_trace` |
| `Proxy` 模型无出口 IP（egress IP）字段 | `models.rs` `Proxy` struct |
| Redis store 已有 key 前缀约定（`gateway:cooldown:*` 等） | `store.rs` |
| HTTP CONNECT / SOCKS5 两个 gateway handler 都调用 `selector.select_with_trace` | `http_connect.rs:49,179`、`socks5.rs:96` |
| 已有 WARP / Xray / Direct 三类非池出口，均无「固定节点」语义 | `route_debug.rs` |
| Resin 设计：Platform+Account → Lease(platform_id, account, node_hash, egress_ip, expiry) | Resin `DESIGN.md` / `models.go` |

## Product Decisions (locked)

| ID | 决策 |
|----|------|
| **S1** | v1 范围 = 最小 MVP：源 IP → 固定同一池节点；不做多平台/多账号、认证层、出口 IP 探测 |
| **S2** | 客户端标识 = TCP 连接源 IP（`peer_addr`），HTTP CONNECT 与 SOCKS5 统一；NAT 后多客户端共享源 IP 会互相挤占（已知局限，MVP 接受） |
| **S3** | 失败处理 = 失败即换 + 更新 lease：绑定节点拨号失败时走正常 fallback（候选列表内选下一个），同时 lease 更新指向新节点 |
| **S4** | 续期语义 = 滑动续期：每次成功通过 lease 选路即刷新 TTL；活跃客户端持续粘滞，闲置超 TTL 后释放 |
| **S5** | sticky 只作用于 **FreePool exit**（池代理）；Direct / WARP / Xray 无固定节点语义，不参与 |

## Requirements

### R1 — Lease 存储（Redis）
- 新增 lease key：`sticky:lease:{client_ip}` → value 为 proxy `dedup_key`（或等价节点标识）。
- 带 TTL；`get` / `set_with_ttl` / `refresh_ttl` / `delete` 原子操作。
- 遵循现有 `store.rs` 的 key 前缀约定与错误处理风格（Redis 错误 fail-open，不阻断选路）。

### R2 — 网关选路集成（FreePool exit）
- `select_with_trace` 增加可选 sticky 上下文（或新增带 sticky 的等价方法，设计定）。
- FreePool exit 解析时：
  1. 有 lease 且绑定节点在候选且可用 → 该节点作为首选（粘滞命中）。
  2. 无 lease 或绑定节点不可用 → 正常候选首个命中，并把命中节点写入 lease（TTL 起步）。
- 不改变 Direct / WARP / Xray / fallback 现有行为。
- 成功路径续期：选路成功后刷新 lease TTL。

### R3 — 失败切换
- 绑定节点连接失败（`record_upstream_attempt` Failure）时：该节点进入现有 cooldown 机制，选路回退到候选列表内下一个可用节点，lease 更新指向新节点。
- 不得因 sticky 引入新的熔断/重试行为；复用现有 `pool_proxy_failed_until` + Redis cooldown。

### R4 — 配置面
- 新增可序列化开关（如 `gateway.sticky_session.enabled` 默认 false + `ttl_secs` 默认值，设计定具体默认）。
- 关闭时选路行为与现状完全一致（零影响）。
- 旧 YAML 缺省字段时使用默认；不得破坏加载。

### R5 — 可观测
- 至少一条 tracing 日志：sticky 命中 / 新建 / 切换（含 client_ip、lease 命中与否、所选节点）。
- 不得泄露敏感信息；client_ip 为已知运维字段，可记录。

### R6 — 回归与兼容
- 不改变 score 公式、cooldown、premium 路由边界、路由规则表。
- 所有现有 gateway 测试保持通过；新增 sticky 路径的单测 + 集成测试。

## Acceptance Criteria

- [ ] AC1：同一 client_ip 连续两次请求（FreePool 路径）命中同一池节点（集成/单测）
- [ ] AC2：lease 写入 Redis，TTL 生效；`get` 可读回绑定节点（单测）
- [ ] AC3：滑动续期：成功选路后 TTL 刷新（单测，模拟时间或检查 refresh 调用）
- [ ] AC4：绑定节点失败 → 切换下一可用节点 + lease 更新（单测）
- [ ] AC5：`sticky.enabled=false` 时选路结果与现状一致（回归测试）
- [ ] AC6：Direct / WARP / Xray 路径不受影响（回归测试）
- [ ] AC7：`cargo test` 与 `cargo clippy -- -D warnings` 通过

## Out of Scope

- Platform / Account 多租户模型
- 认证层（HTTP Basic / SOCKS5 RFC1929 / Header 提取）
- 出口 IP（egress IP）探测与「同 IP 切换」
- 多端口热重载接入点
- P2C 选路算法
- 管理 API / MCP 工具（lease 列表、手动解绑等）
- 反向代理模式（URL 路由）

## Tradeoff Note（源 IP 作 key）

| 之前 | 之后 |
|------|------|
| 每次请求从 top-50 候选加权挑首个，无固定绑定 | 同源 IP 优先命中同一节点，闲置超 TTL 释放 |

**已知局限**：NAT 后多客户端共享同一公网源 IP 时会互相挤占 lease（同一 lease key）。MVP 接受，完整版引入 Account 维度后缓解。

## Resolved Decisions

| ID | 决策 |
|----|------|
| **D1** | 续期触发点 = **选路命中即续**（`select_with_trace` 内命中 lease 即 refresh TTL）。实现最简单，续期逻辑收敛在 selector。已知代价：拨号失败也会续期，下一轮失败切换才纠正——MVP 接受。 |
| **D2** | TTL 默认值 = **300s**，与现有 cooldown 时长（`GATEWAY_FAILURE_COOLDOWN_SECS=300`）量级一致。 |
| **D3** | lease value = proxy **`dedup_key`**（协议无关的稳定节点标识，`route_debug.rs` 与 `store.rs` 已广泛使用）。 |

## Open Questions

- 无 blocking 项；实现细节见 `design.md`。
