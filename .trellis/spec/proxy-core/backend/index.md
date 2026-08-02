# proxy-core Spec Index

Guidelines for the `proxy-core` crate — the core library containing data models,
configuration, fetchers, validator, store, scheduler, GeoIP, router, circuit
breaker, WARP integration, dedup, EWMA, and pacing.

| Guide | Description |
|-------|-------------|
| [Directory Structure](./directory-structure.md) | Module layout, sub-module organisation, and role of each file |
| [Error Handling](./error-handling.md) | `anyhow` vs `thiserror`, error propagation, forbidden patterns |
| [Quality Guidelines](./quality-guidelines.md) | Clippy rules, forbidden patterns, Redis storage conventions, testing, Prometheus low-cardinality contract |
| [Logging Guidelines](./logging-guidelines.md) | `tracing` usage, log-level conventions, what to log and what not to |
| [Settings Edit API Contract](./config-edit-api.md) | Cross-layer settings read/write contract, redaction, validation, and restart semantics |
| [Xray Route Eligibility](./xray-route-eligibility.md) | `try_xray` / `route_test` fresh-success filter (D2), circuit-open exclusion, latency preference |
| [Scenario Quality Tiers](./scenario-quality-tiers.md) | `QualityTier` exit-order tables, routes YAML dual-parse, premium hard boundary, `RouteDecision.tier` |
| [Validation Dial Budgets](./validation-dial-budgets.md) | Home-NAT guard: revalidate/admission dial caps, safer defaults, `dedup_key` alive matching |
| [Sticky Session](./sticky-session.md) | Source-IP → free-pool node binding: lease storage, selector contracts, fail-open matrix |
