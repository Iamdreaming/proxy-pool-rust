# P2 socks4 复验补全

## Goal

补全 socks4 协议的周期复验，止住 socks4 代理入池后永不复验导致的 stale 僵尸堆积与池可观测性失真。属 parent `08-06-batch1-closure-fix` 的 child 2。

## 背景（审查证据）

- `crates/proxy-core/src/scheduler.rs:397` `revalidate_existing` 协议数组 `for protocol in [Protocol::Http, Protocol::Https, Protocol::Socks5]` 漏 `Protocol::Socks4`。
- dev 实证：`socks4=1379` 恰等于 `stale_proxies=1379`（全 stale），last_check 冻在 2026-07-17~08-05，retention `below_min_score:0, hard_failure_evict:0` 无清理。
- 关联：`upstream.rs:212` gateway 对 Socks4 上游 bail（死分支，`try_pool_candidates` 用请求协议不选 socks4），但 stats/selectable 全额计入 socks4 → 池可观测性失真。

## Requirements

- R1：`scheduler.rs:397` `revalidate_existing` 的协议数组补 `Protocol::Socks4`。优先方案：改为遍历 `Protocol::ALL`（或等价迭代）以避免手写数组再次漏项；若 `Protocol` 无 `ALL` 常量，则显式列出全部四个协议并加注释提示「新增协议须同步此处」。

## Acceptance Criteria

- [ ] `cargo test -p proxy-core` 零失败
- [ ] `cargo clippy -p proxy-core -- -D warnings` 零警告
- [ ] 新增/更新单测：`revalidate_existing` 覆盖 Socks4 协议（构造 socks4 代理入池后验证其被纳入复验批次）
- [ ] dev 部署后只读验证：`/api/status` 的 socks4 数与 stale_proxies 不再持续相等（stale_proxies 应显著小于 socks4 总数）

## Constraints

- 不改 fetcher 是否抓 socks4 的策略（那是另一决策面，本 child 仅修复验遗漏）
- 不动 gateway Socks4 bail（upstream.rs:212）——该死分支属另一议题
- 提交信息：`fix(core): include socks4 in revalidate_existing to stop stale buildup`

## Notes

- 若采用 `Protocol::ALL` 方案，确认 `models.rs` 的 `Protocol` enum 已有或可加该常量；避免引入新 public API 破坏。
- socks4 量大（dev 1379），复验补全后验证批次预算 `revalidate_max_dials_per_cycle` 会被 socks4 占用大部分——属预期行为，不是回归。
