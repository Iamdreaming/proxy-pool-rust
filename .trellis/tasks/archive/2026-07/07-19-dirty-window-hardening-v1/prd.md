# PRD: Dirty window hardening v1

## Goal

缩短 free_pool 中「未经验证 / 过时」代理可被网关选中的时间窗；消除 `free_pool.max_retry` 配置谎言；Basic 订阅入池改为 **validate-then-admit**（仅验证成功才 `store.add`）。

**用户价值**：持续可用 — 脏 Basic 代理不再以 score≈0.20 直接进入可选池，缩短脏窗口；配置与代码默认一致，避免运维误判。

## Background（现状）

- Free-pool fetcher 路径：`Scheduler` 先 `validate_many_against_targets`，仅存活代理 `store.add`。
- Basic 订阅 apply 路径：`proxy-sub` `run_entry` 在 `mode.applies()` 时对 `staged_basics` **直接** `store.add`，无 Validator。
- 新入库未验证代理常见 `score≈0.20`；`try_pool_candidates` **无** `last_check` / min_score 门闸 → 可被立刻选中。
- Encrypted 订阅走 `PendingStore` + xray 激活，不在本任务改动。
- `FreePoolSettings.max_retry`（默认 3）**零运行时读取**，仅为配置谎言。
- 代码 `default_validate_interval()` = **60s**；`config/settings.example.yaml` 写 **600**，文档/心智与代码不一致。
- 复验循环 `validate_loop` **先 sleep 再验证**（首轮不立即扫库），本任务不改循环结构。

## Scope

### In scope

1. **D1**：删除 `free_pool.max_retry` 死字段；旧 YAML 含该键时仍可加载（serde 忽略未知字段）。
2. **D2 = A validate-then-admit**：Basic 订阅 apply 路径注入/使用与 pool 一致的 Validator（targets / concurrency / admission），**仅验证通过**才 `store.add`。
3. **D3**：`settings.example.yaml` 的 `pool.validate_interval_sec` **改为 60**，并注释与代码默认一致；代码默认保持 60。
4. 报告语义：`stored_basic` 仅计成功入库；验证失败可观测（errors stage 或等价计数，见 design）。
5. 测试：未验证不入库；验证成功可入库；premium 仍禁 free_pool 回归；旧 YAML / 缺省配置可解析。
6. 必要 spec / ROADMAP AC 对齐（Finish 阶段）。

### Out of scope（非目标）

- Encrypted / PendingStore / xray 激活链路改造
- 选择层强制 min_score / last_check 门闸（P1 候选，非本任务）
- 改 `validate_loop` 先 sleep 结构或大规模关 fetcher
- 自动清理 UI、订阅自动发现扩源
- 改 score 公式、circuit 策略、P0-B cooldown
- 新 MCP/API 工具；Resume Keep-Later stash；SSH / 默认 `update_service`

## Product decisions（已锁定）

| ID | 决策 | 状态 |
|----|------|------|
| **D1** | 删除 `max_retry` 死字段（不接线）；旧配置兼容忽略 | 锁定 2026-07-19 |
| **D2** | **A** validate-then-admit：Basic apply 跑 Validator，仅成功 `store.add` | 锁定 2026-07-19 |
| **D3** | example `validate_interval_sec: 60`；代码默认保持 60 | 锁定 2026-07-19 |

未采纳（记录）：B 隔离队列（pending basic）、C 选择层硬门闸、D 仅文档不对齐 interval。

## Requirements

### R1 — 删除 max_retry 死字段

- 移除 `FreePoolSettings.max_retry` 及仅服务它的 default 函数。
- `Settings` 加载含 `free_pool: { max_retry: N }` 的旧 YAML **不得失败**。
- example 中不再宣传 `max_retry`。

### R2 — Basic validate-then-admit

- 当 `SubscriptionRefreshMode` 会 apply 时，Basic 候选在 `store.add` 前必须通过 Validator（与 free-pool fetcher 相同 targets / concurrency / `target_admission` 语义）。
- 验证失败：**不得** `store.add`；失败须可观测（report errors 的 `stage` 建议 `validate_basic`，细节见 design）。
- `stored_basic` 只统计成功写入 store 的数量。
- `direct_nodes` 等 pre-apply 计数语义保持（解析侧），不因验证失败回写改写 recommendation 输入契约（recommendation 仍基于 pre-apply 计数）。
- Encrypted `pending.store_batch` 路径不变。

### R3 — validate_interval example 对齐

- `config/settings.example.yaml`：`validate_interval_sec: 60`。
- 注释说明与 `default_validate_interval()` 一致；可一句提及更长间隔会拉长脏窗口。
- **不**把代码默认改回 600。

### R4 — 接线与共享

- `proxy-server` 组装时把 Validator（及 pool 准入参数）注入 `SubscriptionOpsHandle`（或等价构造），避免订阅与 scheduler 使用不一致的 target/timeout。
- 共享 pacer 时须安全（`Validator: Clone` + `Arc<ConnectionPacer>` 已存在则可复用）。

### R5 — 回归边界

- premium / overseas-stable **不得**因本任务重新引入 free_pool。
- 不改 P0-B gateway cooldown 语义。
- 不默认 push / SSH / `update_service`。

## Acceptance Criteria

- [ ] **AC1**：代码库无 `FreePoolSettings.max_retry` / `default_max_retry` 运行时字段；含 `free_pool.max_retry` 的 YAML 仍可 `Settings` 反序列化成功。
- [ ] **AC2**：`settings.example.yaml` 中 `validate_interval_sec` 为 **60**，且有与代码默认一致的注释；代码 `default_validate_interval` 仍为 60。
- [ ] **AC3**：Basic apply 单元/集成测试：验证失败（或 mock 失败）→ **不** `store.add`，`stored_basic` 不增加（或仅计成功者）。
- [ ] **AC4**：Basic apply 验证成功路径：存活代理可 `store.add`，`stored_basic` 反映成功数。
- [ ] **AC5**：QualityTier / router 回归：premium 硬边界仍拒绝 free_pool（既有测试保持绿）。
- [ ] **AC6**：`cargo test` 与 `cargo clippy -- -D warnings` 零失败零警告（本任务触及 crate）。

## Non-goals reminder

大规模关源、选择层 min_score 门闸、encrypted 准入、UI、MCP 新表面、自动发现扩源 — 一律不在本任务。

## Notes

- 本任务为 **complex**：须 `design.md` + `implement.md` 后经用户批准 `task.py start` 再实现。
- 实现后 Finish：更新 subscription report 相关 spec（若新增 error stage / 字段）、ROADMAP P0-C AC、必要 README 一句。
