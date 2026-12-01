# Extensions simple usage implementation

Follow the canonical order in [the approved implementation plan](../../../docs/ui/extensions-workspace-implementation.md):

1. Usage and content projection: add production-render regressions, demonstrate failure, simplify usage groups and original commands/actions.
2. Detail navigation and action footer: direct Settings, original draft lifecycle, fixed status/next action, original management callbacks in More.
3. Catalog, triggers and outcomes: all-handler locations, precise labels, no duplicate banner, actual trigger copy and failure recovery.
4. Interaction and quality acceptance: scoped/full Desktop tests, strict lint, formatting, required source gates and isolated actual UI evidence where available.

Every Cargo process sets CARGO_BUILD_JOBS=1, CARGO_INCREMENTAL=0 and RUSTFLAGS=-C codegen-units=256. One process at a time, resumable background execution. Preserve existing working-tree changes. Do not start installed/native/user-data operations. Record results and remaining verification limits in outcomes.md.

## Task-first UX follow-up

The user's latest correction is implemented within the existing Detail navigation and action footer, Catalog, triggers and outcomes, and Interaction and quality acceptance steps. [Task-first UX boundary](task-first-ux.md) records the revised navigation, component choices, retained owners and acceptance. It supersedes the earlier permanent Activity tab and usage-first automatic-resolver entry without advancing runtime capability phases.
