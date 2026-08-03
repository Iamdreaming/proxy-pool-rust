# Dead code removal

## Background

Closed-loop review found high-confidence dead code (verified by >=2 Explore agents or zero grep hits):
- `crates/proxy-core/src/ewma.rs` — `update_ewma`/`DEFAULT_ALPHA` have no callers; latency uses raw ms + piecewise curve.
- `Upstream::WarpChain` + `connect_via_warp_chain` — fully implemented but no route exit constructs it (`RouteExit` has no `WarpChain` variant; `resolve_exit` emits `Warp` directly).
- `Proxy.warp_chain_ok`/`warp_chain_latency_ms`/`warp_chain_last_test` (`models.rs:149-151`) — written, never read.
- `StaticUrlDiscover` (`discover/static_url.rs`) — struct only used in its own tests; static URLs use `SubscriptionSourceTarget::StaticUrl` directly.
- `ParsedProxy` (`sub/models.rs:140`), `Proxy::is_alive()` (`models.rs:250`), `PendingStore::count_pending` (`pending.rs:63`) — no production callers (C1 may wire `is_alive`; C4 may wire `count_pending`).

## Goal

Delete dead code so the surface matches what actually runs.

## Requirements

### F1: ewma
Delete `crates/proxy-core/src/ewma.rs` and its `mod ewma` / `pub use` in `lib.rs`. Confirm no callers.

### F2: WarpChain
Delete `Upstream::WarpChain` variant, `connect_via_warp_chain`, the `WarpChain` match arms in `route_debug.rs:514,519`, and the `upstream.rs:347-377` tests that construct it.

### F3: warp_chain_* fields
Delete `Proxy.warp_chain_ok/latency_ms/last_test` and the `carry_forward_history` lines (`store.rs:155-157`). Ensure old Redis JSON without these fields still deserializes (serde default).

### F4: StaticUrlDiscover / ParsedProxy / is_alive / count_pending
Delete `StaticUrlDiscover` + `mod.rs` export + tests. Delete `ParsedProxy`. Delete `Proxy::is_alive()` UNLESS C1 wired it; delete `PendingStore::count_pending` UNLESS C4 wired it.

## Non-Goals

- Do not delete code that C1/C3/C4 wired during their implementation — coordinate with those children.
- Do not refactor live code; pure deletion.
- Do not remove the `Upstream::Warp` variant (live) — only `WarpChain`.

## Acceptance Criteria

- [ ] `grep -rn "update_ewma\|WarpChain\|warp_chain_ok\|StaticUrlDiscover\|ParsedProxy" crates/` returns no hits (or only doc mentions).
- [ ] `cargo test --workspace --all-targets` green; `cargo clippy --workspace --all-targets -- -D warnings` clean.
- [ ] Old Redis `Proxy` JSON without `warp_chain_*` still deserializes.

## Validation

```
cargo test --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```
