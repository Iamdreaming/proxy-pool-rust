# Implementation Plan: pending encrypted ZSet reclaim

## Steps

- [ ] `crates/proxy-sub/src/pending.rs`: add `remove(label, member)` and/or `remove_batch(label, members)` using `ZREM`; add a unit test.
- [ ] `crates/proxy-xray/src/outbound_sync.rs:348-370`: after successful activation (`store.add` + `mark_active`), call `pending_store.remove(label, member)` for the activated node.
- [ ] Confirm `teardown_active_node` (`outbound_sync.rs:593-645`) does not re-queue to pending (it currently does not); keep that behavior. Optionally add `retry_count` later.
- [ ] Decide on `count_pending` (wire to MCP or delete in C8).
- [ ] Run tests + clippy.

## Entry points

- `crates/proxy-sub/src/pending.rs:24-41, 63`
- `crates/proxy-xray/src/outbound_sync.rs:147-162 (get_pending), 348-370 (activation), 593-645 (teardown)`

## Validation

```
cargo test -p proxy-sub -p proxy-xray
cargo clippy -p proxy-sub -p proxy-xray -- -D warnings
cargo fmt --all --check
```

## Rollback

Single-commit revert; pending ZSets return to unbounded (pre-existing behavior).
