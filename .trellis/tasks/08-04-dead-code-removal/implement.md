# Implementation Plan: dead code removal

## Steps (run after C1/C3/C4 to know what they wired)

- [ ] Delete `crates/proxy-core/src/ewma.rs`; remove `mod ewma` + re-export in `lib.rs`.
- [ ] `crates/proxy-core/src/route_debug.rs:49`: remove `Upstream::WarpChain`; remove no-op match arms at `:514,519`.
- [ ] `crates/proxy-gateway/src/upstream.rs:201-217`: remove `connect_via_warp_chain`; `:251-255` remove the `WarpChain` arm; `:347-377` remove WarpChain tests.
- [ ] `crates/proxy-core/src/models.rs:149-151`: remove `warp_chain_*` fields; `store.rs:155-157` remove carry-forward lines.
- [ ] `crates/proxy-sub/src/discover/static_url.rs`: delete file; remove `mod.rs` export + tests.
- [ ] `crates/proxy-sub/src/models.rs:140`: remove `ParsedProxy`.
- [ ] `crates/proxy-core/src/models.rs:250-252`: remove `Proxy::is_alive()` if C1 did not wire it.
- [ ] `crates/proxy-sub/src/pending.rs:63`: remove `count_pending` if C4 did not wire it.
- [ ] Run workspace tests + clippy + fmt; grep residual references.

## Entry points

- `crates/proxy-core/src/ewma.rs`, `lib.rs`
- `crates/proxy-core/src/route_debug.rs:49,514,519`
- `crates/proxy-gateway/src/upstream.rs:201-217,251-255,347-377`
- `crates/proxy-core/src/models.rs:149-151,250-252`
- `crates/proxy-core/src/store.rs:155-157`
- `crates/proxy-sub/src/discover/static_url.rs`, `discover/mod.rs`
- `crates/proxy-sub/src/models.rs:140`
- `crates/proxy-sub/src/pending.rs:63`

## Validation

```
cargo test --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

## Rollback

Per-symbol revert; deletions are independent.
