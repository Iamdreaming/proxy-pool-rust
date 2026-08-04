# Implementation Plan: pending encrypted ZSet reclaim

## Active task
.trellis/tasks/08-04-pending-encrypted-reclaim

## Steps

### F3 first (new PendingStore methods) — `crates/proxy-sub/src/pending.rs`
- [ ] Add `pub async fn all_pending(&self, protocol_label: &str) -> Result<Vec<SubscriptionProxy>>` — same as `get_pending` but `zrange(0, -1)` (all members, ascending by timestamp; order irrelevant for reconcile). (Or reuse `get_pending(label, usize::MAX)`; pick whichever is cleaner — prefer a dedicated `all_pending` for clarity.)
- [ ] Add `pub async fn remove_member_json(&self, protocol_label: &str, member: &str) -> Result<bool>` — `ZREM key member`, return whether removed.
- [ ] Add `pub async fn reconcile(&self, protocol_label: &str, keep_dedup_keys: &HashSet<String>) -> Result<usize>` — read `all_pending`, parse each, `ZREM` members whose `dedup_key()` is NOT in `keep`, return count removed. Best-effort per-member (warn + continue on parse/zrem err).
- [ ] Unit test: store {A, B, C}, reconcile keep {B} -> pending == {B}; verify via `all_pending`. Use a real-Redis skip-on-absent harness like proxy-core's (or extend the existing `pending.rs` test module with a `#[tokio::test]` that opens `redis://127.0.0.1:6379/9`, FLUSHDB, and self-skips). Match the isolation pattern used in `proxy-core/src/store.rs::test_redis_conn_db`.

### F1 (subscription refresh reconcile) — `crates/proxy-sub/src/ops.rs`
- [ ] In `refresh_all` (`:365-378`): collect the union of staged-encrypted `dedup_key`s across ALL entries this pass. Since `run_entry` currently stages internally, the cleanest minimal change is to have `exec_entry`/`run_entry` return (or stash on the handle) the staged-encrypted `dedup_key`s. Prefer: collect `keep_keys` by reading the staged encrypted nodes — inspect whether `run_entry` already returns enough in `SubscriptionSourceReport` (it has `report.protocol_counts` per label but NOT dedup keys). Simplest robust approach: after the `refresh_all` loop, for each label compute `keep_keys` from the CURRENT pending set MINUS members removed this pass is wrong; instead, have `run_entry` append its staged encrypted `dedup_key`s to a shared accumulator. Concretely: add a `staged_encrypted_keys: HashMap<String, HashSet<String>>` accumulator threaded into `exec_entry`/`run_entry` (label -> dedup keys), OR re-derive by re-running `partition` on the union — too costly. **Decision: thread an accumulator.**
- [ ] After the `refresh_all` loop, for each label in `["ss","vmess","trojan","vless"]` that was touched this pass, call `pending.reconcile(label, &keep_keys[label])`. Skip labels with empty `keep_keys`? No — empty keep means nothing subscribed this pass for that label; reconcile would clear all its members. That is correct ONLY if every source for that label was iterated. Default: reconcile all four labels using the accumulated `keep_keys` (empty = clear). If operator concern about disabled sources, revisit — but disabled sources aren't in `entries` so their nodes SHOULD clear. Document this in the report or a log line (`reconciled {removed} pending {label} members`).
- [ ] Gate: only when `mode.applies()` (Apply). Preview never reconciles.
- [ ] Unit test (proxy-sub ops): two-entry refresh where entry1 has {A,B}, entry2 has {C}; `refresh_all(Apply)` -> pending == {A,B,C}; then config change drops A, `refresh_all(Apply)` -> pending == {B,C}. Verify via `all_pending`. This requires constructing a `SubscriptionOpsHandle` with test entries — check if existing ops tests have a harness; if not, test `PendingStore::reconcile` directly (F3 test) + a lighter ops-level integration if feasible. At minimum the F3 unit test proves the mechanism; the ops-level wiring is verified by clippy + the xray stale-cleanup regression test below.

### F2 (xray teardown) — `crates/proxy-xray/src/outbound_sync.rs`
- [ ] `teardown_active_node` (`:593-645`): in the `TeardownKind::HealthFailed` arm (`:628-641`), after `mark_validation_failed`, best-effort `pending_store.remove_member_json(node.protocol_label, &node.config_json)` (wrap in `if let Err(e) = ... warn!`). Need `pending_store` accessible on `OutboundSync` — confirm the field exists (it does: `pending_store` used at `:153`). Need the node's protocol label + original member JSON — `XrayNode.config_json` (`outbound_sync.rs:307` stores `serde_json::to_string(node).unwrap_or_default()`). `node.protocol_label` — confirm `XrayNode` has it (set at `:304`). Match exactly the member string that `store_batch` wrote.
- [ ] `TeardownKind::StaleRemoved` arm: the member is already absent (stale), so `remove_member_json` is a no-op; include for symmetry or skip. Default: skip (avoid redundant Redis call); document.
- [ ] Unit test (proxy-xray): activate a node (insert pending member + active registry entry + pool entry), call `teardown_active_node(HealthFailed)`, assert pending member gone. May need a fake/test harness — check existing `outbound_sync.rs` tests; if none exist for teardown, add a focused `#[tokio::test]` with a stub `OutboundSync` or test the pending-removal via a helper that exercises `PendingStore::remove_member_json` + the teardown call shape.

## Entry points
- `crates/proxy-sub/src/pending.rs:32-69` (add methods), `:71-132` (test module)
- `crates/proxy-sub/src/ops.rs:365-378` (`refresh_all`), `:380-396` (`exec_entry`), `:558-724` (`run_entry`, staged_encrypted)
- `crates/proxy-xray/src/outbound_sync.rs:293-340` (XrayNode build, has protocol_label + config_json), `:593-645` (teardown), `:374-404` (stale cleanup — regression guard)

## Order
F3 (pending.rs methods + test) → F1 (ops.rs refresh_all reconcile) → F2 (xray teardown). F3 unblocks both.

## Validation
```
cargo test -p proxy-sub -p proxy-xray
cargo clippy -p proxy-sub -p proxy-xray -- -D warnings
cargo fmt --all --check
```
Also run `cargo test -p proxy-core` to ensure no break from shared types.

## Rollback
- F1: drop the reconcile call + accumulator in `refresh_all`.
- F2: drop the `remove_member_json` call in teardown.
- F3 methods can stay (unused is a clippy warning; gate with `#[allow(dead_code)]` or remove if both F1/F2 revert).
