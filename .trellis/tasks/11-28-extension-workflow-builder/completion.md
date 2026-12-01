# Extension workflow completion

Status: implementation complete; physical/native and user acceptance remain separate. Authority: [approved snapshot](../../../.pi/plan/完成扩展动作系统-真实接入-上下文-编辑与调用闭环-20261129-1200.md). This continues the existing workflow task and its canonical implementation sections; extension capabilities remain P0–P8.

## Scope and outcome

Create/edit/test/save/reopen/enable and actually invoke no-code functions through all existing extension roles: Clipboard action/committed; Downloads resolve/action/created/completed/failed; Quick Launch command/provider; Tools action. Workflows remain an Extensions capability, with the existing independent modeless editor, not an independent Actions module or mouse panel. Other Tools work is paused. Automatic subscriptions and ordinary-search participation remain separately opt-in/default-off.

## Contracts

- Manifest Handler owns feature/entry/keywords/matches/accepted input. Do not duplicate persisted registration inside the workflow.
- Finite typed context fields expose only values genuinely supplied by that entry. Named context and specific step-output references are direct bindings, not user-authored expressions or arbitrary JSON paths. Missing optional data is not an empty/current-item substitution.
- Resolver result/not-handled, candidate generation with declared selected action, and ordinary effects/terminal status are distinct typed results. Candidate preparation cannot open/copy/launch. Resolver execution cannot submit or recursively resolve downloads.
- Active Clipboard-item/download-task reads differ from immutable trigger snapshots. Existing host methods and native receipt owners remain authoritative; no new HTTP/image/full-search/resident/evaluator/native automation capability.
- Default failure behavior remains Stop. Explicit Continue retains Failed step state, success/error outputs and actual receipts; terminal summary distinguishes completed-with-failures. Stop/cancellation is not recoverable through Continue. Fresh invocation and loop iterations cannot reuse stale producer output.
- Old Clipboard workflow serialization and legacy bindings keep their meaning. Additive defaults omit serialization. Checked locked Core saves preserve package/Handler identity, enabled/settings/aliases/data and unrelated sections. Imported edits create new immutable snapshots.
- Saved/draft runs retain original bounded admission, causality, publication invalidation and cleanup. Debug/diagnostic output excludes payloads; lifecycle events carry correlation, state, elapsed and owning native codes.

## UI contract

Creation uses one short Form/Field + Dialog with entry selection, then the existing1280×800/min1040×640 independent editor. Keep232DIP palette, flexible procedure/results and300DIP variables. Header retains destination/role. Input context, mutable definitions and trial values are distinct. Result editor is role-specific. Binding picker offers literal/context/step output/variable with type filtering and accepted-only create-and-map. Same package/Handler reuses its draft; other targets and new drafts have separate identities.

Use locked official0.10.0 compounds: Form/Field/Dialog; Select/SelectState; Input/Textarea; ListItem for steps; DescriptionList/Tag for read-only context; Alert for errors. Medium Save/Run/Stop Buttons use Toolbar.content. Existing material readiness, deferred cross-entity work, scoped shortcuts, native/caption close and real pending-save/Stop cleanup remain. No framework/vendor changes.

## Execution and verification order

1. Typed context/output/result definitions and compiler/runtime regressions; preserve old default APIs while migrating callers.
2. Checked Core registration/save and real Desktop entry/effect adapters, including Script-independent built-in admission without relaxing Script trust.
3. Context-first editor/parameter/result forms, exact-target sessions and type-aware palette.
4. Entry-specific trial samples through production adapters; explicit fixture replay rather than live event subscriptions.
5. Six end-to-end examples, generated Schema and author/protocol documentation.
6. Integrated owner tests/lint/format, full Desktop once with owned fixtures, isolated Light/Dark/default/minimum interaction checks, at most one bounded review and focused fixes.

Approved public regression seams: definition/compile/run/runtime invocation; checked Core file transaction; original production entry adapters; temporary SQLite/native ACK/task fixtures; actual GPUI window/form/pointer/key lifecycle. Each red test names a user-observable failure, then the owning implementation changes. Parent coordinates one Cargo lane with CARGO_BUILD_JOBS=1, CARGO_INCREMENTAL=0, RUSTFLAGS=-C codegen-units=256. No commit/package/install/service or user-state mutation.

## Acceptance

Each advertised role must survive create→configure→trial→save→reopen→enable→real dispatch. Returned resolver/candidate/effect results are usable by their actual owners. Ordinary query typing has no click effects. Events retain exact committed identity/causality. Old workflows and independent drafts remain intact. Report source/compiled/isolated GUI/physical native/user acceptance separately; no test count or screenshot alone establishes completion.

## Verified implementation boundaries

- Host-neutral definitions/compiler/runtime cover all ten roles,25 finite context fields, direct context/specific-output bindings, typed resolver/candidate results, eight additional existing-host operations and explicit Stop/Continue. The original24 operations and default serialization remain compatible.
- Core exposes `save_extension_workflow_handler_checked` alongside the legacy single-Clipboard API. Exact package/hash/Handler checks retain sibling handlers, settings, enablement, aliases, data identity and imported immutable snapshots.
- [Workflow starters](../../../docs/extensions/examples/workflow-starters/README.md) contains six scenario families across ten editable Handlers. Core tests import/stage the real package, edit each exact Handler and reopen with all subscriptions disabled.
- Extensions/Core/Finder owner suites:442passed/0failed/0ignored; affected strict Clippy passed. Core workflow transaction suite13passed after the internal request ownership change. Resolver default/custom routing suite2passed.
- Public Schema generation/contracts and required spec/component/release/Markdown source gates passed. Fresh isolated-codecs Archive worker plus actual native create-result and repair-progress fixture exports passed2/2.
- Desktop saved/draft adapters admit built-in Workflow independently from Script approval across the ten roles. Existing event opt-in/dedup/causality, resolver-chain ownership, query generation, finite host authorization, native ACK and cleanup remain in their original modules.
- The independent editor now authors Handler registration, typed context/named outputs, all32 operation forms, explicit resolver/candidate business results and role-specific trial samples. Creation uses the short official registration Dialog; multi-Handler packages select an exact target. Registration and accepted inline-variable edits participate in dirty/undo/save.
- Window sessions are keyed by package/Handler. Candidate calculation and explicit activation are separate: Open/Copy/Program use the existing single-step trial/native receipt path; Query delegates to the original Quick Launch UI owner and shows its actual completion result.
- Desktop final workflow74/74 and provider8/8 suites passed. Full Desktop execution plus focused verification covers2338 distinct passing tests with4 native fixtures explicitly ignored. Affected strict lint/format, final Debug and source gates passed; one bounded source review found no concrete in-scope defect. Final Light/Dark/default/minimum captures and isolated pointer/text/save/close were inspected. Exact verification layers and remaining native keyboard/drag, physical and user acceptance are recorded in [outcomes](outcomes.md).

