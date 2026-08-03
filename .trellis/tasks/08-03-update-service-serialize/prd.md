# PRD: update_service 并发串行化与取消

## Background

`proxy-mcp` 的 `update_service` 工具(`crates/proxy-mcp/src/lib.rs::update_service`)用 `tokio::spawn` 在后台跑 `run_update`(inspect 容器 → `docker_api_post /images/create` 拉镜像 → 调 Watchtower recreate),300s 内部超时(`UPDATE_SERVICE_TIMEOUT_SECS`)。

**实测缺陷(2026-08-03 部署 6c50bf5 时捕获)**:
1. **无串行闸**:`update_service` 入场即 `tokio::spawn`,多次调用 = 多个 `run_update` 并发,各自发起 `docker pull` 同一镜像 → 在 dev docker daemon 上竞争同一镜像层 → 全部卡满 300s 超时 `failed: update timed out after 300s`。
2. **client 超时不取消 server 侧拉取**:LLM-bound MCP 桥接 60s 超时只切 client,**server 侧 `tokio::spawn` 的 `docker pull` 不被取消**,残留并发的 pull 进程继续在 daemon 占用,叠加下次调用。
3. 等并发 pull 全部超时清空后,**单独干净调用约 20s 即拉完 + recreate 成功**——证明镜像/NJU/Watchtower 链路本身正常,卡点纯是并发竞争。

`update_service` 是 dev 部署的唯一程序化路径(CLAUDE.md 部署工作流第 6 步),此并发坑会间歇性把部署卡 5min,必须修。

## Goal

让 `update_service` 在并发调用下安全:同一时刻最多一个 `run_update` 在跑,其余调用立即返回"已有更新进行中";并在 `run_update` 超时/取消时干净退出,不残留并发 pull 进程。

## Non-Goals

- 不改镜像源(NJU vs ghcr.io)、不改 `UPDATE_SERVICE_TIMEOUT_SECS`(300s)默认值、不动 Watchtower 配置。
- 不引入持久化队列或跨进程锁(单进程内串行即可,proxy-mcp 单实例)。
- 不改 `run_update` 的手写 HTTP over Unix socket 实现(那是另一个潜在重构面,本次只加并发控制层)。
- 不改 `update_status` 的 schema/语义。

## Requirements

### F1: 串行闸
`update_service` 在 `tokio::spawn` 前用一个进程内异步互斥(`tokio::sync::Mutex<()>` 或 `tokio::sync::Semaphore` 容量 1)做闸:
- 若已有 `run_update` 在跑 → 立即返回 `{"status":"already_in_progress", ...}`,不 spawn 新任务、不发起 docker pull。
- 闸在 `run_update` 终止(成功/失败/超时)后释放。
- 闸状态随 `ProxyPoolMcp` 共享(`Arc<...>`,与 `update_status` 同生命周期)。

### F2: 状态可见
- 串行闸触发时,`update_status` 不被改写(保留当前 `in_progress` 快照),返回值指明"已有更新进行中"并带当前 `recorded_at_unix_secs`。
- 正常 `update_started` 路径不变。

### F3: 取消传播(可选,MVP 可降级)
若实现成本允许:`run_update` 的 `docker pull`(`docker_api_post` 的 `read_http_response` read loop)响应 `CancellationToken`,在 `UPDATE_SERVICE_TIMEOUT_SECS` 触发或 client 主动取消时,中断 read loop,释放 Unix socket,避免残留 pull。**MVP 允许只做 F1+F2,F3 留 `Future` 标注**(本次并发坑的核心是 F1 串行,F3 是锦上添花)。

## Acceptance Criteria

- [x] 并发两次 `update_service` 调用:第二次立即返回 `already_in_progress`,不 spawn 第二个 `run_update`(代码 review + 行为测试)。
- [x] 串行闸释放后,后续 `update_service` 调用正常 spawn。
- [x] `run_update` 超时(300s)时闸被释放(不泄漏)。
- [x] `run_update` 成功路径行为不变(`update_started` → 拉 → Watchtower → `updated`)。
- [x] `cargo test -p proxy-mcp` 零失败;`cargo clippy -p proxy-mcp -- -D warnings` 零警告。
- [x] 现有 `update_service`/`update_status`/`record_update_status` 单测仍通过(若新增闸逻辑则加对应单测)。
- [ ] F3 若实现:`docker pull` 在取消令牌触发时能从 `read_http_response` 退出(单测或代码 review)。

## Constraints

- 仅改 `crates/proxy-mcp/src/lib.rs`(struct 字段 + `update_service` fn + 可能 `run_update` 签名)。
- 向后兼容:`update_service` 工具 schema 不变,返回 JSON 多一个 `status: already_in_progress` 分支(客户端容错)。
- proxy-mcp 容器重启后闸状态重置(单进程内存即可,无需持久化)。
