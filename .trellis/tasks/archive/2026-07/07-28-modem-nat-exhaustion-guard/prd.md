# 光猫 NAT 耗尽防护：验证节流与出站预算

## Goal

让 proxy-pool 在家用光猫/NAT 后可长期稳定运行（天级），不再因持续出站探测把光猫 NAT/conntrack 表打满导致假死。

**用户价值**：服务可挂在家宽后持续跑；代理可用性探测仍保留，但出站拨号有界、可观测、可调。

## Background / Confirmed Facts

| 事实 | 证据 |
|------|------|
| 默认每 60s 对池内全部 http/https/socks5 revalidate | `scheduler.rs` `revalidate_existing` + `default_validate_interval=60` |
| 默认 pace 10/s、concurrency 50、timeout 15s | `config.rs`；`settings.example.yaml` |
| 每次校验新建 Client，`pool_max_idle_per_host(0)` | `validator.rs` `check_one` |
| 每 5min 最多 10 个 free fetcher 拉源后全量 admission | `fetch_interval_sec=300` |
| 死代理目标 IP 分散 → 独立 NAT 表项 | free-list 特性 |
| `filter_circuit_broken` 仅用于 **fetch** 路径；revalidate 仍 `store.all()` 全量拨号 | `scheduler.rs` |
| Circuit 默认：5 次净失败跳闸，`recovery_timeout_sec=600` | `circuit.rs` |
| 已有 `ConnectionPacer`（`pace_rate_per_sec`） | `pacing.rs` |
| 07-19 dirty-window 将 example interval 对齐为 60s（缩脏窗） | archive `07-19-dirty-window-hardening-v1` |
| Gateway / xray precheck / WARP optimizer **不在本任务** | 范围决策 B |

## Product Decisions (locked)

| ID | 决策 |
|----|------|
| **S1** | v1 范围 = 更安全默认值 + revalidate 策略（冷却跳过 + 每轮 budget）；不含 gateway/xray |
| **S2** | Revalidate 策略 = 跳过 circuit-open + 每轮 dial budget 截断；优先较旧 `last_check` 以兼顾覆盖 |
| **S3** | 默认数值（温和保守）：`validate_interval_sec=120`，`pace_rate_per_sec=2`，`validate_concurrency=10`，`validate_timeout_sec=10`，`revalidate_max_dials_per_cycle=100` |
| **S4** | Fetch admission 同步加 `admission_max_dials_per_cycle`（默认 200），避免 5min 尖峰打穿 budget 语义 |
| **S5** | 可观测性最小集：结构化 tracing 计数（计划/拨号/跳过/截断）；不强制新 Prometheus 序列（若现有 metrics 易接可顺带） |
| **S6** | `pace_rate_per_sec=0` 行为保留（无限），example/文档标注危险；默认不为 0 |

## Requirements

### R1 — 更安全默认值
- 代码 default 与 `settings.example.yaml` 对齐 S3。
- 注释说明：相对 07-19 的 60s，本任务用 **budget + 冷却** 控 NAT，interval 仅略放宽到 120s，避免回到 600s 拉长脏窗。

### R2 — Revalidate：冷却跳过 + budget
- `revalidate_existing` 不得对 `circuit::is_circuit_open` 为 true 的代理拨号（half-open 可进入候选，计入 budget）。
- 过滤后候选按「最久未检查优先」（`last_checked` / 等价字段升序；缺失视为最旧）。
- 每协议或全局每轮拨号上限 `revalidate_max_dials_per_cycle`（设计指定全局还是每协议；推荐 **全局** 跨三协议共享 100）。
- 未拨到的条目留待后续轮次；不得为“扫完”而突破 budget。

### R3 — Admission 拨号上限
- Fetch 路径 `validate_candidates` 在调用 `validate_many*` 前截断至 `admission_max_dials_per_cycle`（默认 200）。
- 截断策略：保持现有 dedup 顺序或稳定截断即可；须打日志说明 fetched/unique/capped。
- 仍受 `pace_rate` + `validate_concurrency` 约束。

### R4 — 配置面
- 新增（或等价命名）可序列化字段：
  - `pool.revalidate_max_dials_per_cycle`（default 100）
  - `pool.admission_max_dials_per_cycle`（default 200）
- 旧 YAML 缺省字段时使用默认；不得破坏加载。

### R5 — 可观测
- 每轮 revalidate / fetch validate 日志至少包含：`candidates`、`skipped_circuit_open`、`dialed`、`capped`（或 truncated）、`alive`（若已有可复用）。
- 便于对照主机 `conntrack` / `ss` 验证压力下降。

### R6 — 回归与兼容
- 不改变 score 公式、gateway cooldown、premium 路由边界。
- Basic 订阅 validate-then-admit 继续工作；若走同一 Validator，应吃到 pace/concurrency 新默认，admission cap 是否作用于 sub 路径： **仅 scheduler fetch/revalidate 强制**；sub 可后续任务（避免扩 scope）。注明于 design。

## Acceptance Criteria

- [x] AC1：新默认值 = S3（代码 + example 一致，测试锁定 default 函数或 serde default）
- [x] AC2：circuit-open 代理在 revalidate 中不被拨号（单测）
- [x] AC3：候选数 > budget 时，实际拨号 ≤ budget，且优先较旧检查时间（单测）
- [x] AC4：fetch admission 候选 > admission budget 时截断（单测）
- [x] AC5：日志字段可在 revalidate/fetch 路径观察到 skip/cap 计数
- [x] AC6：`cargo test` 与 `cargo clippy -- -D warnings` 通过
- [x] AC7：docs 或 example 注释含家宽/NAT 调参说明（interval、pace、两个 max_dials）

## Out of Scope

- Gateway max-conn / idle timeout / free 候选数
- Xray TCP precheck budget
- WARP optimizer
- 订阅路径独立 admission cap
- Top-K-only 或时间分片轮转（未选 B/C）
- 强制迁出家宽
- 新 MCP 工具

## Tradeoff Note（脏窗）

| 之前 | 之后 |
|------|------|
| 60s 试图全池验完 | 120s + 每轮最多 100 dials + 跳过 open |
| 大池时实际已验不完且持续打 NAT | 大池覆盖变“多轮完成”，但出站有硬顶 |

全池覆盖时间粗估：`ceil(active_non_open / 100) * 120s`。1000 条约 20min 一轮覆盖，可接受；运维可用更高 budget 换覆盖速度。

## Open Questions

（无 blocking 项；实现细节见 `design.md`。）
