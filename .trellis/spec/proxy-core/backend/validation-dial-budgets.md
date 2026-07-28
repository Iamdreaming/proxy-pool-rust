# Validation Dial Budgets (Home NAT Guard)

Outbound proxy validation must not exhaust residential modem/CGNAT conntrack.
Free-list targets are highly dispersed; each dead dial can occupy an independent
NAT entry for the connect timeout window.

## 1. Scope / Trigger

Applies when changing:

- `PoolSettings` validation defaults or dial-budget fields
- `Scheduler::revalidate_existing` / fetch admission validation selection
- Any loop that dials many free-proxy `host:port` pairs

Does **not** cover gateway tunnel limits or xray TCP precheck (separate tasks).

## 2. Signatures / Config

`PoolSettings` (serde defaults required on every field):

| Field | Default | Meaning |
|-------|---------|---------|
| `validate_interval_sec` | **120** | Revalidate loop sleep (was 60; slightly looser dirty window) |
| `validate_concurrency` | **10** | Max concurrent validations |
| `validate_timeout_sec` | **10** | Per-check timeout |
| `pace_rate_per_sec` | **2.0** | New dial rate; **0 = unlimited (dangerous on home NAT)** |
| `revalidate_max_dials_per_cycle` | **100** | Global cap across http/https/socks5; **0 = unlimited** |
| `admission_max_dials_per_cycle` | **200** | Cap per fetch admission batch; **0 = unlimited** |

Helpers (pure, unit-tested):

```rust
fn select_revalidate_batch(proxies: Vec<Proxy>, budget: usize) -> RevalidateSelection
fn cap_admission_batch(proxies: Vec<Proxy>, budget: usize) -> (Vec<Proxy>, usize)
```

## 3. Contracts

### Revalidate selection

1. Collect store entries for Http / Https / Socks5 into **one** candidate pool.
2. Skip when `circuit::is_circuit_open(&p)` (half-open is **included**).
3. Sort by `Proxy.last_check` ascending; `None` = oldest.
4. Apply **one global** `revalidate_max_dials_per_cycle` (not per-protocol ×3).
5. Dial only `to_dial`. Undialed / capped / open entries keep prior state.
6. `mark_failed_with_circuit` only for dialed failures.

### Alive / fail identity

- Prefer `Proxy::dedup_key()` (includes protocol) when matching outcomes across a
  multi-protocol batch.
- Do **not** use bare `Proxy::key()` (`host:port`) as the sole alive set key:
  http success must not suppress https/socks5 failure handling for the same host.

### Fetch admission

- Before `validate_many_*`, cap with `admission_max_dials_per_cycle`.
- Truncated candidates are dropped this cycle (may reappear on next fetch).

### Logging (info)

- Revalidate: `pooled`, `skipped_circuit_open`, `dialed`, `capped`, `alive`
- Fetch validate: `unique`, `dialed`, `capped`, `validated`

## 4. Validation & Error Matrix

| Condition | Behavior |
|-----------|----------|
| `budget == 0` | No truncation (escape hatch) |
| circuit-open | Skip dial; no mark_failed this cycle |
| half-open | Eligible for dial |
| store.all(protocol) fails | warn + continue other protocols (do not abort whole cycle solely for one protocol list error) |
| dialed and dead | `mark_failed_with_circuit` |
| not dialed (capped) | no mark_failed |

## 5. Good / Base / Bad Cases

- **Good**: 5k pool, budget 100 → ≤100 dials/cycle; open proxies skipped; oldest checked first.
- **Base**: empty store → dialed=0, no error.
- **Bad**: revalidate dials every `store.all()` entry every 60s with pace 10 — freezes home modem NAT.

## 6. Tests Required

- Default functions / serde missing fields → S3 numbers above
- `select_revalidate_batch`: open skip, half-open include, oldest-first, budget, budget=0
- Global budget across protocols (≤100 total, not 300)
- `cap_admission_batch` truncate / unlimited
- Regression: undialed proxies must not be mark_failed (logic review or integration)

## 7. Wrong vs Correct

#### Wrong

```rust
// Per-protocol full scan, mark everything not in alive_keys including undialed
for protocol in [Http, Https, Socks5] {
    let existing = store.all(protocol).await?;
    let outcomes = validator.validate_many_with_results(&existing, ...).await;
    for p in &existing {
        if !alive_keys.contains(&p.key()) { // host:port collides across protocols
            store.mark_failed_with_circuit(p, "...").await?;
        }
    }
}
```

#### Correct

```rust
let mut pooled = Vec::new();
for protocol in [Http, Https, Socks5] { /* append store.all; warn on err */ }
let selection = select_revalidate_batch(pooled, settings.revalidate_max_dials_per_cycle);
// validate only selection.to_dial
// mark_failed only for to_dial entries missing from alive_dedup (dedup_key)
```

## Design Decision: Budget + cooldown vs 600s interval

**Context**: dirty-window hardening aligned example interval to 60s. Full-pool
revalidate at that cadence exhausts home NAT.

**Decision**: keep coverage via multi-cycle rotation (oldest-first + budget 100)
and only loosen interval to **120s**, instead of reverting to 600s. NAT hard cap
comes from budgets + circuit-open skip + lower pace/concurrency.

**Related**: `circuit.rs` defaults (failure_threshold 5, recovery 600s);
`pacing.rs` ConnectionPacer; task `07-28-modem-nat-exhaustion-guard`.
