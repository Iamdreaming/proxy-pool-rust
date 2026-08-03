# Cleanup low score scan direction fix

## Background

`ProxyStore::cleanup_low_score` (`store.rs:762-770`) calls `self.all(protocol).into_iter().take(limit)`. `all()` is `ZREVRANGE` (score descending, `store.rs:717`), so `take(limit)` selects the **highest-scored** `limit` proxies — the ones least likely to be below `min_score`. When the pool size exceeds `limit` (default 100), the tool almost never finds cleanup candidates, making MCP `cleanup_low_score_proxies` and REST `POST /api/proxies/cleanup` effectively dead.

## Goal

Make `cleanup_low_score` scan the low-score end so it returns real below-`min_score` candidates.

## Requirements

### F1: Ascending scan
Iterate the ZSet ascending (lowest score first) before applying `take(limit)`. Keep `limit` as a scan cap (do not scan the whole ZSet when it is huge). Options:
- Add `ProxyStore::all_ascending(protocol)` using an ascending `ZRANGE`, or
- Reuse `all()` and `.rev()` before `take(limit)` (simple; reads the whole ZSet — acceptable for typical pool sizes; prefer the ascending-range read for large pools).

### F2: Preserve dry-run default
`apply` defaults to `false` (dry-run). No change to the apply/dry-run contract; only the candidate set changes.

## Non-Goals

- Do not change `min_score` semantics or the score formula.
- Do not change the `cleanup_low_score` response shape.
- Do not schedule cleanup automatically (operator-triggered only).

## Acceptance Criteria

- [ ] Unit test: insert 150 proxies with scores straddling `min_score`; `cleanup_low_score(limit=100, min_score)` returns the below-`min_score` proxies (not the top 100 by score).
- [ ] MCP `cleanup_low_score_proxies` and REST `POST /api/proxies/cleanup` return real low-score candidates when pool > limit.
- [ ] Dry-run default (`apply=false`) does not delete anything.

## Validation

```
cargo test -p proxy-core -p proxy-mcp
cargo clippy -p proxy-core -p proxy-mcp -- -D warnings
```
