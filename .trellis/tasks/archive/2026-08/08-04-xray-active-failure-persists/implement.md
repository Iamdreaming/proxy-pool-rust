# Implementation Plan: xray active failure persists

## Steps

- [ ] `crates/proxy-xray/src/outbound_sync.rs:565-584`: on 1st consecutive active revalidation failure, call `proxy_store.mark_failed_with_circuit(...)` (match the scheduler revalidate call shape). Keep the in-memory streak for the D1 2-consecutive gate.
- [ ] Confirm `try_xray` (`route_debug.rs:965`) excludes the node via `is_circuit_open` after C1's F2 unifies it; if not, expose `validation_failed_until` via `XrayStatusRegistry` and have `try_xray` consult it.
- [ ] Unit tests: 1st-failure store write + gateway skip; 2nd-failure teardown still fires.
- [ ] Run tests + clippy.

## Entry points

- `crates/proxy-xray/src/outbound_sync.rs:565-584, 773`
- `crates/proxy-core/src/route_debug.rs:965-1025, 1440`
- `crates/proxy-core/src/xray_status.rs`

## Validation

```
cargo test -p proxy-xray -p proxy-core
cargo clippy -p proxy-xray -p proxy-core -- -D warnings
cargo fmt --all --check
```

## Rollback

If `mark_failed_with_circuit` on 1st failure trips the breaker too aggressively (over-suppression), downgrade to `mark_failed` (writes `fail_count`/`last_check` without tripping). D1 teardown unaffected.
