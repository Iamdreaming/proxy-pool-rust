# Sticky Session Contracts

Experimental client-stickiness for the gateway: pin each client source IP to one
free-pool node via a Redis lease with a TTL. MVP scope only — no multi-tenant
model, no egress-IP probing, no auth layer. See
`.trellis/tasks/08-02-sticky-session-platform/{prd,design}.md` for decisions.

## Scenario: Source-IP → FreePool Node Binding

### 1. Scope / Trigger

- Trigger: HTTP CONNECT / SOCKS5 gateway handlers pass a client context to the
  selector; the selector binds the client source IP to a free-pool node.
- Contract owner: `proxy-core::route_debug` (selection) and `proxy-core::store`
  (lease storage). Gateway handlers only provide `ctx` — they never decide
  whether sticky is enabled.

### 2. Signatures

- Config: `GatewaySettings.sticky_session: StickySessionSettings`
  (`enabled: bool` default `false`, `ttl_secs: u64` default `300` via
  `default_sticky_ttl`). Old YAML without `sticky_session:` loads with defaults.
- Client context:

```rust
pub struct StickyContext<'a> { pub client_ip: &'a str }
```

- Lease storage trait (production impl: `ProxyStore`; tests inject an in-memory
  stub):

```rust
#[async_trait]
pub trait StickyLeaseStore: Send + Sync {
    async fn get_sticky_lease(&self, client_ip: &str) -> anyhow::Result<Option<String>>; // fail-open
    async fn set_sticky_lease(&self, client_ip: &str, dedup_key: &str, ttl_secs: u64) -> anyhow::Result<()>;
    async fn del_sticky_lease(&self, client_ip: &str) -> anyhow::Result<()>;
}
```

- Key helper: `ProxyStore::sticky_lease_key(client_ip) -> String` →
  `format!("sticky:lease:{client_ip}")`.
- Selection entry points (all delegate to private `select_inner(host, protocol, sticky)`):

```rust
pub async fn select_sticky(&self, host: &str, protocol: &str, ctx: Option<StickyContext<'_>>) -> RouteSelection;
// ctx=None or sticky disabled → exactly select_with_trace.
```

- Failure feedback:

```rust
pub async fn record_upstream_attempt_sticky(&self, upstream: &Upstream, status: GatewayAttemptStatus, ctx: Option<&StickyContext<'_>>);
// Existing record_upstream_attempt logic, plus: Failure && Proxy && ctx → del_sticky_lease (fail-open).
```

- Pure helpers (unit-testable, no store):

```rust
fn sticky_reorder(candidates: Vec<Proxy>, bound: Option<&str>) -> (Vec<Proxy>, bool);
async fn apply_sticky_free_pool(lease_store: &dyn StickyLeaseStore, client_ip: &str, candidates: Vec<Proxy>, ttl_secs: u64) -> (Vec<Proxy>, StickyPlan);
pub enum StickyReason { Refresh, New, Released, Noop }
pub struct StickyPlan { pub reason: StickyReason, pub bound: Option<String> }
```

### 3. Contracts

- Redis key: `sticky:lease:{client_ip}` → value is the proxy `dedup_key`
  (`protocol:host:port`). TTL default 300s, matching
  `GATEWAY_FAILURE_COOLDOWN_SECS`.
- Sliding renewal: every sticky hit re-issues `SET ... EX ttl` (unconditional
  refresh). Idle clients release automatically when the TTL expires.
- FreePool resolution (only exit affected; Direct/WARP/Xray/NoProxy unchanged):
  1. Read lease; Redis error → `Ok(None)` (no lease path).
  2. Bound node still in candidates → reorder to front + refresh TTL
     (`reason=Refresh`).
  3. Bound node absent/stale → release old lease, pin to current first
     candidate (`reason=Released`).
  4. No lease → pin to first candidate (`reason=New`).
  5. No candidates → no-op (`reason=Noop`).
- The enable switch lives **only** in the selector
  (`UpstreamSelector.sticky_settings` + `sticky_lease_store`). Handlers pass
  `ctx` unconditionally and never branch on `enabled`.
- Tracing on sticky application: `client_ip`, `reason` (`?StickyReason`),
  `bound` (`?dedup_key`). Failure-path release and per-op Redis errors are
  `tracing::debug!`. No Prometheus counters were added in the MVP (design §4
  permits tracing-only).

### 4. Validation & Error Matrix

| Condition | Contract |
|-----------|----------|
| Redis GET fails | fail-open → `Ok(None)`, selection proceeds unbounded |
| Redis SET/DEL fails | log at `debug`, current selection result unchanged |
| `sticky.enabled=false` | no sticky branch; identical to `select_with_trace` |
| `ctx=None` (peer_addr error) | no sticky; identical to `select_with_trace` |
| Bound node in candidates | moved to front, TTL refreshed (`Refresh`) |
| Bound node not in candidates | old lease released, re-pin to first (`Released`) |
| No lease | bind to first candidate (`New`) |
| FreePool has no candidates | `Noop`, lease untouched |
| Proxy connection failure with sticky ctx | `record_upstream_attempt_sticky` deletes the lease so next request rebinds |
| Same source IP behind NAT, multiple clients | leases collide (known MVP limitation, accepted) |

### 5. Good/Base/Bad Cases

- Good: two `select_sticky` calls from one client IP return the same free-pool
  dedup key while the lease is alive.
- Base: sticky disabled or no ctx → candidate order identical to
  `select_with_trace`.
- Bad: handler or API reimplements lease lookup/reordering locally instead of
  calling `select_sticky` — duplicates selector state and will drift.

### 6. Tests Required

- `store.rs`: key namespacing, `set/get` roundtrip with positive TTL,
  `del` → `get` returns `None`.
- `route_debug.rs` pure: `sticky_reorder` hit/miss/absent; `apply_sticky_free_pool`
  new/refresh/released/noop.
- `route_debug.rs` selector: pinned-client re-selection, disabled no-op, Direct
  exit untouched under sticky.
- `route_debug.rs` Redis-gated: same client twice → same dedup key; disabled →
  no lease written; Direct exit → no lease written; proxy failure → lease
  released.
- Regression: existing `select_with_trace` / `record_upstream_attempt` behavior
  unchanged (enabled defaults to false).

### 7. Wrong vs Correct

#### Wrong

```rust
// Handler decides whether sticky applies and reads Redis itself.
if config.sticky_session.enabled {
    let lease = store.get_sticky_lease(&ip).await?;
    // reorder candidates here...
}
```

The switch now lives in two places and the handler reimplements selection state.

#### Correct

```rust
let ctx = stream.peer_addr().ok().map(|a| StickyContext { client_ip: a.ip().to_string() });
let selection = selector.select_sticky(host, protocol, ctx).await;
// failure callback:
selector.record_upstream_attempt_sticky(&upstream, status, ctx.as_ref()).await;
```

The selector owns the enable switch, lease I/O, and reordering; handlers only
carry the client identity.

## Design Decisions

**Switch converged on the selector.** Options were (a) handler checks `enabled`,
(b) selector checks it. Chosen (b): a single decision point, and `ctx=None`
already encodes "no sticky" so handlers stay dumb.

**`dyn StickyLeaseStore` instead of concrete `ProxyStore`.** Lets unit tests
inject an in-memory stub and assert lease writes without Redis, while keeping
the Redis implementation injectable. `ProxyStore` implements the trait by
delegating to its inherent methods.

**Stale lease → `Released` + re-pin, not fallback to random.** The old binding
is deleted and the client is immediately re-bound to the current first
candidate, so the client stays on one node rather than flapping.
