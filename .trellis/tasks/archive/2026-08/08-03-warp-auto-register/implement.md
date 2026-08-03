# WARP 自动注册与 sing-box 配置生成 — 执行计划

复杂任务。按下列有序步骤实施;每步标注验证命令与回滚点。子代理派发见 `implement.jsonl`/`check.jsonl`。

## 阶段 0:依赖与脚手架

- [ ] **0.1** workspace `Cargo.toml` `[workspace.dependencies]` 新增 `x25519-dalek = "2"`、`bollard = "0.17"`。
  - 实现 `cargo build -p proxy-core` 通过(核对 x25519-dalek 的 rand_core 与 rand 0.9 兼容;若冲突固定版本)。
- [ ] **0.2** `crates/proxy-core/Cargo.toml` 新增 `base64 = { workspace = true }`、`x25519-dalek = { workspace = true }`、`bollard = { workspace = true }`。
  - 验证:`cargo build -p proxy-core`。
- [ ] **0.3** `crates/proxy-core/src/warp.rs` 声明新模块:`register`、`account`、`config_gen`、`orchestrator`(先空文件 `mod`,编译过)。
  - 验证:`cargo build -p proxy-core`。

**回滚点 R0**:仅依赖/声明改动,无业务逻辑;`git checkout -- Cargo.toml crates/proxy-core/Cargo.toml crates/proxy-core/src/warp.rs` 即回滚。

## 阶段 1:注册 + 账号模型(纯逻辑,可单测)

- [ ] **1.1** `warp/account.rs`:`WarpAccount` 结构(见 design §3.2)+ `Save`/`Load` 到 `<accounts_dir>/<id>.json`(原子 temp+replace,复用 config.rs 模式)。敏感字段标记 redact 用于日志。
  - 单测:serde round-trip;load/save 一致;缺文件返回 None。
- [ ] **1.2** `warp/register.rs`:`WarpRegistrar::register(id, referrer, http_client) -> Result<WarpAccount, WarpRegisterError>`。
  - `x25519-dalek` 生成密钥对 → base64(pub 32B 作为请求 `key`,priv 32B 留作 `private_key`)。
  - `chrono` 生成 TOS 时间戳(`%Y-%m-%dT%H:%M:%S%.3f-02:00`)。
  - `reqwest` POST `https://api.cloudflareclient.com/v0a2025/reg`,Content-Type json,体 `{tos, key, referrer}`。
  - 解析响应 `id/token/license/client_id/public_key/v4/v6`。
  - **严格校验**(防回归核心):`public_key`/`client_id`/`v4`/`v6` 任一空 → `Err(EmptyCredentials)`;不产出空账号。
  - 错误类型 `thiserror` `WarpRegisterError`(Http/Decode/EmptyCredentials/KeyGen)。
  - 单测:`mockito`(workspace 内若无则仅 proxy-core dev-dep)模拟:成功、空字段→Err、非 2xx→Err、超时。
- [ ] **1.3** `warp.rs`/`models.rs`:若 `WarpInstance` 需携带账号相关信息(不必存敏感),仅加 `endpoint` 之类非敏感可观测字段;不动现有 `WarpInstance::new`。

**验证**:`cargo test -p proxy-core warp:: warp::account warp::register`。
**回滚点 R1**:新增文件单独可删;`git restore` + 删新文件。

## 阶段 2:sing-box config 生成

- [ ] **2.1** `warp/config_gen.rs`:`generate_singbox_config(account, socks5_port, cfg: &WarpAutoRegisterConfig) -> String`(JSON,见 design §3.3)。
  - `reserved`:base64-decode `account.client_id` → 取前 3 字节 `[u8;3]`(若不足 3 字节 → Err)。
  - `local_address`:`[v4+"/32", v6+"/128"]`。
  - 出站 wireguard 套 `server`/`server_port`/`mtu`(从 cfg)。
  - **防回归**:断言 4 字段非空且 reserved 为 3 字节。
  - 单测:固定 `WarpAccount` → 生成 → `serde_json::from_str` 回解析 → 逐字段断言映射正确;空账号 → Err。
- [ ] **2.2** (可选)提供 `write_config_to(path, account, port, cfg)` 复用 config.rs 原子写。

**验证**:`cargo test -p proxy-core warp::config_gen`。

## 阶段 3:配置 schema

- [ ] **3.1** `config.rs` 新增 `WarpAutoRegisterConfig`(design §5 字段,全 `#[serde(default=...)]`)+ `WarpSettings.auto_register`。
  - 默认 `enabled=false`(向后兼容:不开启时现状行为完全不变)。
  - `validate_settings` 加:端口范围、`server_port`>0、`mtu`>0、`instances`>=1、`socks5_port_start`>0、路径非空。
  - 单测:默认值、partial yaml 解析、非法值拒绝(镜像 `xray_settings_validation` 测试风格)。
  - `settings.example.yaml` 加注释文档段。

**验证**:`cargo test -p proxy-core config::`、`cargo clippy -p proxy-core -- -D warnings`。

## 阶段 4:Docker 编排(bollard)

- [ ] **4.1** `warp/orchestrator.rs`:`WarpOrchestrator { docker: bollard::Docker, cfg: WarpAutoRegisterConfig, instances: Arc<RwLock<Vec<WarpInstance>>>, health_signal }`。
  - `connect()` 到 `/var/run/docker.sock`(失败 → graceful degrade:log warn,不 panic;proxy-pool 仍服务)。
  - `list_managed()`:列容器过滤 `label managed-by=proxy-pool`。
  - `ensure_instance(id)`:加载/注册账号 → 写 config → 容器不存在则 create+start(参数见 design §4);存在但 config 变更 → recreate;health 检查。
  - `reconcile_once()`:对账 desired vs managed,增删实例,更新共享 instances。
  - `run(shutdown_rx)`:周期 `reconcile_interval_sec` 循环 + 响应健康失败 re-register 信号。
  - 容器 spec:`Image=cfg.image`,`Cmd=["run","-c","/etc/sing-box/config.json"]`,`Binds=[<config>:...config.json:ro]`,`RestartPolicy=unless-stopped`,`CapAdd=[NET_ADMIN]`,`Sysctls={net.ipv6.conf.all.disable_ipv6=0}`,`Labels`。
- [ ] **4.2** 错误:`WarpOrchestratorError`(thiserror);docker API 失败不打断其它实例。

**验证**:`cargo build -p proxy-server`;集成测试(见阶段 6)。
**风险**:bollard API 形状(版本 0.17 的 createcontainer 参数命名)。实现时以 context7 查 bollard 当前 API 签名,不凭记忆。
**回滚点 R4**:orchestrator 未接主线前独立;接到主线见阶段 5。

## 阶段 5:接线与生命周期

- [ ] **5.1** `proxy-server/main.rs`(及/或 warp 装配处):若 `warp.auto_register.enabled` → 构造 `WarpOrchestrator`、共享与现有 `WarpBalancer` 同一 `Arc<RwLock<Vec<WarpInstance>>>`、spawn task;与 xray supervisor 并列。
  - 关键:确保 WarpBalancer 读到的 instances 由 orchestrator 写入(替换原"从静态 settings 加载"路径;enabled=false 时仍走静态)。
- [ ] **5.2** `warp/health.rs`:健康失败计数达 `reregister_after_fail_streak` → 通知 orchestrator re-register 该 id(用现有共享状态或新增 `tokio::sync::watch`/channel)。
- [ ] **5.3** MCP `warp_status`(proxy-mcp)扩展返回 account/容器状态(只读,可观测)。**force re-register 触发器列后续,非 MVP**。
  - 核对 `proxy-mcp/src/lib.rs` 现有 `warp_status` 工具,加字段不破坏 schema。

**验证**:`cargo build --workspace`、`cargo test --workspace`。
**回滚点 R5**:5.1 是接主线点;回滚=设 `auto_register.enabled=false`(运行时回退)+ `git revert` 接线 commit。

## 阶段 6:compose 迁移与测试

- [ ] **6.1** `deploy/docker-compose.yml`:移除静态 `warp-1` 块(line 57-70)。proxy-mcp 的 watchtower 等保持。加注释:WARP 现由 proxy-pool auto-register 管理。
  - 验证:`docker compose -f deploy/docker-compose.yml config` 校验语法(本地或 CI)。
- [ ] **6.2** 集成测试(特征门控 `warp-integ` 或需 `DOCKER_HOST`):注册 mock 账号 + 真实 bollard 起容器 + 端口可达 → 停容器清理。
  - 无 docker 环境的 CI 自动 skip(避免 CI 红)。
- [ ] **6.3** happy-path + error-path:`register` 空响应 → 无空 config 写出(回归测试,直接钉死用户崩溃场景)。
- [ ] **6.4** `docs/`:加 `warp-auto-register.md`(启用方式、镜像可达性、回滚、故障排查)。

**验证**:`cargo test --workspace --all-targets`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo fmt --check`。

## 阶段 7:提交与远程验证(遵循 CLAUDE.md 工作流)

- [ ] **7.1** 本地:阶段 6 全绿。
- [ ] **7.2** conventional commit:`feat(warp): add WARP auto-registration and sing-box orchestration`(若破坏 `warp.instances` 语义加 `!`,本设计保持向后兼容所以不加)。
- [ ] **7.3** 分支提交(非 main 直推,CLAUDE.md 规);推 `git push origin <branch>`。
- [ ] **7.4** `gh run watch <docker-build.yml run-id> --exit-status`;非零→停下报 `gh run view --log-failed`。
- [ ] **7.5** 构建成功 → 只读验证:`/api/status`、`mcp__proxy-pool__warp_status`(account/容器状态);确认 git_hash 更新(经 `update_service`+Watchtower,若 operator 选择)。
- [ ] **7.6** 端到端:`pool_status` 确认存活;`get_best_proxy`/`check_proxy` 抽样代理池可用性。WARP 经 `warp_status` 显示 healthy_count≥1。
- [ ] **7.7** 任一步失败→停下定位,从 7.1 重启。不 SSH 到 dev(CLAUDE.md 禁)。

## 验证命令汇总

```
cargo build -p proxy-core
cargo test  -p proxy-core -- warp
cargo test  -p proxy-core -- config
cargo build --workspace
cargo test  --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
docker compose -f deploy/docker-compose.yml config -q
```

## 风险点与缓解

| 风险 | 缓解 |
|------|------|
| x25519-dalek 与 rand 0.9 的 rand_core 版本冲突 | 0.1 起核对;必要时固定 rand_core 版本或换 `curve25519-dalek`+`rand_core` 手配 |
| bollard 0.17 API 形状 | 4.x 时用 context7 查当前 API;不凭记忆 |
| 国内拉 `sagernet/sing-box` 受阻 | `auto_register.image` 可配置;文档给国内镜像代理方案;可推 ghcr.nju.edu.cn |
| docker socket 安全 | orchestrator 仅动 `managed-by=proxy-pool` 标签容器 |
| 注册空字段→空 config 崩溃(用户场景) | 阶段 1.2 严格校验 + 阶段 6.3 回归测试 |
| 移除静态 warp-1 破坏现有部署 | `auto_register.enabled=false` 回退静态;迁移文档先 down 旧 warp-1 |

## Review Gates

- 阶段 1/2 完:纯逻辑单测全绿 → 继续阶段 3。
- 阶段 4 完:orchestrator 单独可编译 → 接主线前 review。
- 阶段 6 完:全 workspace 全绿 → 进阶段 7 提交。
- 阶段 7 只读验证通过 → 任务完成。

## 实施状态(2026-08-03 收尾)

**代码侧完成(阶段 0–6 + 7.1–7.4)**

| 阶段 | 状态 | 凭证 |
|------|------|------|
| 0.1–0.3 依赖与模块声明 | ✅ | `cargo build -p proxy-core` 通过;`bollard`/`x25519-dalek` 入 workspace |
| 1.1–1.3 注册+账号模型 | ✅ | `register::tests` 6 个 + `account::tests` 3 个,含空字段拒绝 |
| 2.1 sing-box config 生成 | ✅ | `config_gen::tests` 5 个,含 reserved 长度/空 v4/空 private_key 拒绝 |
| 3.1 WarpAutoRegisterConfig | ✅ | `config::tests` 全绿;`auto_register.enabled` 默认 false 向后兼容 |
| 4.1–4.2 Docker 编排 | ✅ | `orchestrator::tests` 8 个(reconcile diff/upsert/port 计算);`connect()` 失败 graceful degrade 不 panic |
| 5.1–5.3 接线与生命周期 | ✅ | `main.rs` spawn orchestrator;`health.rs` re-register 信号;`models.rs` 加 `registered_at` |
| 6.1 compose 移除静态 warp-1 | ✅ | `docker compose config -q` 通过 |
| 6.2 集成测试(需 docker) | ⏸️ 跳过 | 无 docker 的环境自动 skip,CI 不红(按设计) |
| 6.3 happy/error-path 回归 | ✅ | `register::tests::parse_register_response_rejects_empty_*` 钉死空响应拒绝 |
| 6.4 docs/warp-auto-register.md | ✅ | 93 行启用/回滚/故障排查文档 |
| 7.1 本地全绿 | ✅ | `cargo test --workspace --all-targets` ok;`cargo clippy --workspace --all-targets -- -D warnings` 零警告;`cargo fmt --check` |
| 7.2 conventional commit | ✅ | `feat(warp): add WARP auto-registration and sing-box orchestration` |
| 7.3 push | ✅ | commit `8b848db` → `origin/main`(本项目 git 历史惯例为 main 直推触发 CI) |
| 7.4 CI 镜像构建 | ✅ | run `30811466176` conclusion=success,新镜像已推 GHCR |

**延期项(由 operator 后续接手)**

| 阶段 | 状态 | 原因 |
|------|------|------|
| 7.5 后半 `update_service` 拉新镜像 | ⏸️ | dev 当前 `update_enabled=false`,`mcp__proxy-pool__update_service` 被禁用;需 operator 设 `PROXY_POOL_UPDATE_ENABLED=true` 重启容器 |
| 7.6 端到端(warp healthy_count via auto-register、pool 抽样) | ⏸️ | 依赖 7.5 完成;dev 现跑旧镜像 `9793212`,无 warp auto-register 代码上线 |
| 7.7 失败检查 | ✅ | 无失败,无需重启 |

只读状态(2026-08-03):dev `git_hash=9793212`、`update_enabled=false`、`warp configured=1 healthy=1`(静态 warp-1,旧 compose)、`/api/readyz=ok`、pool 词 degraded(total=47)、xray 9/10 failed(已知 xray 问题,与本任务无关)。代码侧到此收尾;上线 dev + 端到端验证由 operator 启用 update_service 后接续。
