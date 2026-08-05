# Implementation Plan: Feedback loop closure

## Ordered execution (1-WIP; start the child, not the parent)

1. **C2** cleanup-low-score-direction — smallest, independent, validates the fix-test-ship flow.
2. **C4** pending-encrypted-reclaim — small, independent (proxy-xray/proxy-sub).
3. **C1 + C3** together — circuit-reset-wired + xray-active-failure-persists share the "circuit as unified feedback entry" decision; one WIP cycle, two commits.
4. **C5** status-counts-consistency — needs C1's unified alive semantics for the `selectable` definition.
5. **C6** xray-registry-rebuild-on-restart — storage read path; do after C3/C4 settled xray state.
6. **C7** dead-config-cleanup.
7. **C8** dead-code-removal — last; benefits from prior removals and final green tests.

## Per-child entry points (exact locations)

- C1: `crates/proxy-core/src/store.rs:150-151` (`carry_forward_history`), `store.rs:639/687` (`mark_success*`), `route_debug.rs:905`, `store.rs:995-996`, `circuit.rs:38-46`.
- C2: `crates/proxy-core/src/store.rs:762-770` (`cleanup_low_score`).
- C3: `crates/proxy-xray/src/outbound_sync.rs:565-584` (active fail streak), `outbound_sync.rs:773` (`mark_validation_failed`), `route_debug.rs:965` (`try_xray`), `xray_status.rs` (shared cooldown state).
- C4: `crates/proxy-sub/src/pending.rs` (add `remove`), `crates/proxy-xray/src/outbound_sync.rs:348-370` (activation), `outbound_sync.rs:593-645` (teardown).
- C5: `crates/proxy-core/src/status.rs:314-345` (`collect_pool_status`), `crates/proxy-mcp/src/lib.rs:660-686` (`pool_status`), `routes.rs:946`, `store.rs` (`selectable` count).
- C6: `crates/proxy-core/src/status.rs:121-133,246-257` (`PoolTier`/`service_status.xray`), `xray_status.rs:226-231`.
- C7: `config/settings.example.yaml:19-21,96-106`, `crates/proxy-core/src/config.rs:131-138,303-324,566`, `crates/proxy-mcp/src/lib.rs:10`, `tests/integration/test_l0_config_runbook_drift.py`.
- C8: `crates/proxy-core/src/ewma.rs`, `route_debug.rs:49,514,519`, `crates/proxy-gateway/src/upstream.rs:201-217,251-255,347-377`, `crates/proxy-core/src/models.rs:149-151,250-252`, `crates/proxy-core/src/store.rs:155-157`, `crates/proxy-sub/src/discover/static_url.rs`, `crates/proxy-sub/src/models.rs:140`, `crates/proxy-sub/src/pending.rs:63`.

## Integration checks (run after each child; full set before parent close)

```powershell
cargo fmt --all --check
cargo test --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
python -m pytest tests/integration/test_l0_config_runbook_drift.py tests/integration/test_l0_readonly_dev_smoke.py tests/integration/test_l2_api.py tests/integration/test_l4_mcp.py -q
```

## Semantic regression checks (minimum)

- Circuit: "trip → advance clock past window → all 3 paths selectable" and "trip → success revalidate → `circuit_open=false`".
- Cleanup: 150-proxy pool straddling `min_score`; candidates are the lowest scores.
- Xray: active node 1st failure → `fail_count`↑, `last_check` updated, gateway skips for cooldown; 2nd failure → teardown.
- Pending: activation removes the pending member; `count_pending` bounded.
- Counts: `pool.total == Σ distribution`; `selectable ≤ total`.
- Restart: `service_status.xray.active` == Active count in `proxies:socks5`.

## Rollback points

- C1 in-place reset causes score jitter → revert to explicit `mark_success_with_circuit` at the two success sites; `carry_forward_history` unchanged.
- C6 option (b) (Redis-derived status) wrong → fall back to option (a) (rebuild registry from `proxies:socks5` on `OutboundSync::run` start).
- Any child regresses → revert that child's commit; siblings are independent.

## Spec updates (after implementation, step 3.3)

- `.trellis/spec/proxy-core/backend/quality-guidelines.md` — total vs selectable; circuit reset contract.
- `.trellis/spec/proxy-core/backend/xray-route-eligibility.md` — first-failure persists; gateway respects validation cooldown.
- `.trellis/spec/proxy-core/backend/config-edit-api.md` — removed config switches.
- `docs/score-retention.md` — selectable definition; cleanup scan direction.
- `docs/ROADMAP.md` — move children Done as each ships; Keep-Later unaffected.

## Evaluation items (recorded, NOT in scope)

- **C9** airport-renewal-chain (`ops.rs:181` `SubscriptionMeta::parse` zero call → `renew_if_needed` always None → `order_free_plan` unreachable). Needs product confirmation.
- **C10** hysteria-silent-drop-reporting (`ops.rs:602-603`): unsupported direct links dropped silently, not counted. Report fix is cheap; new parsers are frozen.
- **C11** dedup-key-cross-subsystem (`sub/models.rs:128` vs `core/models.rs:239`): same name, different field order. Record-only.
- **C12** store-add-atomicity (`store.rs:478-493` `take_existing`+`zadd` non-atomic): needs Redis Lua evaluation.
