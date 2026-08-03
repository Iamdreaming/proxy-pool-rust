# Implementation Plan: dead config cleanup

## Steps

- [ ] `config/settings.example.yaml:96-106`: comment out `optimizer:` block + add `# unimplemented, see ROADMAP warp-ops-enhancement (frozen)`.
- [ ] `crates/proxy-core/src/config.rs:303-324`: add doc comment "Unimplemented; optimizer cycle not wired" on `WarpOptimizerConfig`.
- [ ] `config/settings.example.yaml:19-21`: replace `mcp:` block with a comment pointing at the standalone bin + `MCP_HTTP_PORT`.
- [ ] `crates/proxy-mcp/src/lib.rs:10`: "HTTP only".
- [ ] `crates/proxy-core/src/config.rs:566-582`: remove `test_on_validate` field (and its default), keep `test_on_revalidate`.
- [ ] `tests/integration/test_l0_config_runbook_drift.py`: add assertion that example `enabled: true` fields are read in `crates/`.
- [ ] Run drift guard + workspace tests + clippy.

## Entry points

- `config/settings.example.yaml:19-21, 96-106`
- `crates/proxy-core/src/config.rs:131-138, 303-324, 566-582`
- `crates/proxy-mcp/src/lib.rs:10`
- `tests/integration/test_l0_config_runbook_drift.py`

## Validation

```
python -m pytest tests/integration/test_l0_config_runbook_drift.py -q
cargo test --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

## Rollback

Per-switch revert; config-only changes.
