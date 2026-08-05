# Xray active failure persists to store

## Background

`OutboundSync::revalidate_active_nodes` (`outbound_sync.rs:565-584`) handles active-node revalidation failures by only bumping an in-memory `active_health_fail_streak` map — no `mark_failed`, no `fail_count`, no `last_check`, no cooldown. Separately, the 600s `validation_failure_cooldown` (`mark_validation_failed`, `outbound_sync.rs:773`) is stored in an in-memory `validation_failed_until` map read only by pending admission (`outbound_sync.rs:181/767`); the gateway `try_xray` (`route_debug.rs:965`) never consults it. Because xray route eligibility requires a success within 15 minutes (`route_debug.rs:1440`), a dead active node stays selectable until the 2nd consecutive failure or the 15-min evidence window ages out.

## Goal

Make an xray active node's first revalidation failure durable and gateway-visible, without dropping the 2-consecutive-failure D1 teardown gate.

## Requirements

### F1: First failure writes store state
On the 1st consecutive active revalidation failure (`outbound_sync.rs:565-584`), call `proxy_store.mark_failed_with_circuit(...)` (symmetry with the scheduler revalidate path and C1). This writes `fail_count += 1`, `last_check = now`, a failure sample, and possibly trips the breaker. Do NOT teardown on the 1st failure.

### F2: Gateway respects the cooldown
Move `validation_failed_until` (or expose it via `XrayStatusRegistry`, already a shared `Arc<RwLock>`) so `try_xray` (`route_debug.rs:965-995`) can skip a node whose cooldown is active. Alternatively, since F1 writes circuit state, rely on `is_circuit_open` + the existing xray cooldown maps in `try_xray`. Preferred: F1 + circuit, so `try_xray`'s existing `is_circuit_open` check (after C1 unifies it) naturally excludes the node, avoiding a second parallel cooldown system.

### F3: Preserve D1
The 2-consecutive-failure teardown (`teardown_active_node(HealthFailed)`) stays. F1/F2 only add earlier visibility, not earlier teardown.

## Non-Goals

- Do not teardown on the 1st failure.
- Do not change the 600s cooldown duration.
- Do not change the 15-min evidence window for route eligibility (it becomes redundant once F1+F2 make failures visible sooner, but leave it as a backstop).
- Do not make gateway tunnel results write score (separate concern).

## Acceptance Criteria

- [ ] Unit test: active node 1st revalidation failure → `store.fail_count` increases, `last_check` updated.
- [ ] Unit test: gateway `try_xray` skips the node for the cooldown window after the 1st failure.
- [ ] 2-consecutive-failure D1 teardown still fires; `teardown_active_node(HealthFailed)` unchanged.
- [ ] `cargo test -p proxy-xray -p proxy-core` green; clippy clean.

## Validation

```
cargo test -p proxy-xray -p proxy-core
cargo clippy -p proxy-xray -p proxy-core -- -D warnings
```
