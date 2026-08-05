# Implementation Plan: cleanup low score scan direction fix

## Steps

- [ ] Add an ascending read in `crates/proxy-core/src/store.rs` (e.g. `all_ascending(protocol)` using ascending `ZRANGE`, or `ZRANGE ... BYSCORE -inf <min_score>` if the `redis` crate API used here supports generic sort).
- [ ] `cleanup_low_score` (`store.rs:762-770`): replace `self.all(protocol).into_iter().take(limit)` with the ascending variant + `take(limit)`, then apply the `min_score` filter.
- [ ] Unit test: 150 proxies straddling `min_score`, assert candidates are the lowest scores.
- [ ] Run tests + clippy.

## Entry points

- `crates/proxy-core/src/store.rs:714-734` (`all`/`count`), `762-770` (`cleanup_low_score`).

## Validation

```
cargo test -p proxy-core -p proxy-mcp
cargo clippy -p proxy-core -p proxy-mcp -- -D warnings
cargo fmt --all --check
```

## Rollback

Single-commit revert; no schema change.
