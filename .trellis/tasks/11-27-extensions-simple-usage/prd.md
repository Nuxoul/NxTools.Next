# Simplify Extensions usage and management

## Goal
Users can understand an extension, find its actual entry and configure it with fewer steps. Implement the user-approved [Extensions design](../../../docs/ui/extensions-workspace-redesign.md); approval explicitly prioritizes simpler usage.

## Requirements
- R1: Concise Usage page with actual actions/keywords/input applicability; no duplicate state, unconditional automation prose or matcher expressions.
- R2: Direct editable Settings on first navigation; preserve explicit Save/Cancel, parked drafts, validation, stale identity and password/path behavior.
- R3: One fixed state/action footer, accessible enable/disable, original trust and removal confirmation, low-frequency management in More.
- R4: Catalog projects all actual locations, accurate enabled intent and one attention count. Conditional Triggers contains only actual automatic events/search providers.
- R5: Keep exact package/runtime/native/transaction/invocation/cancellation and diagnostics owners, no browse-time effects.

## Acceptance
Production-render regressions cover R1–R4 for the GitHub resolver, tools, mixed entries, long descriptions, Settings pointer/keyboard, draft return/cancel and fixed action bounds. Existing trust/enable/revoke, data and manual feedback tests remain. Verify original temporary config bytes stay unchanged while browsing/editing/cancelling (R2/R5). Run scoped/full Desktop tests, lint and source gates; distinguish visual/native acceptance.

## Scope
Desktop presentation and relevant tests/specs only. No market, HTTP/resident feature, protocol/schema, framework patches, packaging, install, services or user-extension execution. Author-supplied descriptions are not inferred or rewritten. Sample manifest copy changes use normal content-identity/trust rules, never mutate existing installed packages.
