# Design: Feedback loop closure

## Problem framing

The pool has two state families: **scores** (driven by `mark_success`/`mark_failed`/`add`) and **availability flags** (`circuit_open`, `circuit_open_until`, gateway cooldowns, xray validation cooldowns). The feedback loop must close: an observation (validation or gateway tunnel result) updates state, and the next selection consults that state. Three structural defects break it:

1. **Reset never fires** — `circuit::reset`'s only caller (`mark_success_with_circuit`) is dead. State can go `closed → open` but never `open → closed` via code; only the time-aware `is_circuit_open` lets the window expire, and even then the stored `circuit_open` boolean stays `true`, so any consumer using the raw flag never recovers.
2. **Two alive semantics** — some consumers use `is_circuit_open` (time-aware), others use `raw.circuit_open`. Same proxy, different answer.
3. **Feedback not persisted** — xray active failures and gateway tunnel results update in-memory/ephemeral cooldowns but not the durable score/circuit state, so the periodic validator is the only thing that moves durable state, and the gateway ignores the xray validation cooldown entirely.

## Design decision: circuit breaker as the unified feedback entry

C1 and C3 are unified by making the existing circuit-breaker the single feedback primitive:

- **Success path (C1):** when a proxy is revalidated successfully, reset the breaker. Implemented as in-place reset inside `carry_forward_history`/`add`: if `circuit_open == true` but `is_circuit_open()` returns `false` (window expired), set `circuit_open = false`. Single-point fix covering the scheduler revalidate success path and the xray active success path without changing call sites. Fallback: explicit `mark_success_with_circuit` calls at the two success sites.
- **Failure path (C3):** an xray active node's first revalidation failure calls `mark_failed_with_circuit` (the same primitive the scheduler revalidate loop already uses). This writes `fail_count`, `last_check`, a failure sample, and possibly trips the breaker — durable and gateway-visible. The 2-consecutive-failure D1 teardown stays as the escalation above it.
- **Selection consumers (C1):** gateway `try_pool_candidates` and `apply_filter`'s alive check switch from `raw.circuit_open` to `is_circuit_open(p)`, so half-open proxies recover uniformly.

This keeps the surface small (one primitive, three call-site fixes) and avoids a parallel cooldown system.

## Per-child design notes

- **C2 (cleanup direction):** `cleanup_low_score` must iterate ascending. Cheapest: reverse the iterator before `take(limit)`, keep `limit` as a scan cap. No schema change. If `all()` is reused elsewhere expecting descending, keep `all()` descending and add an ascending variant or sort the taken slice ascending before the `min_score` filter.
- **C4 (pending reclaim):** add `PendingStore::remove(label, member)` (`ZREM`). Call on activation success (`outbound_sync.rs:348-370`). On teardown, MVP = do not re-queue (drop the pending member), preventing unbounded re-admission; add `retry_count` later if re-queue is desired. Teardown already removes the pool entry and xray config; this adds pending-member removal.
- **C5 (status counts):** `collect_pool_status` and MCP `pool_status` iterate `Protocol::all()` (include Socks4). Add `pool.selectable` = count via the same filter as `get_best`/`get_random` (`!is_circuit_open && score >= min_score && non-encrypted`); `pool.total` stays as `ZCARD`. Document total-vs-selectable in `quality-guidelines.md` and `docs/score-retention.md`.
- **C6 (registry rebuild):** preferred = `PoolTier::from_status` and `service_status.xray` derive the active count from Redis `proxies:socks5` `EncryptedProxyState::Active`, not the in-memory `XrayStatusRegistry`. The registry stays as a runtime lifecycle log. This avoids claiming "connectable" after restart. Fallback (a): rebuild the registry from `proxies:socks5` on `OutboundSync::run` start.
- **C7 (dead config):** three switches. `warp.optimizer` — annotate as unimplemented in the `config.rs` doc comment + comment out in example (keep the struct for forward-compat). `mcp.transport`/`mcp.http_port` — example reflects actual (standalone bin, `MCP_HTTP_PORT` env); fix `lib.rs:10` doc to "HTTP only". `capabilities.test_on_validate` — remove from config (already covered by `test_on_revalidate`). Drift guard asserts no `enabled: true` is unread.
- **C8 (dead code):** `ewma.rs` (delete file + `lib.rs` export); `Upstream::WarpChain` + `connect_via_warp_chain` + match arms + the `WarpChain` route-debug no-ops + tests (delete); `Proxy.warp_chain_*` fields + `carry_forward_history` lines (delete; serde backward-compat via default-on-missing); `StaticUrlDiscover` (delete file + `mod.rs` export + tests); `ParsedProxy`, `Proxy::is_alive` (if not wired by C1), `PendingStore::count_pending` (if not wired by C4) (delete).

## Cross-cutting risks

- **Score jitter from in-place reset (C1):** resetting `circuit_open` on `add` recomputes score; a half-open proxy suddenly re-enters selection. Mitigation: the score formula already rewards recent success; reset only flips availability, not score magnitude. Roll back to explicit `mark_success_with_circuit` calls if selection quality regresses.
- **C3 over-eager teardown:** must not teardown on the 1st failure — only `mark_failed_with_circuit`. D1's 2-consecutive gate stays.
- **C4 pending loss:** if a pending member is removed on activation but activation later fails, the node is lost. Mitigation: remove on *successful* activation only; pre-activation failures leave the pending member (current behavior), bounded by a retry cap if added.
- **C8 Redis compat:** removing `warp_chain_*` fields — old JSON members missing those fields must still deserialize (serde default). Verified by the existing `quality_history` backward-compat pattern.

## Compatibility / rollout

- No Redis schema migration (keys unchanged; only new `ZREM` calls and field deletions with serde defaults).
- No API contract break (`pool.selectable` is additive; `mcp.transport` removal is config-only).
- Rollback per child commit; the parent is not started as an implementation target — it owns the task map and integration review.
