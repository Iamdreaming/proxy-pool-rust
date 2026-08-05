# Design: xray active failure persists

## Decision

Symmetric with C1: the circuit breaker is the single feedback primitive. First failure → `mark_failed_with_circuit`; success → in-place reset (C1). This makes the 600s `validation_failed_until` map redundant for gateway exclusion once `try_xray` uses `is_circuit_open` (post-C1). Keep `validation_failed_until` for pending-admission gating (its current role) so the two admission paths stay decoupled.

## Why not teardown on first failure

D1's 2-consecutive gate tolerates transient blips. Writing `mark_failed_with_circuit` on the 1st failure is enough to make the gateway back off for the circuit window without losing the node from the active set prematurely. The 2nd failure escalates to teardown.

## Coupling with C1

Implement together: C1 unifies `try_xray`'s `is_circuit_open` consumer, which is what makes F2 work without a new cooldown system.
