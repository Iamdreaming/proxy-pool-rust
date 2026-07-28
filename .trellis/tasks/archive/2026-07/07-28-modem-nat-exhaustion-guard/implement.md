# Implement: modem-nat-exhaustion-guard

## Checklist (ordered)

### 1. Config defaults + fields
- [x] `PoolSettings` 增加 `revalidate_max_dials_per_cycle`、`admission_max_dials_per_cycle`
- [x] 更新 `default_validate_interval/concurrency/timeout/pace_rate` 为 S3
- [x] 新增 default fn：100 / 200
- [x] 单测或现有 config 测试锁定默认值
- [x] `config/settings.example.yaml` 同步 + NAT/家宽注释

### 2. 纯函数选人（推荐先做）
- [x] 在 `scheduler.rs`（或小模块 `revalidate_select.rs`）实现：
  - `select_revalidate_batch(proxies, budget) -> RevalidateSelection`
  - skip `circuit::is_circuit_open`
  - sort by `Proxy.last_check` asc（`None` 最前）
  - budget 截断；0 = 不截断
- [x] 单测：open skip、budget、half-open、排序、budget=0

### 3. 接线 `revalidate_existing`
- [x] 三协议收集 → select → `validate_many_with_results` 仅对 `to_dial`
- [x] info 日志：pooled/skipped/dialed/capped/alive
- [x] 失败/成功写 store 逻辑保持
- [x] capability 块保持在末尾

### 4. Fetch admission cap
- [x] `validate_candidates` 或调用前截断至 `admission_max_dials_per_cycle`
- [x] 日志 unique/dialed/capped
- [x] 单测截断（可对纯函数或 scheduler 辅助）

### 5. Docs
- [x] `settings.example.yaml` 注释：与 dirty-window 权衡、两 cap、pace=0 危险
- [x] 可选：`docs/ops-cleanup.md` 或短段落链到 NAT 降压旋钮（若过重则仅 example）

### 6. Quality gate
- [x] `cargo test`
- [x] `cargo clippy -- -D warnings`
- [x] `cargo fmt`

## Validation Commands

```bash
cargo test -p proxy-core
cargo test
cargo clippy -- -D warnings
cargo fmt --check
```

## Risky Files / Rollback Points

| 文件 | 风险 |
|------|------|
| `crates/proxy-core/src/config.rs` | 默认变更影响所有未覆写部署 |
| `crates/proxy-core/src/scheduler.rs` | revalidate 行为核心 |
| `config/settings.example.yaml` | 文档/示例漂移 |

Rollback：见 `design.md` §9。

## Out of implement scope (do not touch)

- `proxy-gateway/**`
- `proxy-xray/src/outbound_sync.rs` precheck budget
- `proxy-sub` admission cap
- Prometheus 新指标（非必须）

## Pre-start gates

- [x] prd.md 收敛
- [x] design.md
- [x] implement.md
- [ ] implement.jsonl / check.jsonl 真实 spec 条目
- [ ] 用户审阅规划后 `task.py start`
