# PRD: quality-dashboard-readonly-v1

## Background

`pool-quality-metrics-v1` added a shared `ServiceStatus.quality` object and
low-cardinality Prometheus metrics. The Web Dashboard still shows only pool
counts, dependencies, WARP/xray, and per-proxy score details. Operators need a
read-only UI surface that makes the new quality summary visible without
restoring paused dashboard operation drafts or inventing backend fields.

## Goal

Expose the existing backend quality fields in the Dashboard as read-only
operator evidence.

## Non-Goals

- Do not restore `dashboard-ops-polish-v2` stash or any paused frontend draft.
- Do not add new apply/update/delete controls.
- Do not call `update_service`.
- Do not implement source-level quality ranking; backend source-quality fields
  are not available yet.
- Do not display fake logs, simulated metrics, or inferred fields as if they
  came from the backend.

## Requirements

### F1: Typed Quality Contract

Add frontend types for `StatusResponse.quality`, including score buckets,
recent success/failure summary, stale proxy count, retention-risk counts, and
normalized failure reasons.

### F2: Dashboard Summary

The overview page must show the backend quality summary from `/api/status`:

- aggregate recent success rate or a clear unavailable/no-sample state
- stale proxy count and stale threshold
- retention-risk counts
- score bucket distribution
- normalized recent failure reasons when present

### F3: Proxies Read-Only Trend

The Proxies page may use existing `/api/proxies/scores` data to show per-proxy
recent trend fields if present. The page must continue to work when old
responses omit `score.trend`.

### F4: Truthful Unavailable State

If `quality` is missing from `/api/status` or score trend fields are absent, the
UI must show an explicit unavailable/no-data state rather than deriving fake
values from unrelated fields.

## Acceptance Criteria

- [x] Frontend TypeScript types include `StatusQuality` and optional score
      `trend` fields matching current backend contracts.
- [x] Dashboard renders quality summary only from `status.quality`.
- [x] Dashboard score bucket visualization is stable across empty/non-empty
      pool states.
- [x] Dashboard shows normalized failure reasons only when provided by backend.
- [x] Proxies page shows recent samples/success/failure trend when
      `/api/proxies/scores` includes it.
- [x] No new mutating UI action is introduced.
- [x] `npm run build` passes in `web/`.
- [x] Existing backend validation remains green if touched by type or contract
      changes.
