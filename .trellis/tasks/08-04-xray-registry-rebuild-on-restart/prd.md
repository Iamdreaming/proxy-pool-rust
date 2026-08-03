# Xray registry rebuild on restart

## Background

`XrayStatusSnapshot.active_nodes` is computed from the in-memory `XrayStatusRegistry` (`xray_status.rs:226-231`), which resets to empty on process start. Xray nodes persist in Redis `proxies:socks5` (`outbound_sync.rs:311-361`). After restart, `service_status.xray` reports 0 active and `PoolTier::from_status` (`status.rs:121-133`) is inconsistent with the actual pool, while `try_xray` still returns those nodes.

## Goal

Make post-restart xray status/tier consistent with the persistent pool.

## Requirements

### F1: Status from Redis (preferred)
`service_status.xray` and `PoolTier::from_status` (`status.rs:246-257, 121-133`) derive the active count from Redis `proxies:socks5` `EncryptedProxyState::Active` nodes, not the in-memory registry. The registry stays as a runtime lifecycle log.

### F2: Fallback (a) if (b) is wrong
If deriving from Redis in the status path is too costly/coupled, rebuild the registry from `proxies:socks5` at `OutboundSync::run` start (mark nodes as "known active, not yet verified connectable") so the count is non-zero while xray reconnects.

## Non-Goals

- Do not change xray node lifecycle states (`pending/activating/active/failed/removed`).
- Do not auto-reactivate nodes after restart (xray supervisor reconnects and `OutboundSync` re-validates).
- Do not change `try_xray` selection (it already reads Redis).

## Acceptance Criteria

- [ ] After a simulated restart (empty registry, Redis populated), `service_status.xray.active` equals the Active count in `proxies:socks5`.
- [ ] `PoolTier::from_status` is consistent with the Redis-derived count.
- [ ] `cargo test -p proxy-core -p proxy-xray` green; clippy clean.

## Validation

```
cargo test -p proxy-core -p proxy-xray
cargo clippy -p proxy-core -p proxy-xray -- -D warnings
```
