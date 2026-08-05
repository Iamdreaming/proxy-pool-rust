# Feedback loop closure fixes

## Background

A closed-loop review (2026-08-04) confirmed the main data plane is complete and self-driving: `main.rs` unconditionally spawns the scheduler fetch loop (300s, runs immediately on start), the revalidate loop (120s), and the subscription ops loop (3600s); every fetcher's output reaches the store; every subscription source's parsed nodes reach either the pool (Basic after validation) or the pending store (encrypted, drained by xray `OutboundSync`); all 30 REST routes and MCP tools resolve to real `proxy-core` methods; gateway relay uses `copy_bidirectional` correctly.

The breakage is concentrated in the **feedback → state → selection** sub-loop:

- `circuit::reset` is never called — once a breaker trips, `circuit_open` stays `true` forever; the success write path (`store.add`) preserves the flag via `carry_forward_history`.
- Three selection paths disagree on "alive": `store` internal (`get_random`/`get_best`) uses time-aware `is_circuit_open`; gateway free-pool (`route_debug.rs:905`) and `apply_filter` alive check (`store.rs:995`) use the raw `circuit_open` boolean — a half-open proxy recovers in REST `get_random` but is permanently excluded at the gateway.
- `cleanup_low_score` scans the **high-score** end of the ZSet (`ZREVRANGE` + `take(limit)`), so it almost never finds low-score candidates when the pool exceeds `limit`.
- Xray active nodes' first revalidation failure only updates an in-memory streak — no `mark_failed`, no `last_check`, no cooldown readable by the gateway; the 600s validation cooldown is in-memory and only consulted by pending admission, not by `try_xray`. Dead nodes stay selectable until a 2nd consecutive failure or the 15-min evidence window ages out.
- `pending:encrypted:*` ZSets are written but never `ZREM`'d — failed/stale nodes are re-admitted forever and `count_pending` grows monotonically.

Adjacent issues: observation counters diverge from the selectable pool (`pool.total` omits Socks4; `store.count` includes circuit-open/below-`min_score`/xray-loopback nodes); the xray status registry is in-memory, so after restart `service_status.xray` reports 0 active while `try_xray` still returns those nodes; several config switches (`warp.optimizer`, `mcp.transport`/`mcp.http_port`, `capabilities.test_on_validate`) are enabled in `settings.example.yaml` but never read at runtime; dead code (`ewma`, `Upstream::WarpChain`, `warp_chain_*` fields, `StaticUrlDiscover`, `ParsedProxy`, `Proxy::is_alive`, `PendingStore::count_pending`) inflates the surface.

## Goal

Converge the feedback → state → selection loop so that:

1. A tripped proxy recovers after the circuit window expires (and after a successful revalidation) across **all** selection paths.
2. `cleanup_low_score_proxies` actually returns low-score candidates.
3. An xray active node's first revalidation failure is visible in the store and the gateway respects the failure cooldown.
4. `pending:encrypted:*` ZSets are reclaimed on teardown/activation, stopping unbounded growth.
5. `/api/status`, `pool_status`, and `proxy_stats` counts are consistent and distinguish raw pool size from selectable size.
6. Config examples no longer advertise switches the runtime ignores; dead code is removed.

## Non-Goals

- Do not implement the WARP optimizer port-scan/assign cycle (frozen P3 `warp-ops-enhancement`); only fix the misleading example.
- Do not add parsers for `hysteria2`/`tuic`/`snell`/`ssr` (frozen); only fix the silent-drop reporting (deferred to evaluation item C10).
- Do not rewrite cross-subsystem `dedup_key` formats (recorded as C11).
- Do not implement airport subscription renewal (C9, needs product confirmation).
- Do not atomize `store.add` (C12, needs Redis Lua evaluation).
- Do not touch frozen items: Dashboard polish, subscription auto-discovery expansion, `mcp-api-contract-smoke-v2`, multi-tenant/auth.
- Do not use direct SSH for dev validation.

## Task Map (children)

| Child | P | Package | One-line | Phase |
|---|---|---|---|---|
| C1 circuit-reset-wired | P0 | proxy-core | Wire `circuit::reset` via in-place reset on success; flip gateway + `apply_filter` to `is_circuit_open` | A |
| C2 cleanup-low-score-direction | P0 | proxy-core | Scan ascending so low-score proxies are the candidates | A |
| C3 xray-active-failure-persists | P0 | proxy-xray | First active revalidation failure writes store failure state; gateway reads the 600s cooldown | A |
| C4 pending-encrypted-reclaim | P0 | proxy-xray | `ZREM` pending members on activation/teardown; bounded retries | A |
| C5 status-counts-consistency | P1 | proxy-core | Unify Socks4 counting; add `selectable` vs `total` | B |
| C6 xray-registry-rebuild-on-restart | P1 | proxy-xray | Status/tier from Redis `proxies:socks5`, not in-memory registry | B |
| C7 dead-config-cleanup | P1 | proxy-core | Remove or annotate unread config switches in example | B |
| C8 dead-code-removal | P2 | proxy-core | Delete ewma/WarpChain/warp_chain_*/StaticUrlDiscover/ParsedProxy etc. | C |

Cross-child coupling: **C1 and C3 share one design decision** — use the existing circuit breaker as the unified feedback entry. C3's "first failure writes store" = `mark_failed_with_circuit`; C1's "success resets" = in-place reset on `add`. Implementing them together avoids two passes over the same call sites. Recommended execution order: C2 → C4 → C1+C3 → C5 → C6 → C7 → C8 (small/independent first; 1-WIP respected — start one child at a time, commit per child).

## Acceptance Criteria (cross-child integration)

- [ ] A proxy tripped by `mark_failed_with_circuit` becomes selectable again at **all three** paths (`store.get_random`, gateway `try_pool_candidates`, `get_best_proxy(alive=true)`) once `circuit_open_until` passes, and `circuit_open` reverts to `false` after a successful revalidation.
- [ ] `cleanup_low_score_proxies` (MCP) and `POST /api/proxies/cleanup` (REST) return below-`min_score` candidates when the pool size exceeds `limit` (default 100); dry-run default preserves data.
- [ ] An xray active node's first revalidation failure increments `store.fail_count`, updates `last_check`, and the gateway skips it for the cooldown window; 2-consecutive-failure D1 demotion is unchanged.
- [ ] `pending:encrypted:*` no longer grows unbounded; a node promoted to Active is removed from the pending ZSet.
- [ ] `pool.total == Σ proxy_stats.protocol_distribution` (all four protocols), and `pool.selectable ≤ pool.total` matches what `get_best_proxy` can actually return.
- [ ] After restart, `service_status.xray.active` matches the count of `EncryptedProxyState::Active` in `proxies:socks5`.
- [ ] No `enabled: true` switch in `settings.example.yaml` is unread at runtime; drift guard covers it.
- [ ] `cargo test --workspace --all-targets`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all --check` pass; deleted symbols have no residual references.

## Validation

- Backend: `cargo test --workspace --all-targets` / `cargo clippy --workspace --all-targets -- -D warnings` / `cargo fmt --all --check`.
- Integration: `python -m pytest tests/integration/test_l0_readonly_dev_smoke.py tests/integration/test_l2_api.py tests/integration/test_l4_mcp.py tests/integration/test_l0_config_runbook_drift.py -q`.
- Dev (no-SSH): push → watch `docker-build.yml` → `/api/status` + `service_status` confirm git_hash → `pool_status`/`get_best_proxy` sample. Follow `docs/dev-validation.md`.
