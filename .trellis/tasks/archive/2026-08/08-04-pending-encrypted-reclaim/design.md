# Design: pending encrypted ZSet reclaim

## Why removal on activation is rejected

`OutboundSync::sync_once` (`outbound_sync.rs:141-411`):

1. Reads `pending = get_pending(label, max_active_nodes)` at the top (`:152-162`) — a snapshot.
2. Iterates `pending` to activate nodes (`:164-372`), upserting pool entries + active registry.
3. At the end, the stale-active cleanup (`:374-404`) tears down any active node whose tag is NOT in the `pending` snapshot — "still in the pending batch" == "still subscribed".

If we `ZREM` the pending member on activation (the original F1), then in the SAME cycle the in-memory `pending` snapshot is unaffected (good), but the NEXT cycle's `get_pending` will no longer contain that node → its tag is absent → stale cleanup tears it down (`StaleRemoved`). Every freshly-activated node would be drained one cycle later.

Root cause: the pending ZSet is the subscription-roster signal for stale detection, not just an activation queue. Removal must happen where the current roster is known — the subscription refresh layer — not the activation layer.

## Correct reclaim point: subscription refresh

`proxy-sub/src/ops.rs`:

- `run_entry` (single source, `:558`) builds `staged_encrypted` for ONE entry. It MUST NOT reconcile, because multiple sources write to the same `pending:encrypted:{label}` ZSet; reconciling inside `run_entry` would delete other sources' members.
- `refresh_all` (`:365-378`) loops over ALL entries via `exec_entry` → `run_entry`. This is the only place with the cross-source union.

### Reconcile mechanism (F1)

After the `refresh_all` apply pass completes, for each label (`ss`/`vmess`/`trojan`/`vless`):

1. Collect `keep_keys = union of staged_encrypted[*].dedup_key()` across all entries this pass.
2. `pending.reconcile(label, &keep_keys)`:
   - Read all members via `get_pending(label, usize::MAX)` (or a new `all_pending(label)`).
   - Parse each to `SubscriptionProxy`, compute `dedup_key` = `host:port:protocol_label`.
   - For each member whose `dedup_key` NOT in `keep_keys`, `ZREM` it.
   - Return count removed.

Member matching uses `dedup_key` (not raw member-string equality) because subscription sources can rotate credentials/fields for the same host:port:protocol, producing a different member JSON for the same logical node. Matching by `dedup_key` keeps the node alive across credential rotation; matching by member string would leak stale members. Conversely, a node genuinely dropped from the source produces no new `store_batch` entry, so its old member's `dedup_key` is absent from `keep_keys` → removed.

### Why `dedup_key` over host:port:protocol_label string

`SubscriptionProxy::dedup_key()` (`proxy-sub/src/models.rs:128-135`) = `format!("{}:{}:{}", host, port, protocol_label)`. This is stable across credential rotation and uniquely identifies a logical node within a label.

## F2: xray teardown (enhancement)

`teardown_active_node` (`outbound_sync.rs:593-645`) has the `XrayNode` which stores the original `SubscriptionProxy` JSON (the `config_json` field set at `outbound_sync.rs:307`). On `HealthFailed`, best-effort `ZREM` that member from `pending:encrypted:{label}`. Implementation:

- Add `PendingStore::remove_member_json(label, &str)` (ZREM by raw member string — here the JSON IS the stored member, exact match is safe).
- In `teardown_active_node`, derive the label from `node.protocol_label` and call `pending_store.remove_member_json(label, &node.config_json)` inside the `HealthFailed` arm. Best-effort (warn on err); `StaleRemoved` arm: the member is already absent (that's why it's stale) — call is a no-op, include for symmetry or skip.

This stops a known-bad node from re-activating within the same refresh interval. The next subscription `refresh_all` re-stores it via `store_batch` (F1 reconcile keeps it because it's back in the source batch), so it is re-offered — a natural backoff to the refresh interval (default 3600s), not a permanent loss.

## Stale-active cleanup still correct after F1

With F1, pending == current subscription roster. An active node still in the subscription has its pending member (refreshed by `store_batch`) → tag IS in the `pending` snapshot → NOT stale. A node dropped from the subscription has its pending member removed by reconcile → tag NOT in snapshot → stale → torn down (correct). So F1 makes stale detection MORE correct, not less.

## Risks

- **F1 over-deletes if `refresh_all` doesn't iterate a disabled source**: disabled sources (`enabled: false`) aren't in `entries`, so their members aren't in `keep_keys` → their pending members would be removed by reconcile. This is INTENDED (a disabled source's nodes should not stay pending), but confirm it matches operator intent. If disabled sources should retain pending, gate reconcile to only labels touched this pass — but that re-introduces growth for untouched labels. Default: reconcile removes disabled sources' members (matches "pending == active roster").
- **F1 single `refresh_all` must aggregate across all entries before diffing**: reconciling per-entry (inside `run_entry`) is WRONG (deletes other entries' members). Reconcile must run ONCE at the `refresh_all` level after the loop.
- **`get_pending` limit**: `get_pending(label, limit)` caps results. Reconcile needs ALL members → use `usize::MAX` or add `all_pending(label)`. Reconcile itself is O(members) and runs once per refresh (3600s), so cost is fine.

## Rollback

- F1: revert the `refresh_all` reconcile call + `PendingStore::reconcile`/`all_pending`. Pending returns to churn-leaking (pre-existing).
- F2: revert the `remove_member_json` call in `teardown_active_node`. Independent of F1.
