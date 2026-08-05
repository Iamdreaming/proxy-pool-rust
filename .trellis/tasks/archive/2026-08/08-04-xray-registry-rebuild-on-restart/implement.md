# Implementation Plan: xray registry rebuild on restart

## Steps

- [ ] `crates/proxy-core/src/status.rs:246-257`: compute `xray.active` from `ProxyStore::all(Socks5)` filtered to `EncryptedProxyState::Active`, instead of `XrayStatusRegistry::snapshot`.
- [ ] `crates/proxy-core/src/status.rs:121-133` (`PoolTier::from_status`): use the Redis-derived active count.
- [ ] Keep `XrayStatusRegistry` for the per-node lifecycle detail in `/api/xray/status`; only the aggregate count switches to Redis.
- [ ] Unit test: empty registry + Redis with N Active nodes -> status reports N.
- [ ] Run tests + clippy.

## Entry points

- `crates/proxy-core/src/status.rs:121-133, 246-257`
- `crates/proxy-core/src/xray_status.rs:226-231`
- `crates/proxy-xray/src/outbound_sync.rs:311-361`

## Validation

```
cargo test -p proxy-core -p proxy-xray
cargo clippy -p proxy-core -p proxy-xray -- -D warnings
cargo fmt --all --check
```

## Rollback

Fall back to option (a): rebuild registry from `proxies:socks5` on `OutboundSync::run` start.
