# Implementation Plan: status counts consistency

## Steps

- [ ] `crates/proxy-core/src/status.rs:314-345`: iterate `Protocol::all()`; add a `selectable` count using the `get_best`/`get_random` filter (reuse `apply_filter` with an alive+min_score filter, or a dedicated count query).
- [ ] `crates/proxy-mcp/src/lib.rs:660-686` (`pool_status`): same Socks4 fix; surface `selectable` if `pool_status` carries totals.
- [ ] Update `test_l2_api.py` / `test_l4_mcp.py` shape assertions for `selectable` and Socks4 inclusion.
- [ ] Update `quality-guidelines.md` + `docs/score-retention.md`.
- [ ] Run tests + integration.

## Entry points

- `crates/proxy-core/src/status.rs:121-133, 246-257, 314-345`
- `crates/proxy-mcp/src/lib.rs:660-686, 824-833`
- `crates/proxy-api/src/routes.rs:944-951`

## Validation

```
cargo test -p proxy-core -p proxy-api -p proxy-mcp
cargo clippy -p proxy-core -p proxy-api -p proxy-mcp -- -D warnings
python -m pytest tests/integration/test_l2_api.py tests/integration/test_l4_mcp.py -q
cargo fmt --all --check
```

## Rollback

`selectable` is additive; revert removes the field. Socks4 inclusion is a one-line revert.
