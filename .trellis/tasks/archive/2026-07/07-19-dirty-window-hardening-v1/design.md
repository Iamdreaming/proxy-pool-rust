# Design: Dirty window hardening v1

## Summary

三处收敛：

1. **删死字段** `FreePoolSettings.max_retry`（旧 YAML 忽略未知键）。
2. **Basic 入池** 对齐 fetcher：`run_entry` apply 前 `Validator::validate_many_against_targets`，仅存活 `store.add`。
3. **example** `validate_interval_sec: 60` 对齐代码默认。

## Architecture

```
proxy-server main
  ├─ build Validator (pool URL/timeout/pacer)  ──clone──┐
  ├─ Scheduler::new(..., validator, pool_settings)      │
  └─ SubscriptionOpsHandle::new(                        │
         sub_config, store, pending,                    │
         validator,          <──────────────────────────┘
         BasicAdmitConfig::from(&pool_settings)
     )

run_entry(apply):
  partition → staged_basics / staged_encrypted
  apply_reject_policy?
  validate staged_basics (batch)     ← NEW
  store.add only survivors
  pending.store_batch encrypted      ← unchanged
```

## Option comparison (D2)

| 方案 | 说明 | 结论 |
|------|------|------|
| **A validate-then-admit** | apply 时验证再入库 | **采纳** |
| B 隔离队列 | Basic pending + 另循环 promote | 更大面，out of scope |
| C 选择层门闸 | `try_pool` 要求 last_check | 不堵入库脏数据，且易误伤；Later |

## Component design

### 1. Config — remove `max_retry`

**文件**：`crates/proxy-core/src/config.rs`，`config/settings.example.yaml`

- 删除 `FreePoolSettings.max_retry` 与 `default_max_retry`。
- 保留空 `FreePoolSettings` + `Default`（`serde_yaml::from_str("{}")`），使 `free_pool:` 块仍合法；块内未知键（含 `max_retry`）默认忽略。
- 若 `FreePoolSettings` 变为无字段 struct：加 `#[derive(...)]` 空 struct 即可；必要时 `#[serde(default)]`。
- example：删除 `free_pool.max_retry` 段，或保留 `free_pool: {}` 注释「reserved / unused」——优先 **删除 example 中 max_retry 行**，避免再宣传死配置。若整个 `free_pool:` 仅剩 max_retry，可删整个 example 小节。

### 2. BasicAdmitConfig（薄配置）

避免把整个 `PoolSettings` 拖进 `proxy-sub` 过多耦合；推荐小 struct：

```rust
// proxy-sub 或 proxy-core 公开辅助
pub struct BasicAdmitConfig {
    pub targets: Vec<ValidationTarget>, // or ValidationTargetConfig → map at call site
    pub concurrency: usize,
    pub admission: TargetAdmission,     // from pool.target_admission
}
```

构造：`proxy-server` 用 `settings.pool.effective_validate_targets()` + `validate_concurrency` + `target_admission` 填入。

**Timeout / target URL**：已编码在 `Validator` 本体（`Validator::new` + optional multi-target override in `validate_many_against_targets`）。与 Scheduler 共用同一 `Validator` clone。

### 3. `SubscriptionOpsHandle` 接线

**现状**：

```rust
pub fn new(config, store, pending) -> Self
// run_entry(..., store, pending, mode)
```

**目标**：

```rust
pub fn new(
    config: SubscriptionConfig,
    store: Arc<ProxyStore>,
    pending: Arc<PendingStore>,
    validator: Validator,
    admit: BasicAdmitConfig,
) -> Self
```

- 字段：`validator: Validator`，`admit: BasicAdmitConfig`（或 `Arc` 若未来 reload pool；v1 构造后不变即可，配置热更新 pool 不在 scope）。
- `run_entry` / `refresh_*` 传入 `&self.validator` + `&self.admit`。
- **所有** `SubscriptionOpsHandle::new` 调用点（`proxy-server`、测试）更新。

### 4. `run_entry` apply 路径

现路径（约 ops.rs apply 块）：

```text
for (proxy, url) in staged_basics { store.add(proxy) }
```

改为：

```text
let candidates: Vec<Proxy> = staged_basics.iter().map(|(p,_)| p.clone()).collect();
let alive = validator
    .validate_many_against_targets(
        &candidates,
        &admit.targets,
        admit.concurrency,
        admit.admission,
    )
    .await;
// map alive back; store.add each; count stored_basic
// for each failed candidate: report.errors push stage="validate_basic"
```

**细节**：

| 点 | 决策 |
|----|------|
| 并发 | 使用 `pool.validate_concurrency`（与 fetcher 一致） |
| Admission | `target_admission` → `TargetAdmission`（quorum/strict） |
| 失败可观测 | `SubscriptionSourceError { stage: "validate_basic", url: display_url, message }`；不强制新 report 字段（避免 API 破环）；可选 debug 日志计 rejected 数 |
| `stored_basic` | 仅成功 `store.add` |
| `direct_nodes` | 保持 partition 后计数（pre-validate） |
| recommendation | 仍在 apply 前、基于 pre-apply 计数；验证失败不回写 recommendation |
| reject policy | 不变：reject 则整段不写 |
| Preview 模式 | `!mode.applies()` 不验证不写（与现一致） |
| 空 staged_basics | 跳过 validate |
| GeoIP  enrich | fetcher 在 validate 后 enrich；Basic 订阅 v1 **不**强制 GeoIP（非目标）；存活代理以 Validator 写回的 latency/anonymity/score 字段为准 |

**身份对齐 store**：`validate_many_*` 返回更新后的 `Proxy`（含 success_count / last_check / latency），**必须 add 返回值而非原始 staged 副本**。

### 5. `proxy-server` 组装顺序

```rust
let validator = { /* existing build */ };
let admit = BasicAdmitConfig::from_pool(&settings.pool);
let scheduler = Scheduler::new(..., validator.clone(), ...);
let subscription_ops = SubscriptionOpsHandle::new(
    sub_config, store.clone(), pending,
    validator, admit,
);
```

`Validator` 已 `#[derive(Clone)]`。

### 6. Example interval（D3）

```yaml
pool:
  fetch_interval_sec: 300
  # Revalidate interval. Code default is 60s (default_validate_interval).
  # Longer values widen the dirty window for free_pool entries that go bad.
  validate_interval_sec: 60
```

### 7. Spec impact

| Spec | 变更 |
|------|------|
| `proxy-sub/.../subscription-source-report-contract.md` | 补充：apply 时 Basic 须 validate-then-admit；`stored_basic` 仅成功入库；失败 stage `validate_basic` |
| `proxy-core` quality / dirty-window | 可选一句：Basic 订阅与 fetcher 同准入 |
| ROADMAP P0-C | Finish 勾 AC |

不改 xray-route-eligibility / gateway cooldown。

## Compatibility

| 场景 | 行为 |
|------|------|
| 旧 YAML `free_pool.max_retry` | 忽略，加载成功 |
| 旧 example 600 | 被仓库 example 改为 60；线上自有 YAML 未改则仍 600（用户配置优先） |
| API/MCP report JSON | 无强制新字段；errors stage 新增值 `validate_basic`（消费者应容忍未知 stage） |
| 大量 Basic 节点 apply | 耗时↑（按 concurrency 限流）；正确性优先；pacer 共享可防打爆 |

## Risks & mitigations

| 风险 | 缓解 |
|------|------|
| apply 变慢 / 超时 | 复用 concurrency + pacer；日志 elapsed 已有 |
| 测试无真实 HTTP | mock Validator 或对 `validate_many` 做可测 seam；优先在 ops 测「只 add 返回的 alive 列表」+ validator 单测已有 |
| 构造函数签名破环 | 仅 workspace 内调用点，一并改 |
| recommendation 与 stored 脱节 | 文档说明：grade 看源质量，stored 看准入结果 |

## Test plan（设计级）

1. **Config**：`max_retry` 不在 struct；YAML with `max_retry` deserializes `Settings`。
2. **Admit success**：mock/stub 或注入 fake：alive 列表 → `stored_basic == n`，store 含 key。
3. **Admit failure**：全部失败 → `stored_basic == 0`，errors 含 `validate_basic`，store 无 key。
4. **Mixed**：部分存活 → 仅存活入库。
5. **Reject policy**：recommendation reject → 不 validate 也可（现逻辑先 policy 再写）；保持 `stored_* == 0`。
6. **Premium regression**：既有 router 测试绿。
7. **Clippy / fmt**。

## Rollback

- 回退 commit 即可；无 Redis schema 变更。
- 线上若需紧急恢复「不验证入库」：仅 git revert，无 feature flag（v1 不做开关）。
