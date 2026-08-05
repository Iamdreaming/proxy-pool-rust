# Design: circuit reset wired

## Decision

Use the existing circuit breaker as the single feedback primitive. F1 resets in-place on the success write path; F2 makes all consumers time-aware. See parent `design.md` §"Design decision: circuit breaker as the unified feedback entry".

## Why in-place reset (not explicit calls)

`store.add` is the single choke point for every success path (scheduler revalidate, xray active revalidation, subscription basics). Resetting there covers all paths with one edit. Explicit `mark_success_with_circuit` calls at each success site is the fallback if `add`-based reset causes score jitter — but since `add` already recomputes score, flipping `circuit_open` adds no extra jitter.

## Failure-path symmetry (C3)

C3 makes the xray active first-failure path call `mark_failed_with_circuit`, so the same primitive owns both directions. Implement C1 and C3 together in one WIP cycle.
