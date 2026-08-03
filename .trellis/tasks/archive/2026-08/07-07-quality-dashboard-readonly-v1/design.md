# Design: quality-dashboard-readonly-v1

## Options Considered

### Option A: Dashboard-only Quality Band

Add one read-only quality section to `Dashboard.vue`, backed by
`StatusResponse.quality`.

Trade-off: smallest change and lowest risk, but the Proxies page still hides
per-proxy trend fields that already exist in score explanations.

### Option B: Dashboard Summary + Proxies Trend Columns (Recommended)

Add global quality summary to `Dashboard.vue` and add compact trend fields to
`Proxies.vue` using existing `/api/proxies/scores` data.

Trade-off: slightly more UI work, but still only consumes real backend fields
and gives operators both pool-level and row-level evidence.

### Option C: Dashboard + Fetcher Source Quality

Also add source-quality ranking to `Fetchers.vue`.

Trade-off: not acceptable for this task because backend source-level quality
fields are paused under `fetcher-source-quality-ranking`. Showing it now would
require local inference or fake data.

## Chosen Design

Use Option B.

## Data Flow

```text
/api/status -> StatusResponse.quality -> Dashboard quality summary
/api/proxies/scores -> ScoredProxy.score.trend -> Proxies trend cells
```

No new API endpoints are introduced. No writes are sent from the new UI.

## Dashboard Layout

Add a read-only quality card below the existing service/protocol cards:

- recent success rate: percentage when `recent_success_rate` is numeric,
  otherwise `无样本`
- stale proxies: `stale_proxies` plus a human-readable threshold
- retention risks: below-min-score and hard-failure counts
- score buckets: horizontal distribution rows for `untested`, `poor`, `fair`,
  `good`, `excellent`
- recent failure reasons: compact tags/counts from `top_failure_reasons`

If `status.quality` is absent, show a warning/empty state saying the backend
does not expose quality summary fields yet.

## Proxies Layout

Extend the existing score-driven table with one compact trend column:

- recent sample count
- recent success rate when present
- recent failure count

When trend is absent, render `-`. Existing score/retention columns remain
unchanged.

## Styling Constraints

Follow the current Naive UI card/table style. Keep the operational dashboard
dense and scannable; no hero section, decorative imagery, fake logs, or nested
cards.

## Validation

- `npm run build` in `web/`
- optional targeted TypeScript checks through the build
- no SSH and no `update_service`
