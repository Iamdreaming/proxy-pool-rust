# Circuit reset wired and unified alive semantics

## Background

`circuit::reset` is never called at runtime — its only caller `mark_success_with_circuit` (`store.rs:687`) is dead code. The success write path uses `store.add`, whose `carry_forward_history` (`store.rs:150-151`) preserves `circuit_open=true`. So once a breaker trips, the stored `circuit_open` boolean never reverts. Worse, three selection consumers disagree on "alive":
- `store` internal (`get_random`/`get_best`/`get_top_candidates`) uses time-aware `is_circuit_open` — recovers after the window.
- gateway free-pool `try_pool_candidates` (`route_debug.rs:905`) uses the raw `proxy.circuit_open` — never recovers.
- `apply_filter` alive check (`store.rs:995`) uses the raw `p.circuit_open` — `get_best_proxy(alive=true)`/`get_proxy` never recover.

## Goal

Make the circuit breaker close: trip → window expires → reset → selectable, uniformly across all three selection paths.

## Requirements

### F1: Reset on success (in-place)
In `carry_forward_history` (or `add`), if the existing proxy has `circuit_open == true` but `circuit::is_circuit_open(existing)` returns `false` (window expired), set the merged proxy's `circuit_open = false` before re-scoring. This covers the scheduler revalidate-success path and the xray active-success path without changing call sites.

### F2: Unify selection consumers
- `route_debug.rs:905`: replace `!proxy.circuit_open` with `!circuit::is_circuit_open(proxy)`.
- `store.rs:995-996`: replace `p.circuit_open` with `circuit::is_circuit_open(p)` in the `alive == Some(true)` filter.

### F3: Disposition of `mark_success*`
`mark_success`/`mark_success_with_circuit` remain dead after F1. Either delete them (fold into C8) or leave as the explicit fallback if F1 regresses. Default: leave until F1 is verified, then delete in C8.

## Non-Goals

- Do not change the breaker trip threshold or `circuit_open_until` semantics.
- Do not make gateway tunnel results call `mark_success`/`mark_failed` (gateway uses cooldown, not score writes — separate concern).
- Do not touch `mark_failed_with_circuit` (used by scheduler revalidate; C3 adds an xray call site).

## Acceptance Criteria

- [ ] Unit test: trip a proxy → advance the clock past `circuit_open_until` → `get_random`, `get_best`, gateway `try_pool_candidates`, and `get_best_proxy(alive=true)` ALL return it.
- [ ] Unit test: trip → successful revalidate (`store.add`) → `circuit_open == false`.
- [ ] No selection path uses the raw `circuit_open` boolean for availability decisions.
- [ ] `cargo test -p proxy-core -p proxy-gateway -p proxy-api -p proxy-mcp` green; `cargo clippy -- -D warnings` clean.

## Validation

```
cargo test -p proxy-core -p proxy-gateway -p proxy-api -p proxy-mcp
cargo clippy -p proxy-core -p proxy-gateway -p proxy-api -p proxy-mcp -- -D warnings
```
