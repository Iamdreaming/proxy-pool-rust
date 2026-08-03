# Implementation Plan: circuit reset wired

## Steps

- [ ] `crates/proxy-core/src/store.rs` `carry_forward_history` (~:150-151): after building the merged proxy, if `existing.circuit_open && !is_circuit_open(existing)` set `merged.circuit_open = false` (clear `circuit_open_until` if appropriate). Ensure re-score uses the reset flag.
- [ ] `crates/proxy-core/src/route_debug.rs:905`: `!proxy.circuit_open` → `!circuit::is_circuit_open(proxy)`.
- [ ] `crates/proxy-core/src/store.rs:995-996`: `p.circuit_open` → `circuit::is_circuit_open(p)`.
- [ ] Add unit tests in `store.rs` tests + `route_debug.rs` tests for both acceptance scenarios.
- [ ] Run backend tests + clippy.

## Entry points

- `crates/proxy-core/src/store.rs:150-151, 639, 687, 995-996`
- `crates/proxy-core/src/route_debug.rs:905`
- `crates/proxy-core/src/circuit.rs:27-46`

## Validation

```
cargo test -p proxy-core -p proxy-gateway -p proxy-api -p proxy-mcp
cargo clippy -p proxy-core -p proxy-gateway -p proxy-api -p proxy-mcp -- -D warnings
cargo fmt --all --check
```

## Rollback

If in-place reset in `add` causes selection regressions, revert F1 and instead call `mark_success_with_circuit` at `scheduler.rs:432` (revalidate success) and `outbound_sync.rs:555` (xray active success). F2 (consumer unification) stays regardless.
