# Implementation Plan: update_service 并发串行化与取消

MVP 只做 F1(串行闸)+ F2(状态可见);F3(取消传播)标 TODO 不实现。单文件改动 `crates/proxy-mcp/src/lib.rs`。

## 阶段 1:查 API 签名(不凭记忆)

- [ ] **1.1** 用 context7 查 `tokio::sync::Mutex::try_lock_owned` 当前签名(返回 `Result<MappedOwnedMutexGuard, TryLockError>` 或同类 owned guard)。确认 owned guard 能 move 进 `tokio::spawn` 闭包(`'static + Send`)。若 API 不存在/不稳定,降级用 `Arc<tokio::sync::Mutex<()>>` clone 进 spawn,spawn 内 `try_lock()`(此时外层已确认无竞争,内层 lock 应即时成功;但理论有竞态——优先 try_lock_owned)。
  - 验证:写出实际 API 调用形式,确认编译。

## 阶段 2:struct 字段 + new

- [ ] **2.1** `crates/proxy-mcp/src/lib.rs` `ProxyPoolMcp`(line 404-412)新增字段 `update_lock: Arc<tokio::sync::Mutex<()>>`。
- [ ] **2.2** `ProxyPoolMcp::new`(line 425-433)初始化 `update_lock: Arc::new(tokio::sync::Mutex::new(()))`。
- [ ] **2.3** 确认 `#[derive(Clone)]`(line 404)仍适用——`Arc<Mutex>` 是 Clone,OK,无需动。
  - 验证:`cargo build -p proxy-mcp` 通过。

## 阶段 3:update_service 串行分支

- [ ] **3.1** `update_service`(line 844-897)在 `self.record_update_status(in_progress)` 之前插入串行闸逻辑(见 design 代码块):
  - `let lock = self.update_lock.clone();`
  - `match lock.try_lock_owned() { Ok(guard) => { /* 原 in_progress + spawn,guard move 进闭包 */ } Err(_) => { /* 返回 already_in_progress */ } }`
- [ ] **3.2** spawn 闭包内第一行 `let _g = guard;` 持有到任务结束(成功/失败/超时 drop → 闸释放)。
- [ ] **3.3** `already_in_progress` 分支:读 `self.update_status.read().await.clone()` 拿 `recorded_at_unix_secs`,返回 JSON,不改写 `update_status`。
  - 验证:`cargo build -p proxy-mcp` + `cargo clippy -p proxy-mcp -- -D warnings`。

## 阶段 4:F3 TODO 标注

- [ ] **4.1** 在 `run_update`(line 1050)和 `docker_api_post`/`read_http_response` 附近加 `// TODO(F3): propagate CancellationToken to abort in-flight docker pull on timeout/cancel. See task 08-03-update-service-serialize.` 注释,不实现。
  - 验证:grep 确认注释在位。

## 阶段 5:单测

- [ ] **5.1** 在 `mod tests`(line ~2100 附近,已有 `test_update_service_config_*`)新增 `test_update_lock_serializes_concurrent_spawns`:构造 `ProxyPoolMcp`,持有一个 `try_lock_owned` guard 模拟"已有任务",再调 `update_service`(或直接测 `update_lock.try_lock_owned()` 第二次返回 Err)。验证第二次不 spawn。
  - 注:`update_service` 是 `#[tool_router]` 方法,直接调需绕过 MCP 框架。简化为只测 `update_lock` 语义:两次 `try_lock_owned()` 第二次 Err,drop 第一次后第二次 Ok。
- [ ] **5.2** 确认现有 `test_update_service_config_defaults_to_disabled`、`test_update_service_config_from_lookup` 仍通过。
  - 验证:`cargo test -p proxy-mcp`。

## 阶段 6:workspace 全验证

- [ ] **6.1** `cargo fmt --check`
- [ ] **6.2** `cargo build --workspace`
- [ ] **6.3** `cargo test --workspace --all-targets`
- [ ] **6.4** `cargo clippy --workspace --all-targets -- -D warnings`

## 阶段 7:提交与远程验证(遵循 CLAUDE.md 工作流)

- [ ] **7.1** 本地阶段 6 全绿。
- [ ] **7.2** conventional commit:`fix(mcp): serialize update_service runs to prevent concurrent docker pull stalls`。
- [ ] **7.3** `git push origin main`(本项目 git 历史惯例 main 直推触发 CI;不建分支)。
- [ ] **7.4** `gh run watch <docker-build.yml run-id> --exit-status`。非零→停下 `gh run view --log-failed`。
- [ ] **7.5** 构建成功后:等 dev 上线(`update_service` 自身仍可拉新镜像,但注意先确认无 `in_progress` 残留再调,避免踩刚修的并发坑——讽刺的是,旧 dev 镜像仍有 bug,需小心)。调 `update_service` 升级到新镜像。
- [ ] **7.6** 验证新镜像 `git_hash` = 本次 commit;并发两次 `update_service`,第二次应返回 `already_in_progress`(行为验证修复生效)。
- [ ] **7.7** 任一步失败→停下定位,从 7.1 重启。不 SSH(CLAUDE.md 禁)。

## 验证命令汇总

```
cargo build -p proxy-mcp
cargo clippy -p proxy-mcp -- -D warnings
cargo test -p proxy-mcp
cargo fmt --check
cargo build --workspace
cargo test --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
```

## 回滚点

- R1(阶段 2 后):仅加 struct 字段+new,无逻辑改动;`git restore crates/proxy-mcp/src/lib.rs`。
- R2(阶段 3 后):串行闸已接,但 spawn 行为可回退到入场即 spawn;`git restore`。
- R3(阶段 7 前):全本地验证绿;不 push 即不上线。

## Review Gates

- 阶段 1:API 签名确认 → 进 2。
- 阶段 3 完:clippy 过 → 进 4/5。
- 阶段 6 完:workspace 全绿 → 进 7 提交。
- 阶段 7.6:并发行为验证第二次返回 `already_in_progress` → 任务完成。
