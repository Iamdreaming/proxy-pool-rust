# Design: modem-nat-exhaustion-guard

## 1. Problem → Mechanism

**问题**：验证路径对海量分散 free-proxy 地址持续 dial，打满家用 NAT。

**最小机制**（由已锁 PRD 决策导出）：

1. **降默认拨号强度**（interval / pace / concurrency / timeout）
2. **Revalidate 跳过 circuit-open**（冷却窗口内不拨）
3. **每轮 dial 硬顶**（revalidate + fetch admission）
4. **日志计数**证明预算生效

不引入新存储、不分片状态机、不改 gateway。

## 2. Boundaries

| 层 | 职责 |
|----|------|
| `proxy-core` config | 新字段 + 新 default |
| `proxy-core` scheduler | revalidate 过滤/排序/截断；fetch admission 截断；日志 |
| `proxy-core` circuit | 复用 `is_circuit_open` / `is_half_open`；不改阈值 |
| `proxy-core` validator / pacing | 默认吃新 concurrency/pace；**可不改**核心 dial 实现 |
| `config/settings.example.yaml` + docs | 对齐与运维说明 |
| `proxy-sub` / gateway / xray | **不改**（sub 仍用 Validator 默认值间接受益） |

## 3. Config Contract

在 `PoolSettings` 增加：

```rust
/// Max outbound validation dials per revalidate cycle (all protocols combined).
revalidate_max_dials_per_cycle: usize,  // default 100

/// Max outbound validation dials per fetch admission batch.
admission_max_dials_per_cycle: usize,   // default 200
```

同步修改 default 函数：

| 字段 | 旧 default | 新 default |
|------|------------|------------|
| `validate_interval_sec` | 60 | **120** |
| `validate_concurrency` | 50 | **10** |
| `validate_timeout_sec` | 15 | **10** |
| `pace_rate_per_sec` | 10.0 | **2.0** |
| `fetch_interval_sec` | 300 | **300（不变）** |
| `revalidate_max_dials_per_cycle` | — | **100** |
| `admission_max_dials_per_cycle` | — | **200** |

Serde：`#[serde(default = "...")]`；旧 YAML 无字段 → 新默认。

`0` 语义：

- `revalidate_max_dials_per_cycle = 0` → **不截断**（显式运维逃逸，与 pace=0 类似；文档标危险）
- `admission_max_dials_per_cycle = 0` → 同上
- 推荐生产保持默认非 0

## 4. Revalidate Algorithm

替换/增强 `Scheduler::revalidate_existing` 内选人逻辑：

```
for protocol in [Http, Https, Socks5]:
    existing = store.all(protocol)
    // 收集到全局列表或按协议处理后再做全局 budget
```

**推荐：跨协议共享全局 budget**，避免 3×100 放大。

伪代码：

```
let mut candidates = Vec::new()
let mut skipped_open = 0
for protocol in protocols:
  for p in store.all(protocol):
    if circuit::is_circuit_open(&p):  // pure open, not half-open
      skipped_open += 1
      continue
    candidates.push(p)

// half-open: is_circuit_open==false path? 
// 当前 is_circuit_open 在 until 之后返回 false，half-open 时 circuit_open 仍可能 true
// 使用：skip only when is_circuit_open(&p) == true
// half-open: is_half_open == true → 不 skip，进入候选

sort candidates by last_checked ascending (None first)
let budget = settings.revalidate_max_dials_per_cycle
let (to_dial, remainder) = if budget == 0 {
  (candidates, 0)
} else {
  let dial = candidates.len().min(budget)
  (candidates[..dial], candidates.len().saturating_sub(dial))
}
log: candidates_total, skipped_open, dialed=to_dial.len(), capped=remainder
validate_many_with_results(to_dial, ...)
// 既有：成功 store.add；失败 mark_failed_with_circuit
// capability 仍在 revalidate 末尾；其 dial 量小（top_k），本 v1 不单独立 cap
```

**Half-open 注意**：`is_circuit_open` 在 recovery 到期后为 false，但 `circuit_open` 标志可能仍 true 且 `is_half_open` true。应用 **`is_circuit_open` 为 skip 条件**（与 fetch `filter_circuit_broken` 一致），使 half-open 可探测。

**排序字段**：使用 `Proxy.last_check: Option<DateTime<Utc>>`（`models.rs`）；`None` 视为最旧。

**未拨号条目**：本轮不 `mark_failed`（没有新观测）；保留原 score/状态。

## 5. Fetch Admission Cap

在 `validate_candidates` 或 `run_selected` step 4 之前：

```
let cap = settings.admission_max_dials_per_cycle
let (batch, truncated) = if cap == 0 || candidates.len() <= cap {
  (candidates, 0)
} else {
  (candidates[..cap].to_vec(), candidates.len() - cap)
}
log: unique, admission_capped=truncated
validate_many_against_targets(batch, ...)
```

截断丢弃的候选本轮不入库；下轮 fetch 可能再次出现（free list 常态）。可接受；不引入 pending 队列。

## 6. Observability

`tracing::info!` 示例：

```
revalidate cycle: pooled=N skipped_circuit_open=S dialed=D capped=C alive=A
fetch validate: unique=U dialed=D capped=C validated=V
```

不新增高基数 Prometheus label。若已有 scheduler 计数器且改动廉价，可加 `skipped`/`capped` 无标签 counter；非 AC 必须。

## 7. Compatibility

| 项 | 行为 |
|----|------|
| 旧 settings.yaml | 缺新字段 → 新默认；显式旧数值（如 concurrency 50）**保留用户覆盖** |
| dirty-window | interval 60→120；靠 budget 控 NAT；文档写明权衡 |
| circuit 阈值 | 不变 |
| gateway / xray / sub admit cap | 不变 |
| `pace_rate=0` | 仍禁用 pacer |

## 8. Risks

| 风险 | 缓解 |
|------|------|
| Budget 过小 → 脏代理存活更久 | 默认 100@120s；文档可调高；oldest-first |
| 用户 YAML 仍写 concurrency 50 + pace 10 | 策略 cap 仍限制 revalidate/admission；文档提示 |
| `store.all` 顺序不稳定导致 starve | explicit sort by last_checked |
| 三协议分别 budget 若实现错会 3× | 单测锁定「全局 ≤ 100」 |
| capability 额外 dial | v1 忽略（量级 ≪ budget）；记后续 |

## 9. Rollback

1. 配置回滚：YAML 设回 `validate_interval_sec: 60`、`pace_rate_per_sec: 10`、`validate_concurrency: 50`、两 max_dials 设 `0`
2. 代码回滚：revert 本任务 commit
3. 无需数据迁移

## 10. Test Plan (design-level)

| 用例 | 期望 |
|------|------|
| defaults serde / default fn | S3 数值 |
| revalidate skips circuit_open | 0 dials to open proxy（mock validator 或纯选人函数单测） |
| revalidate budget | 150 候选 → dialed 100，capped 50 |
| half-open included | half-open 可进 to_dial |
| sort oldest first | 无 last_check 优先于新检查 |
| admission cap | 500 candidates → 200 dials |
| max_dials=0 | 不截断 |

**可测性建议**：把「过滤 + 排序 + 截断」抽成纯函数  
`select_revalidate_batch(proxies, budget) -> Selection { to_dial, skipped_open, capped }`  
便于单测，scheduler 只负责 IO。
