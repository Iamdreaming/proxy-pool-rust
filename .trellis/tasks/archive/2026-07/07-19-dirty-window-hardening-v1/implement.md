# Implement: Dirty window hardening v1

## Preflight

- [ ] 用户已批准 `task.py start`（本文件在 start 前写完；**未 start 不改业务代码**）
- [ ] `python ./.trellis/scripts/task.py start` 后 ROADMAP Now = 本任务
- [ ] Active task 路径：`.trellis/tasks/07-19-dirty-window-hardening-v1`

## Checklist

### Step 1 — Config: remove max_retry + example interval

- [ ] `crates/proxy-core/src/config.rs`：删除 `FreePoolSettings.max_retry`、`default_max_retry`；保留可默认的 `FreePoolSettings`
- [ ] 单测或现有 config 测试：含 `free_pool: { max_retry: 3 }` 的 YAML 仍能解析
- [ ] `config/settings.example.yaml`：
  - [ ] `validate_interval_sec: 60` + 注释（对齐代码默认）
  - [ ] 删除 `free_pool.max_retry` 宣传（整段可删）

### Step 2 — Admit config + SubscriptionOpsHandle wiring

- [ ] 定义 `BasicAdmitConfig`（建议 `proxy-sub`，targets/concurrency/admission；`from_pool(&PoolSettings)`）
- [ ] `SubscriptionOpsHandle` 增加 `validator: Validator`、`admit: BasicAdmitConfig`
- [ ] 更新 `new(...)` 签名与所有构造点
- [ ] `proxy-server/src/main.rs`：`validator.clone()` + `BasicAdmitConfig::from_pool` 注入；Scheduler 仍持有一份

### Step 3 — run_entry validate-then-admit

- [ ] `run_entry` apply 分支：对 `staged_basics` 批量 `validate_many_against_targets`
- [ ] 仅对返回的存活 `Proxy` 调用 `store.add`
- [ ] 失败写入 `errors`，`stage = "validate_basic"`
- [ ] `stored_basic` 仅成功计数
- [ ] encrypted / pending 路径不动
- [ ] preview（非 apply）不验证

### Step 4 — Tests

- [ ] AC3：验证失败不入库
- [ ] AC4：验证成功入库 / mixed
- [ ] AC1：旧 YAML max_retry 兼容
- [ ] AC5：premium free_pool 回归（既有测试）
- [ ] 更新/补充 `proxy-sub` 内 `run_entry` 相关测试 helper（mock store / 可控 validator 若需）

### Step 5 — Lint & full test

- [ ] `cargo fmt`
- [ ] `cargo test -p proxy-core -p proxy-sub -p proxy-server`（或 workspace `cargo test`）
- [ ] `cargo clippy -- -D warnings`

### Step 6 — Spec & ROADMAP（Finish，实现后）

- [ ] 更新 `.trellis/spec/proxy-sub/backend/subscription-source-report-contract.md`（validate-then-admit + stage）
- [ ] 按需 `proxy-core` / index 一句
- [ ] ROADMAP P0-C 验收勾选 → Done 仪式（archive 时）

## Validation commands

```bash
cargo fmt
cargo test -p proxy-core -p proxy-sub
cargo test -p proxy-core -- router quality premium free_pool
cargo clippy -- -D warnings
rg -n "max_retry" crates config --glob '!**/archive/**'
rg -n "validate_interval_sec" config/settings.example.yaml
```

## Review gates

1. **Planning review**（当前）：prd/design/implement 完整 → 用户批准 start
2. **Implementation review**：trellis-check 对照 AC1–AC6
3. **Finish**：spec + ROADMAP + commit（用户说 push 才 push）

## Rollback points

| 点 | 动作 |
|----|------|
| Step 1 only | revert config/example |
| Step 2–3 | revert ops + main；无数据迁移 |
| 全量 | `git revert` 功能 commit |

## Out of scope (do not implement)

- Encrypted admit、选择层 min_score、validate_loop 结构、MCP 新工具、P0-B 改动、SSH、`update_service`
