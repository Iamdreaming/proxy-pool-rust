# Implementation Plan: quality-dashboard-readonly-v1

1. Update `web/src/types/index.ts` with `QualityStatus`,
   `QualityScoreBuckets`, `QualityRetentionStatus`, `FailureReasonCount`, and
   optional `QualityTrend` on `ScoreExplanation`.
2. Update `web/src/views/Dashboard.vue`:
   - add computed quality helpers
   - render a read-only quality summary section from `status.quality`
   - render explicit unavailable/no-sample states
3. Update `web/src/views/Proxies.vue`:
   - add a compact recent trend column from `score.trend`
   - keep existing refresh/query behavior unchanged
4. Run `npm run build` in `web/`.
5. Review git diff to confirm no paused stash or unrelated `.codex/config.toml`
   changes are staged.
