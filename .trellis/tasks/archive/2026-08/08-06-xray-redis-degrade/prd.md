# P4 xray Redis 降级一致性

## Goal

使 xray 专用 Redis 连接失败时走降级（log + disable xray）而非 `?` 终止整个 proxy-server 进程，与订阅 Redis 的降级处理一致。属 parent `08-06-batch1-closure-fix` 的 child 3。

## 背景（审查证据）

- `crates/proxy-server/src/main.rs:314-317`：xray 专用 Redis `redis_client.get_multiplexed_async_connection().await.map_err(|e| anyhow::anyhow!("Redis connection for xray failed: {e}"))?` → 失败终止 main。
- 对比 `main.rs:179-196` 订阅第二条 Redis 失败只 `tracing::error!` + `subscription_ops = None` 降级。
- 后果：`xray.enabled=true` 且其 Redis 连接失败时，整个 proxy-server 进程无法启动，与 xray「可选增强」定位不符。

## Requirements

- R1：`main.rs:314-318` xray 专用 Redis 连接失败时，改为 `tracing::error!("xray Redis connection failed: {e}; xray integration disabled")` 并把后续 xray 8 步序列整体跳过（`xray_sync_handle = None; xray_supervisor_handle = None`，与 `xray.enabled=false` 分支一致），不 `?` 终止 main。
- R2：保持 `xray.enabled=true` 且 Redis 成功时的原有行为不变（仅失败路径改降级）。
- R3：确认降级后 `xray_status`（`main.rs:224` `settings.xray.enabled.then(XrayStatusRegistry::new)`）与 API AppState 仍一致（xray disabled 时 API `/api/xray/status` 仍返回 `enabled:false`）。

## Acceptance Criteria

- [ ] `cargo build -p proxy-server` 零失败
- [ ] `cargo clippy -p proxy-server -- -D warnings` 零警告
- [ ] 注释或单测说明：xray.enabled=true + Redis 失败时进程仍启动、xray 功能降级关闭（无法用真实 Redis 失败做集成测时，以代码路径审查 + 注释为准）
- [ ] dev 部署后只读验证：`/api/xray/status` 仍返回 `enabled:false`（dev xray 本就 disabled，验证不回归即可）

## Constraints

- 不改主 Redis（`main.rs:68-69`）的 fail-fast 语义（Redis 是核心依赖，主连接失败仍应 fail-fast）
- 不改订阅 Redis 降级逻辑
- 提交信息：`fix(server): degrade xray integration when its redis connection fails`

## Notes

- xray 8 步序列（`main.rs:253-355`）在 enabled 块内，降级需把整个块包成「Redis 成功才执行」的条件分支，或早 return 跳到 `else` 等价路径；注意 `_xray_shutdown_guard` 等变量在降级路径的初始化。
- 这是启动期路径，无运行时副作用，风险低。
