# Dead config cleanup

## Background

Three config switches are enabled/validated but never read at runtime:
- `warp.optimizer` (`config.rs:303-324, 339`): `settings.example.yaml:96-106` sets `enabled: true`, but `warp/` has no optimizer module; runtime never reads `.optimizer`.
- `mcp.transport`/`mcp.http_port` (`config.rs:131-138`): example sets `transport: "both"`, but `proxy-server` no longer starts an MCP server (`main.rs:357-358`); the standalone bin reads `MCP_HTTP_PORT` env, not `settings.mcp.http_port`. No stdio transport exists; `transport: "stdio"` is a silent no-op. `lib.rs:10` still claims "both stdio and HTTP".
- `capabilities.test_on_validate` (`config.rs:566`): scheduler only reads `test_on_revalidate` (`scheduler.rs:485`); `test_on_validate` has no effect.

## Goal

Make `settings.example.yaml` not advertise switches the runtime ignores; fix misleading docs.

## Requirements

### F1: warp.optimizer
Comment out the `optimizer:` block in `settings.example.yaml` (or remove it) and add a doc note in `config.rs` that the optimizer is unimplemented (see ROADMAP `warp-ops-enhancement`, frozen). Keep the struct for forward-compat with `#[serde(default)]`.

### F2: mcp.transport / mcp.http_port
Update `settings.example.yaml:19-21` to reflect actual deployment (standalone bin, `MCP_HTTP_PORT` env) — either remove the `mcp:` block or document it as unused-by-main-process. Fix `crates/proxy-mcp/src/lib.rs:10` doc to "HTTP only".

### F3: capabilities.test_on_validate
Remove `test_on_validate` from `CapabilityConfig` (already covered by `test_on_revalidate`), OR wire it in `run_selected` (fetch path). Default: remove.

### F4: Drift guard
Extend `tests/integration/test_l0_config_runbook_drift.py` to assert no `enabled: true` switch in `settings.example.yaml` is unread at runtime (grep the config field against `crates/` usage).

## Non-Goals

- Do not implement the WARP optimizer.
- Do not implement MCP stdio transport.
- Do not wire `test_on_validate` unless choosing the wire option (default remove).

## Acceptance Criteria

- [ ] No `enabled: true` in `settings.example.yaml` points at an unread config field.
- [ ] `crates/proxy-mcp/src/lib.rs:10` doc says "HTTP only".
- [ ] `grep -r ".optimizer" crates/` either hits an implementation or a documented "unimplemented" note.
- [ ] `test_l0_config_runbook_drift.py` passes and covers the new assertion.

## Validation

```
python -m pytest tests/integration/test_l0_config_runbook_drift.py -q
cargo test --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
```
