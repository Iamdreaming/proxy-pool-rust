# P1 warp 健康监控修正

## Goal

修正 warp 健康检查假阳性与 status/metrics healthy 语义不一致，使 dev 监控能如实反映 warp 实际转发能力。属 parent `08-06-batch1-closure-fix` 的 child 1。

## 背景（审查证据，已二次 dev 确认修正）

- 真根因：dev `health_check_url = https://www.cloudflare.com/cdn-cgi/trace`（warp 自家 Cloudflare 边缘端点，`config.rs:1239-1241` `default_warp_health_url`）。sing-box 隧道对真实域名（example.com）拨不通时探针仍绿 → `fail_streak` 永不翻 → `healthy` 恒 true。gateway cooldown 300s 过期后 health checker 已把 `i.healthy=true`，gateway 重选 warp → 立即失败 → 又 cooldown → 形成 ~300s 抖动循环（metrics `warp failure` 累积）。
- 误判修正：原审查称「`/api/status` 与 `/api/metrics` 同一时刻报 3 与 0」不成立——`status.rs:499-501` `collect_warp_status` 用 `balancer.all_list().filter(i.healthy)`，`status.rs:706` metrics 用同一 `status.warp.healthy`，**代码同源**；同刻 dev 实测两端点一致（healthy=3 ×2 次）。先前看到的 0 是 cooldown 期不同时刻快照，非常态不一致。
- health checker 覆盖 `mark_failed` 语义（`health.rs:46-48`）非独立 bug：cooldown 机制（`all_list`/`healthy_list` 的 `!cooldown_active`）cooldown 期内已正确排除；cooldown 后依赖探针真实性决定 healthy。修 R1 探针真实后 `fail_streak` 阈值（`health_check_fail_threshold=3`）会让 healthy 正确转 false，抖动消除。

## Requirements

- R1：`crates/proxy-core/src/config.rs:1239-1241` `default_warp_health_url` 从 `https://www.cloudflare.com/cdn-cgi/trace` 改为中立项（采用 `https://www.google.com/generate_204`——返回 204、无 body、全球可达、与真实业务转发同质、不依赖 warp 自家端点）。同步更新涉及该字段语义的注释（说明探针须与业务目标同质，勿用 warp 自家端点）。
- R2（撤销，记录验证结论）：`/api/status` 与 `/api/metrics` 的 warp.healthy 代码同源（`collect_warp_status`→`status.warp.healthy`，metrics 复用），dev 同刻实测一致，**status builder 无需改**。
- R3（降级为 stretch/观察项）：R1 探针真实后，观察 ~10 分钟 warp `route_attempts failure` 是否停止累积。若仍抖动，再评估 health checker 在 gateway cooldown 期间是否应跳过覆盖 `i.healthy`（跨 balancer/health 模块耦合，中风险，本批不做）。

## Acceptance Criteria

- [ ] `cargo test -p proxy-core` 零失败
- [ ] `cargo clippy -p proxy-core -- -D warnings` 零警告
- [ ] 新增/更新单测：`default_warp_health_url()` 返回中立 url（`https://www.google.com/generate_204`）；保留既有 `metrics_include_pool_dependency_warp_and_xray_values` 同源验证
- [ ] R1 default 值已改 + 相关注释同步
- [ ] dev 部署后只读验证（按 `docs/dev-validation.md`）：`/api/settings` 的 `warp.health_check_url` 需 operator 显式更新 dev settings.yaml（运维动作）；改 settings 后观察 warp failure 是否停止累积

## Constraints

- 不改 dev `settings.yaml` 运维态（operator 部署时继承新 default 或显式覆盖）
- 不动 sing-box / warp 容器配置
- 不破坏 `/api/status` `/api/warp` `/api/metrics` 现有字段名（新增字段 OK，不删/不改名）
- 提交信息：`fix(core): correct warp health-check probe url and unify healthy semantics`

## Notes

- R1 改 default 后，dev 既有 settings.yaml 若显式设了 health_check_url 则不生效——需在 PR 描述提示 operator 检查/更新 dev settings.yaml（属运维动作，不在本 child 代码范围）。
- R3 若纳入，注意 health checker 与 balancer 对 `i.healthy` 的读写竞态，避免引入死锁。
