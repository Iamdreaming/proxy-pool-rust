# Status counts consistency

## Background

- `collect_pool_status` (`status.rs:314-325`) counts only Http/Https/Socks5, omitting Socks4; `proxy_stats` (`routes.rs:946`) counts all four → `pool.total != sum proxy_stats.protocol_distribution`. MCP `pool_status` (`lib.rs:660-686`) has the same Socks4 omission; MCP `proxy_stats` (`lib.rs:824`) includes it.
- `store.count` (ZCARD) includes circuit-open, below-`min_score`, and xray `127.0.0.1` loopback nodes — not equal to what `get_best_proxy` can actually return.

## Goal

Make observation counts consistent and distinguish raw pool size from selectable size.

## Requirements

### F1: Unify protocol enumeration
`collect_pool_status` and MCP `pool_status` iterate `Protocol::all()` (include Socks4), matching `proxy_stats`.

### F2: selectable vs total
Add `pool.selectable` computed with the same filter as `get_best`/`get_random` (`!is_circuit_open && score >= min_score && non-encrypted` — confirm the exact "selectable" definition with the gateway path). Keep `pool.total` as ZCARD. Expose both in `/api/status` and MCP `service_status`/`pool_status`.

### F3: Spec + docs
Document total-vs-selectable in `.trellis/spec/proxy-core/backend/quality-guidelines.md` and `docs/score-retention.md`.

## Non-Goals

- Do not change `get_best_proxy`/`get_random` filtering.
- Do not add new status endpoints; extend existing ones additively.
- Do not backfill historical metrics.

## Acceptance Criteria

- [ ] `pool.total == sum proxy_stats.protocol_distribution` across all four protocols, in both REST and MCP.
- [ ] `pool.selectable <= pool.total` and matches the count `get_best_proxy` can return (within the same filter).
- [ ] Integration smoke (`test_l2_api.py`, `test_l4_mcp.py`) updated and green.

## Validation

```
cargo test -p proxy-core -p proxy-api -p proxy-mcp
python -m pytest tests/integration/test_l2_api.py tests/integration/test_l4_mcp.py -q
```
