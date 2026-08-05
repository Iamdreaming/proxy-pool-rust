# Pending encrypted ZSet reclaim

## Background

`pending:encrypted:{ss|vmess|trojan|vless}` ZSets are written by `PendingStore::store_batch` (`proxy-sub/src/pending.rs:32-41`) but never removed — no `ZREM` exists anywhere in `proxy-sub`/`proxy-xray`. The pending ZSet currently serves two roles that conflict with naive removal:

1. **Activation queue** — nodes awaiting xray relay promotion (`OutboundSync::sync_once` reads it via `get_pending`, `outbound_sync.rs:152`).
2. **Subscription roster** — `OutboundSync`'s stale-active cleanup (`outbound_sync.rs:374-404`) tears down any active node whose tag is NOT in the current `pending` batch. I.e. "still subscribed" == "still in pending".

Because `store_batch` upserts by member JSON and never removes absent members, nodes dropped by a subscription source linger in Redis → `count_pending` grows monotonically with subscription churn.

## Goal

Reclaim pending members so the pending store tracks the **current subscription roster** (bounded, no churn-leak), without breaking the stale-active cleanup that depends on it.

## Key design correction (vs original plan)

The original F1 ("remove on activation") is **REJECTED** — it causes a regression. `sync_once` reads `pending` at cycle start (`outbound_sync.rs:152`) into an in-memory snapshot, then at cycle end tears down active nodes whose tag is not in that snapshot (`outbound_sync.rs:374-404`). If activation removed the pending member, every freshly-activated node would be absent from the NEXT cycle's `get_pending` snapshot → falsely judged stale → torn down. The whole active set would drain cycle-over-cycle.

Root cause: removal must happen where the **current roster is known** — the subscription refresh layer (`proxy-sub`), not the activation layer (`proxy-xray`).

## Requirements

### F1: Subscription refresh reconciles pending (primary fix)
In `proxy-sub/src/ops.rs`, after a successful **`refresh_all`** apply pass, remove pending members whose node is no longer present in the refreshed batch. Mechanism: for each label, read existing pending members (`get_pending` all), parse to `SubscriptionProxy`, compute `dedup_key` (`host:port:protocol_label`), and `ZREM` any member whose `dedup_key` is not in the union of this refresh's staged-encrypted `dedup_key`s. This makes pending == current roster, which also makes `OutboundSync`'s stale-active cleanup correct (roster is truth).

- Reconcile runs ONLY in `refresh_all` (cross-source union), NOT in `refresh_source` (single source would delete other sources' members).
- Only when `mode.applies()` (Apply); Preview never mutates pending.
- Reconcile must aggregate staged encrypted `dedup_key`s across ALL entries in this `refresh_all` call before computing the diff.

### F2: Xray teardown removes pending member (enhancement)
In `OutboundSync::teardown_active_node` (`outbound_sync.rs:593-645`), best-effort `ZREM` the node's pending member on `HealthFailed` (and optionally `StaleRemoved`). This prevents a known-bad node from being re-activated within the same subscription-refresh interval. Safe: teardown acts only on a node leaving the active set; it does NOT affect other active nodes' stale detection. A node dropped here is naturally re-added to pending by the next subscription refresh (F1's `store_batch`), so it is not permanently lost — equivalent to a backoff to the next refresh.

### F3: New PendingStore methods
Add to `proxy-sub/src/pending.rs`:
- `remove(label, member)` — single `ZREM`.
- `reconcile(label, keep_dedup_keys: &HashSet<String>)` — read all members, parse, `ZREM` any whose `dedup_key` is not in `keep`. Returns count removed. (Or expose `all_pending(label)` + `remove_batch` and do the diff in `ops.rs`; either is fine — pick the one that keeps `ops.rs` simple.)

### F4: count_pending disposition
`PendingStore::count_pending` (`pending.rs:63`) stays (F1's test uses it to prove boundedness); expose via a debug assertion in tests only. Do NOT add an MCP/API surface in this task.

## Non-Goals

- Do NOT remove pending members on xray activation (rejected — see design correction).
- Do not change pending ZSet key structure or score (timestamp) semantics.
- Do not add a TTL sweeper job (F1 reconcile on refresh is the bound).
- Do not add a `retry_count` field (F2 + refresh backoff is sufficient; revisit if counts still grow).
- Do not change the encrypted→xray admission pipeline.
- Do not reconcile on `refresh_source` (single-source); only `refresh_all`.

## Acceptance Criteria

- [ ] Unit test (proxy-sub): after `refresh_all` with batch {A, B}, then `refresh_all` with batch {B, C}, the pending ZSet contains exactly {B, C} (A removed, C added) — no monotonic growth.
- [ ] Unit test (proxy-xray): `teardown_active_node(HealthFailed)` removes the node's pending member.
- [ ] `OutboundSync` stale-active cleanup still works: a node subscribed in the latest `refresh_all` is NOT torn down (regression guard for the rejected F1).
- [ ] `count_pending` is bounded across refresh churn.
- [ ] `cargo test -p proxy-sub -p proxy-xray` green; `cargo clippy -p proxy-sub -p proxy-xray -- -D warnings` clean.

## Validation

```
cargo test -p proxy-sub -p proxy-xray
cargo clippy -p proxy-sub -p proxy-xray -- -D warnings
cargo fmt --all --check
```
