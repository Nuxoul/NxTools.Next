# Extensions presentation implementation plan

Status: implemented. The [product design](extensions-workspace-redesign.md) owns simplified usage and navigation; [outcomes](../../.trellis/tasks/11-27-extensions-simple-usage/outcomes.md) records verification and limitations.

## Change boundary

Replace repetitive protocol-oriented presentation with a concise catalog, actionable usage page, direct settings draft and one state/action footer. Preserve package admission, trust, enablement, events, search-provider intent, native APIs, invocation, cancellation and persistence owners.

This is an Extensions presentation slice. It does not advance the independent capability-expansion phases or implement resident/HTTP support. No protocol/schema additions, dependency changes, platform patches, package build, installation or service operations.

The latest [task-first UX contract](../../.trellis/tasks/11-27-extensions-simple-usage/task-first-ux.md) supersedes permanent Activity navigation and usage-first automatic resolver entry. Call history now lives in More, resolver-only packages with settings enter the original draft directly, v1 Settings omit unsupported persistent data, and manual ZIP entry omits the duplicate trust warning. Existing confirmation, settings, runtime and data owners remain.

## Source boundaries

| Owner | Retained owner and presentation contract |
| --- | --- |
| `rust/apps/nxtools-desktop/src/main_window/extensions_page/usage.rs` | Bounded author purpose, Source navigation, actual instructions and declared input constraints; group only entries with the same use, keeping automatic and chain-only resolvers separate. |
| `rust/apps/nxtools-desktop/src/main_window/extensions_page/catalog.rs` | Original attention precedence, accurate enabled intent and all-handler location/icon projection. |
| `rust/apps/nxtools-desktop/src/main_window/extensions_page/workspace.rs` | Original search/filter/scroll and action owners; one attention count, measured content-width catalog, usable search frame, original tools/keywords on Usage. |
| `rust/apps/nxtools-desktop/src/main_window/extensions_page.rs` | Existing settings and parked-draft ownership, deferred Sheet reconciliation, one 420-DIP Sheet and original close/focus lifecycle. |
| `rust/apps/nxtools-desktop/src/main_window/extensions_settings.rs` | Conditional Usage/Settings/Triggers/Source, direct editable settings, fixed state/action footer, original management callbacks in More, typed fields and independent event/provider intent. |
| `rust/apps/nxtools-desktop/src/main_window/extensions_page/activity.rs` | Original manual/automatic timeline and remediation owners. |
| `rust/apps/nxtools-desktop/src/main_window/extensions_page/trust_confirmation.rs` | Exact identity/native environment inspection, complete whole-user warning and independent confirmation. |
| `rust/apps/nxtools-desktop/src/main_window/extensions_page/removal.rs` | Original removal review, dependent chains, retained-data choice and identity-bound confirmation. |
| `docs/extensions/examples/github-public-proxy/main.py` | Consent false returns not_handled and keeps the original URL. Enablement never proves proxy effectiveness. |
| `docs/extensions/examples/github-public-proxy/extension.json` | Short purpose and field names; unchanged keys, defaults, permissions, matching and actions, with explicit third-party consent and risk. |
| `docs/extensions/examples/clipboard-text-tools/extension.json` | Actual text/count/byte applicability; absent declarations never produce inferred constraints. |
| `rust/apps/nxtools-desktop/src/main_window/visual_preview/extensions.rs` | Scratch-only, disconnected production rendering for catalog, proxy Usage/Settings, trust and confirmation windows. |

Reference authority: [WinShun and existing presentation boundary](../reference-code/winshun.md), [extension protocol](../extensions/PROTOCOL.md), [component-first rules](../../.trellis/spec/shared/ui-component-selection.md), [current release](../reference-code/gpui-kit-0100.md). Legacy NxTools has no matching extension manager; do not claim a legacy lifecycle migration. This slice retains the already documented WinShun comparison and existing Next owners.

## Presentation contract

Use small read-only projections beside the existing view code, not a new service/controller:

- Package usage locations: unique features, stable product order, counts computed from actual handlers.
- Usage groups: feature/entry and actual applicability, keeping automatic and chain-only resolvers separate; existing title and keywords, typed declared input constraints, existing eligible action.
- Primary state: the current original attention decision plus enabled intent; one label and one existing action route. Field errors and run outcomes retain their own owners.
- Optional tabs: Settings only with settings fields; Triggers only with actual automatic events or search providers. Resolver declarations alone never produce Triggers.
- Long author descriptions: bounded preview and explicit Source navigation. No inferred summary, automatic rewriting or new manifest metadata.

Use exact current Component 0.10.0 source: `vendor/gpui-component-0100/src/sheet.rs` for title/footer/close/size, `toolbar.rs` for public content slots, `button/button.rs` for toolbar ghost/compact adaptation, and the existing Settings/Form/Tab/Menu composition. No vendor changes.

### Draft and navigation lifecycle

An explicit Settings navigation schedules draft creation/restoration through the existing `open_settings`/`PackageSettingsDraft` owner. Do not allocate or update InputState from the Sheet render closure. Reopening the same package restores its parked draft; changing package retains the existing park/reconcile behavior. External commit/replacement continues to invalidate stale drafts through the original revision path.

Settings Save/Cancel stays separate from package enablement. Alias editing retains its original explicit Save/Cancel, cannot borrow Settings Save, and remains local to the selected command. Closing details does not commit either draft or cancel a running invocation.

Preserve one Sheet and existing modal stack. Open/close, navigation and application updates remain deferred after entity leases, including cached or immediate paths. Nested trust/removal/picker cancellation returns to the same package; closing the Sheet restores the original catalog/activity focus.

### Package copy compatibility

Shorten project-maintained sample descriptions/titles only where actual behavior has been verified. Keep settings keys, defaults, permission declarations, opt-in semantics, handlers and script outputs unchanged unless an existing copy field itself is being edited.

A manifest copy edit changes package content identity. Never rewrite installed immutable packages, automatically replace same-ID user packages, bypass trust or silently reset settings. Existing installed versions still use bounded author-description previews; new sample content enters through the original explicit import/replacement flow. If revised sample descriptions omit risk from the short purpose, retain the full product risk at the actual consent/trust decision and in accessible package documentation/source details.

### Diagnostics

Retain existing operation events/correlation IDs for accepted/start, meaningful transitions, success/failure, elapsed time and native codes. UI navigation is not a new cross-process operation and needs no repeated view/render logs. Reusing commands must preserve their native owner and terminal reporting. No new frame, pointer, progress-tick, author-payload or credential logs; no temporary probes in the delivered change.

## Ordered implementation

### 1. Usage and content projection

Add red-capable tests to the existing production-render fixtures before replacing prose. Cover the exact GitHub resolver shape, the three bundled examples, mixed feature handlers, absent descriptions, long descriptions and absent `accepts`.

Implement concise entry groups, supported-input labels and Source navigation. Move commands, fixed tool items and original keyword editor into their own usage groups. Remove unconditional enablement prose and stale tab names. Keep original eligible action dispatch; do not start scripts to inspect capabilities.

### 2. Detail navigation and action footer

Test direct Settings entry, parked draft return, cancel/save failure, trust/enable separation and exact deferred dispatch. Then replace routes and footer, preserve actual typed fields, and move low-frequency actions into the official menu. When a blocker occupies the main action, keep explicit stop reachable in More for already-enabled packages.

Update actual callback tests to the new visible navigation. Do not merely rename selectors or remove original pointer/keyboard/transaction assertions. Keep source-focused management and data actions reachable.

### 3. Catalog, triggers and outcomes

Test all-handler location projection, precise status labels, actual content-width grid, pending-tab counts and no filtering/navigation side effects. Then update catalog and trigger copy, remove redundant summary, and align failure recovery with actual outcome categories. Preserve running-first session ordering, no-event-replay, manual cancellation and original inline Clipboard feedback.

Apply verified sample copy through normal source package fields, with the compatibility boundary above. Source rendering must retain original matching rules and full review information.

### 4. Interaction and quality acceptance

Run the existing Extensions/desktop regression suite after targeted tests, scoped production/test lint, formatting and required architecture gates. Exercise default/minimum Light/Dark and actual production controls. Capture and inspect the GitHub proxy, text tools, multi-feature package, long/error/busy settings, trust and removal surfaces. Compare directly against product-design section 10.

Finish by aligning the shared UI guidance with the approved implemented design. Do not label historical HTML or screenshots as the new implementation. Native DPI/reader/user visual acceptance is recorded separately.

## Verification plan

Run only after deciding what the result will change:

| Check | Concrete failure detected | Response |
| --- | --- | --- |
| `python tests/architecture/spec-contracts.py` | Broken spec links/evidence or owner contract structure | Repair links/structure in changed documents; distinguish existing unrelated failures. |
| Local links/fences for both design documents | Missing implementation/source/asset references or malformed diagrams | Correct document targets or Markdown. |
| `python tests/architecture/gpui-component-catalog.py` | Component guidance/catalog authority drift when those documents change | Restore exact released component guidance; never relax the catalog to fit a design. |
| `python tests/architecture/gpui-release-contracts.py` | Approved dependency/framework delta has changed | Keep this presentation change on the approved graph; report unrelated baseline failure separately. |
| `python tests/architecture/markdown-editor-contracts.py` | Editor provenance differs from approved source | Preserve the editor; do not touch editor code for this presentation slice. |
| `cargo test -p nxtools-desktop <targeted-test-filter>` then `cargo test -p nxtools-desktop` | Production-render, focus, dispatch, draft, trust/event/feedback regressions | Fix the owning in-scope behavior and rerun affected tests; keep full-suite failures visible. |
| `cargo clippy -p nxtools-desktop --all-targets -- -D warnings` | New production/test type or lint defects | Fix the changed owner without changing unrelated modules. |
| `cargo fmt --all -- --check` | Formatting drift | Format changed files only; preserve unrelated working-tree edits. |
| Real UI at 1060×650 and 920×480 in both themes | Clipped tabs/controls, unreadable copy, unreachable footer or wrong focus return | Fix composition, not window budget or font size. |

Before every direct Cargo invocation set `CARGO_BUILD_JOBS=1`, `CARGO_INCREMENTAL=0`, `RUSTFLAGS=-C codegen-units=256`; use long/resumable execution and never duplicate a surviving build. Do not start Cargo if the user has declined builds for memory pressure. Documentation-only delivery uses source/document checks, not Cargo or product launch.

## Delivery boundary

Product implementation follows the approved design and the ordered steps above. Release packaging, installed extension execution, service operations and real user-data changes are separately authorized.
