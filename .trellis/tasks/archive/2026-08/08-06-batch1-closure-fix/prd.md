# 第一批逻辑闭环修复 P1/P2/P4

## Goal

修复「proxy-pool-rust 逻辑闭环审查」发现的第一批缺陷，目标是让 dev 监控状态说实话、止住代理池腐化、并使 xray 启动降级与其他服务一致。本 parent 仅持有需求集与跨 child 验收，不含直接实现。

## 背景（审查证据）

- P1：dev 实测 overseas 经 gateway 全 502，`/api/status` 报 warp healthy=3 而 `/api/metrics` healthy=0 且实际转发全失败。根因含 health_check_url=warp 自家 cloudflare trace 端点（探针恒绿）+ status 读 per-instance 标志 vs metrics 读 balancer 冷却过滤的语义不一致。
- P2：`scheduler.rs:397` `revalidate_existing` 协议数组 `[Http,Https,Socks5]` 漏 Socks4，dev socks4=1379 全 stale。
- P4：`main.rs:314-317` xray 专用 Redis 失败用 `?` 终止进程，与订阅 Redis(179-196) 降级处理不一致。

## Child 任务映射

| Child | Slug | 交付 |
|---|---|---|
| 1 | `08-06-warp-health-monitor-fix` | P1(a)+(c)：health_check_url 中立探针 + status/metrics healthy 语义统一 |
| 2 | `08-06-socks4-revalidate` | P2：revalidate_existing 补 Socks4 |
| 3 | `08-06-xray-redis-degrade` | P4：xray Redis 失败走降级 |

child 之间无硬依赖，可独立规划/实现/检查/归档；建议按 1→2→3 顺序实现以便集中验证。

## 跨 child 验收（集成）

- [ ] `cargo test --workspace` 零失败
- [ ] `cargo clippy --workspace -- -D warnings` 零警告
- [ ] 不破坏现有 HTTP/MCP 契约（端点形状、状态字段名兼容）
- [ ] dev 部署后只读验证：`/api/status` warp.healthy 与 `/api/metrics proxy_warp_instances_healthy` 取值一致；socks4 stale_proxies 不再持续等于 socks4 总数

## Constraints

- 仅代码层修复，不动 dev 运维态（settings.yaml/容器/sing-box 配置）
- Edition 2024；库用 thiserror，应用用 anyhow；tracing 不用 log
- conventional commits：`fix(core): ...` / `fix(server): ...`
- 不在 main 直接 commit；提交推送用 haiku 子代理
- 遵循 `docs/dev-validation.md`：不 SSH，部署后走 GH Actions + HTTP/MCP 只读验证

## Notes

- 本 parent 不做实现，仅做最终集成审查（child 全 completed 后跑 workspace 级 test/clippy + dev 只读验证）。
- 每个 child 是轻量任务，PRD-only 即可。
