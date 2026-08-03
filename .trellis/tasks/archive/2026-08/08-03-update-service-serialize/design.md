# Design: update_service 并发串行化与取消

## Options Considered

### Option A: `tokio::sync::Mutex<()>` 串行闸(try_lock)
`ProxyPoolMcp` 加字段 `update_lock: Arc<tokio::sync::Mutex<()>>`。`update_service` 在 spawn 前 `update_lock.try_lock()`:
- 占用成功 → spawn `run_update`,在任务体内持有 guard 直到结束(成功/失败/超时)→ 自动释放。
- 占用失败(已有任务跑)→ 立即返回 `already_in_progress`,不改 `update_status`。

**取舍**:最简单,改动面最小(只动 struct + `update_service` fn,不碰 `run_update`/`docker_api_post`)。缺点:`try_lock` 语义清晰但 guard 跨 `tokio::spawn` 边界移动需 `'static`(Mutex guard move 进 spawn 闭包——可行,owned guard)。

### Option B: `tokio::sync::Semaphore` 容量 1
同 A 但用 `Semaphore::try_acquire_owned()`。语义等价,OwnedSemaphorePermit move 进 spawn 自动 drop。

**取舍**:与 A 等价,A 用 Mutex 语义更直白(本场景就是"单写锁"),选 A。

### Option C: 用 `update_status` 状态做软闸
读 `update_status == in_progress` → 若是返回 already_in_progress。不加新锁,复用现有 `Arc<RwLock<UpdateStatusSnapshot>>`。

**取舍**:有 TOCTOU 窗口(读 in_progress → spawn 之间另一调用也读到 in_progress → 都返回 already 或都 spawn),且 `update_status` 是快照不保证可见性。**不可靠,否决**。

## Chosen Design

**Option A**:`Arc<tokio::sync::Mutex<()>>` + `try_lock`,guard move 进 `tokio::spawn` 闭包。

```rust
// struct ProxyPoolMcp 新增字段(line 410 附近)
update_lock: Arc<tokio::sync::Mutex<()>>,

// ProxyPoolMcp::new 初始化(line 430 附近)
update_lock: Arc::new(tokio::sync::Mutex::new(())),

// update_service(line 874 附近,record_update_status in_progress 之后)
let lock = self.update_lock.clone();
match lock.try_lock_owned() {            // Arc<sync::Mutex> → try_lock_owned() 拿 owned guard
    Ok(guard) => {
        self.record_update_status(UpdateStatusSnapshot::in_progress(&config)).await;
        let update_status = self.update_status.clone();
        let cfg = config.clone();
        tokio::spawn(async move {
            let _g = guard;             // 持有到任务结束
            let timeout = std::time::Duration::from_secs(UPDATE_SERVICE_TIMEOUT_SECS);
            if tokio::time::timeout(timeout, run_update(update_status.clone(), cfg.clone()))
                .await.is_err()
            {
                *update_status.write().await = UpdateStatusSnapshot::failed(
                    &cfg,
                    format!("update timed out after {UPDATE_SERVICE_TIMEOUT_SECS}s"),
                );
            }
            // guard drop 在此 → 闸释放
        });
        to_json(serde_json::json!({ "status":"update_started", ... }))
    }
    Err(_) => {
        // 已有更新进行中,不改 update_status
        let snap = self.update_status.read().await.clone();
        to_json(serde_json::json!({
            "status": "already_in_progress",
            "message": "Another update_service run is in flight; not starting a duplicate pull.",
            "recorded_at_unix_secs": snap.recorded_at_unix_secs,
            "image": config.image,
            "container_name": config.container_name,
        }))
    }
}
```

注:`tokio::sync::Mutex::try_lock_owned()` 需要 `Arc<tokio::sync::Mutex>`(owned guard 可跨 spawn)。若该 API 不可用,用 `tokio::sync::Mutex::try_lock()` + 把 `Arc<Mutex>` clone 进 spawn,在 spawn 内 `try_lock()`(由于 spawn 前已确认 lockable,spawn 内 lock 几乎即时成功);但更稳的是 `try_lock_owned`。实现时以 context7 查 `tokio::sync::Mutex` 当前 owned guard API,**不凭记忆**。

## 数据流

```
update_service(调用 N)
  ├─ try_lock_owned(update_lock)
  │   ├─ Ok(guard) → record in_progress → spawn(run_update 持 guard) → 返回 update_started
  │   └─ Err → 读 update_status 快照 → 返回 already_in_progress(无 spawn,无 pull)
  └─ run_update 内 → docker pull /images/create → Watchtower recreate → record terminal status
       └─ 任务结束 → guard drop → 闸释放
```

无新 API、无 schema 破坏。`already_in_progress` 是新增返回分支(客户端按 `status` 字段容错,不影响 `update_status` 轮询)。

## F3(取消传播)— 降级处理

F3 需要把 `CancellationToken` 透传进 `docker_api_post` → `read_http_response` 的 `tokio::time::timeout` read loop,在 select 分支里同时 await cancel。改动面大(5 个 docker_api_* 函数 + read_http_response 签名都要加 token 参数),且本次并发坑的核心是 F1——**MVP 只做 F1+F2,F3 标 `Future`**(在 prd/implement 留 TODO,后续单开任务)。F1 串行后,残留并发 pull 问题根除(同一时刻只一个 pull),F3 的"单个 pull 被取消"非必需。

## 兼容性

- 工具 schema 不变(`update_service` 仍 0 参数)。
- 返回 JSON:`update_started` 不变;新增 `already_in_progress` 分支(客户端容错)。
- `update_status` 快照语义不变(串行闸不改写状态)。
- proxy-mcp 容器重启 → `update_lock` 重置(单进程内存,符合设计)。

## 回滚

仅 `crates/proxy-mcp/src/lib.rs` 改动(新字段 + `update_service` 分支),`git revert <commit>` 即回滚;运行时回退=部署旧镜像(CLAUDE.md 工作流)。

## 验证

- `cargo build -p proxy-mcp`
- `cargo test -p proxy-mcp`(新增并发串行闸单测:两次 try_lock_owned 第二次 Err)
- `cargo clippy -p proxy-mcp -- -D warnings`
- 行为(部署后可选):并发两次 native MCP `update_service`,第二次应返回 `already_in_progress`
