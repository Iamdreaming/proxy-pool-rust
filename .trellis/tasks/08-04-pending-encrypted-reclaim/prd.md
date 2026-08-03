# Pending encrypted ZSet reclaim

## Background

`pending:encrypted:{ss|vmess|trojan|vless}` ZSets are written by `PendingStore::store_batch` (`pending.rs:32-41`) but never removed — no `ZREM` exists anywhere in `proxy-sub`/`proxy-xray`. `OutboundSync::teardown_active_node` (`outbound_sync.rs:593-645`) removes the pool entry and xray config but not the pending member. Result: failed/stale nodes are re-admitted forever and `count_pending` grows monotonically.

## Goal

Reclaim pending ZSet members so the pending store is bounded and nodes are not re-admitted indefinitely.

## Requirements

### F1: Remove on activation
Add `PendingStore::remove(label, member)`/`remove_batch` (`zrem`). Call it when a pending node is successfully promoted to Active (`outbound_sync.rs:348-370`), so the pending member is gone once it is in the pool.

### F2: Teardown policy
On `teardown_active_node` (`outbound_sync.rs:593-645`), do NOT re-queue to pending by default (current behavior already does not re-queue — confirm and keep). To bound retries for pre-activation failures, optionally add a `retry_count` field on the pending member and drop after N tries. MVP: skip the retry counter; rely on F1 (activation removes) + no re-queue on teardown. Track the retry counter as a follow-up if counts keep growing.

### F3: count_pending disposition
If `PendingStore::count_pending` (`pending.rs:63`) is to be kept, expose it via MCP/API; otherwise delete it in C8. Decide here.

## Non-Goals

- Do not change pending ZSet key structure or score (timestamp) semantics.
- Do not add a TTL sweeper job (rely on activation removal + no re-queue).
- Do not change the encrypted→xray admission pipeline.

## Acceptance Criteria

- [ ] Unit test: a node promoted to Active is removed from `pending:encrypted:{label}`.
- [ ] `count_pending` does not grow monotonically across activate/teardown cycles.
- [ ] No `ZREM` regression on concurrent activation (activation removes only the one member).

## Validation

```
cargo test -p proxy-sub -p proxy-xray
cargo clippy -p proxy-sub -p proxy-xray -- -D warnings
```
