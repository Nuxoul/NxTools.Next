# Workflow authoring and execution design

## Module ownership and interfaces

- `nxtools-extensions` owns the workflow definition, action catalog, typed bindings, validation and sequential execution module. Its interface compiles a definition into a validated plan and executes that plan with explicit input, effects and cancellation. Callers do not resolve node references or orchestrate individual effects themselves.
- `nxtools-core` owns checked creation and editing under the existing configuration lock. A dedicated built-in workflow edit operation is distinct from generic import/replacement.
- Desktop Extensions owns saved/draft admission, current-definition identity, progress/activity and adapters into existing Clipboard/history/notification owners. Production and owned-test adapters are the real effect seam; no second native broker or independent workflow queue.
- GPUI owns authoring presentation and focus. Draft edits are pure model commands. C# continues owning native Clipboard operations; first-release actions do not introduce window/key/process APIs.

Proposed new code is grouped by lifetime: workflow model/validation/run in the extension crate, Core transaction tests beside the existing extension configuration owner, Desktop invocation/effect integration beside Extensions, and a workflow authoring view with procedure and parameter-dialog modules. Existing download routing remains its own execution module.

## Definition and validation

Introduce an additive `Workflow` declarative action containing a versioned ordered definition. A step has stable identity, action kind, parameters/bindings, readable name/comment, enabled state and post-action delay. Bindings are literal text, workflow input or an earlier compatible step output; they are not script expressions or arbitrary host-method strings.

The initial library is text trim, literal replacement, line deduplication preserving first occurrence, upper/lowercase conversion, Clipboard copy, derived-history output, notification and delay. Ordinary text blocks are built-in Rust behavior. No Script enum variant or interpreter identity is synthesized for them.

First-release definitions are finite sequences, up to64 steps, within the existing manifest byte budget. Each text value stays within the Clipboard adapter's131072-byte ceiling. Destination effects retain their original non-whitespace/NUL/source constraints. Notify title/message retain256/4096-byte bounds and support the existing Info/Success/Error levels. Delays are nonnegative typed millisecond durations, awaited with cancellation rather than a UI-thread sleep; explicit waits are not silently cut off by a script-process timeout. Native effects retain their existing deadlines and capacity limits, including the15-second native copy deadline. No effect is reported complete merely on dispatch.


Compilation resolves stable IDs and types once, validates enabled-step parameters and rejects missing/forward/disabled producers for enabled consumers. Disabled steps keep editable data but have no effect or post-delay. Invalid authoring drafts remain editable with precise field diagnostics; Run requires a valid plan. Copy/paste and reorder use the same validator, without silently rebinding by row index or label.

The UI action catalog derives supported controls, help and output choices from actual action definitions. Unsupported kinds are rejected rather than routed to an evaluator or placeholder.

## Execution and effect truth

Use one immutable plan and input snapshot per run. Sequential execution awaits each real effect; only state transitions are published. Pure text operations run off the GPUI callback path. The current run owner limits concurrent manual runs and retains cleanup accounting.

Production adapters reuse `ClipboardExtensionAdapter` and `NotificationCenter`, not raw DB writes, new Clipboard commands or another toast manager. A workflow handler contributes one causality hop; its individual steps are not recursive extension invocations. Preserve the root, handler path and source origin through derived/copy effects.

- Derived-history output requires an active source at commit. Source-identical text is a truthful no-change result; duplicate output may update/reuse an existing item ID. Record the actual committed ID, not an assumed new row.
- Blank/NUL/oversized destination content receives an actionable error before the effect; never copy the original text as a fallback.
- Native Copy waits for the existing completion receipt. Cancellation may happen after application, so committed/applied effects remain facts.
- Later cancellation stops subsequent steps and delays; it does not roll back a history write or native copy.
- Terminal results carry committed receipts/metadata and do not apply effects a second time through the legacy completion path.

Retain payloads only for the active run and current editor result inspection; historical activity keeps bounded metadata/result IDs, not all intermediate text. The existing64-committed-ID accounting remains authoritative.

## Admission, publication and testing drafts

Current Clipboard availability, manual admission, service dispatch, runtime registration and UI-host effects require script trust. Add an explicit validated built-in branch through those seams; do not relax Script verification or treat all no-runtime actions as workflow-authorized.

Saved admission requires the current enabled definition and original package/content identity. Built-in definitions have no interpreter approval, runtime declaration or file hashes. Registered workflow runs participate in the existing publication invalidation and cancellation owner. Script/runtime behavior and legacy hash fixtures remain unchanged.

Editor tests have a distinct application-owned draft origin, immutable revision and selected Clipboard input. They use the same compiler, runner and effect adapters, without installing or enabling the draft. A draft can execute only supported built-in kinds. Drafts based on a saved package are retired if their base identity changes; closing their owner requests cancellation and retains actual effect cleanup.

Single-step testing executes only the target. The test UI asks for required context/value overrides; it never runs producers implicitly and never rewrites the saved bindings. Editing and saving are unavailable while the current authoring test runs; Stop remains reachable. Existing-run activity and native completion remain observable independently of the parameter dialog.

## Checked persistence

Creation validates a normal no-runtime package and uses the existing checked import/section transaction, producing a disabled function until explicitly enabled.

Editing an existing built-in workflow needs a narrow checked Core operation: compare expected identity after locked reread, change only owned workflow/name/description data, recompute the original manifest content identity, preserve current enabled intent/settings/aliases/data UUID and publish once. It cannot change the package to Script or modify unrelated sections. Generic imported replacement continues to disable/reset according to current policy; `save_extension_settings` is not misused to write action definitions.

Durable commit and runtime publication keep their original distinct outcomes. Stale edits cannot overwrite another change. Save/Cancel in a parameter dialog only edits the workflow draft; global workflow Save performs persistence. No new fingerprint/ledger or migration framework is introduced.

## Authoring presentation

[Interaction contract](interactions.md) is authoritative for selection, context menu, clipboard, drag, shortcuts, dialog commit and focus. The procedure has a persistent focus scope, so deleting/moving a focused row does not leave an orphaned action path. Parameters use persistent Input states and an official scrollable Dialog/Form with a fixed Medium32 footer. Cross-entity work is deferred after leases.

Use an independent modeless GPUI window with the shared RESIZABLE caption, default1280×800 and minimum1040×640, not a child region of the main workspace. Palette232DIP, flexible procedure/result and variables300DIP remain simultaneously visible and scroll independently. The window root owns its editor and run subscription; main-page unmount/navigation cannot retire that draft. Reopening activates the current window without replacing unsaved data. Native close, caption Close and editor Close share the same deferred request: preserve pending saves, confirm dirty drafts, and confirm/cancel an active trial before waiting for its terminal receipt and continuing close. Main Run/Stop/Save use Toolbar.content; parameter Dialogs belong to the editor Root. The shared material readiness boundary prepares hidden native windows before reveal. See [window reference](../../../docs/reference-code/workflow-editor-window.md).

## Download composition host

Replace duplicate host/load controls with one site/example-link selection and a clear default/custom choice. The original default may include a saved single preference; clearing a custom route does not erase it. Show readable candidate names, actual trust/enabled availability and an ordered input -> stages -> final-link view.

A matching explanation does not execute code. Explicit Test resolution reuses the original resolver interface with an immutable draft-route snapshot, current package checks, cancellation and provenance. It does not enqueue a task, probe/submit recursively or use QueueOnly task creation as a preview. Typed resolver references remain the saved format, with eight-stage/no-duplicate/failure-stop/not-handled rules.

Only valid resolver operations appear in this host's menu. Generic workflow delay/disable data is not serialized into legacy routes. Resolver parameters remain package-global; any link into the existing package settings owner is labelled accordingly and retains the order draft. There is no fake per-stage setting override.

## Diagnostics

Define workflow save/run accepted and started, step started/completed/skipped/failed, cleanup-pending when relevant, and one terminal success/failure/cancelled event. Carry root correlation, run/step IDs, fixed action/reason, elapsed time and original native codes through existing ownership. Progress is step state/count, not a fabricated time percentage. Do not log parameters, source/result text, URLs, custom titles, paths, arguments or credentials; no pointer/frame/delay ticks.

## Compatibility and deferred capabilities

Existing declarative/script packages, hashes, import policy, settings and download routes retain their semantics. Unknown workflow format/action kinds fail explicitly. The approved [variable and node expansion](expansion.md) defines additive variable/output fields, actual typed text/source nodes and bounded structured control flow. The canonical P4–P8 sequence is unchanged; generic HTTP, subprograms and Windows automation are not palette placeholders.

Source changes and owned fixtures are separate from installed/native/user visual acceptance. No Release packaging, install, service operation or actual user Clipboard mutation is authorized by the planning review.

## Variable and node expansion

[Expansion contract](expansion.md) owns stable typed variable identities/defaults, complete binding/remapping, per-step typed output mappings, source errors, bounded branching/repetition and the supplied variable-panel shape. These additions use this same runtime, draft, checked-save and native-effect ownership.

## Approved context-first completion

[Completion](completion.md) augments the current owners with finite entry contexts, specific output bindings, role-specific resolver/candidate results and existing host query/effect adapters. Manifest Handler remains the single registration source. Existing compiler/run/draft/admission/save/cleanup paths extend in place; default serialization and old Clipboard input meaning remain. Editor sessions are keyed to package/Handler or fresh draft identity rather than one global window. Failure Continue preserves failed steps/receipts and a distinct terminal summary. Authoring uses official Form/Dialog/Select/ListItem/DescriptionList/Tag/Alert and Toolbar.content with the retained three-pane window. No new runtime/native broker, arbitrary host evaluator, framework edit or capability-phase reorder.
