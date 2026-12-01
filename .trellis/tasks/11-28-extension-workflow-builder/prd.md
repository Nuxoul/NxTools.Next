# No-code extension builder and download composition

## Goal

Non-programmers can create, edit, test and reuse a real multi-step function without writing JSON, manifests or scripts. Download-link processing becomes understandable composition instead of a registry-oriented configuration form.

## Background and references

The user accepted the recommended initial Clipboard-history text workflow and supplied two interaction references: a step context menu with editing operations, and a double-click parameter editor with common step settings. The requested surface is an action palette beside an ordered procedure, with direct drag/reorder and normal desktop editing behavior.

Current source has fixed declarative actions and a dedicated resolver chain, but no general workflow executor. Clipboard actions currently require Script/runtime approval throughout several dispatch paths; HTTP and desktop automation are not published blocks. [Execution evidence](research.md) records the actual interfaces and canonical capability status.

The current download editor starts empty, exposes duplicate saved-host/open and typed-host/load paths and uses internal handler-reference labels for selection. Evidence: `repo:rust/apps/nxtools-desktop/src/main_window/extensions_settings.rs#reference_label`, `repo:rust/apps/nxtools-desktop/src/main_window/extensions_settings.rs#open_chain`, `repo:rust/apps/nxtools-desktop/src/main_window/extensions_settings.rs#render_chain`.

## First-release scope

- Extensions -> Create/Edit function opens an independent, modeless, resizable and maximizable editor window. It has its own caption, default1280×800 and minimum1040×640, with palette/procedure/variables visible together. The catalog remains in the main window. Parameter forms use official modal Dialogs owned by the editor window.
- Built-in text trim, literal replacement, line deduplication and upper/lowercase conversion; real Clipboard copy, derived-history output, unified notifications and cancellation-aware delay.
- Workflow input is explicitly selected Clipboard-history text. Earlier text outputs are selectable by readable step name. Ordinary blocks run in Rust without requiring an external script interpreter.
- New workflow creation, ordinary editing, saved invocation from the Clipboard extension menu, full-draft trial execution and selected-step testing.
- Download processing uses the same step interaction vocabulary and its original resolver execution/persistence owner; generic workflow actions are not silently treated as download resolvers.

## Requirements

- R1: Download authoring has one coherent source/site -> processing steps -> final-link path. Accept a site or example download URL, normalize through the existing URL/host rules, eliminate duplicated load controls and present names rather than package/handler IDs. Matching display is read-only; explicit Test resolution invokes handlers without creating a download task.
- R2: Actions have normal parameter controls, readable input/output binding and useful help. The user never has to author code or a variable expression for the initial action set.
- R3: A saved function is runnable and reusable. The same validator and executor back editor tests and saved functions; a visual-only editor or hidden generated-script requirement does not satisfy the goal.
- R4: Validate exact steps/fields and show real execution status/results. Single-step testing uses explicit inputs and never secretly executes producer steps. Stop is responsive and terminal success depends on actual effect completion.
- R5: Preserve unsaved drafts, explicit Save/Cancel, original package identity, current-definition checks and native ownership. New/imported functions require explicit enabling. Ordinary edits to an existing built-in workflow preserve its enable/settings state through a narrow checked Core save, without changing generic import/replacement policy.
- R6: Use the approved GPUI graph/theme/typography, official styled list/menu/dialog/form controls and original focus owners. No framework patch or replacement notification manager.
- R7: Right-click operations include edit/help, copy/cut/paste, duplicate, delay insertion, selected-step testing, disable/enable and delete. Multi-selection and scoped shortcuts follow the [interaction contract](interactions.md); text fields retain their own editing shortcuts.
- R8: Double-click and Edit action open the same parameter draft. It includes action-specific fields plus name/comment, disabled state and post-action delay. Save applies one authoring edit; Cancel/close/Escape discard it and restore procedure focus. Disabled steps remain editable.
- R9: Palette drag inserts at a visible target; existing-step drag moves a selected block without changing values or identities. Copy remaps internal output references; cut/move preserves identity where applicable. Undo/redo covers authoring changes, not already applied runtime effects. Invalid references are explicit, never silently rebound.
- R10: The palette and context menu contain only genuinely supported actions/operations. Saving or browsing does not execute or enable a function. Authoring tests are explicit real executions with selected inputs, not installed-definition approval or hidden config publication.

## Acceptance criteria

| ID | Requirements | Observable acceptance |
| --- | --- | --- |
| AC1 | R1 | Configure a real resolver order without IDs or duplicate load actions; saved order equals actual invocation order, and Test resolution creates no task. Original default/preference, eight-stage, duplicate-reference and failure/not-handled semantics remain. |
| AC2 | R2/R3 | Build Clipboard text -> deduplicate/replace -> derived-history result/copy, bind previous output, save, explicitly enable, reopen and invoke without editing code or installing an interpreter. |
| AC3 | R4 | Missing input identifies its field; a failed/cancelled effect cannot become success. Single-step test executes only its target and asks for missing test inputs. |
| AC4 | R5 | Save is identity-checked and preserves unrelated sections. Editing an existing built-in function does not accidentally disable it/reset settings; imports retain current defaults and script approval remains unchanged. |
| AC5 | R6 | Real pointer/keyboard controls, readable selection and reachable fixed actions at default/minimum sizes in Light/Dark; focus returns correctly after menu/dialog/drag cancellation. |
| AC6 | R7/R9 | Copy/cut/paste/duplicate/move/delete multi-step selections preserve order/parameters; internal bindings remap correctly, external invalid bindings are visible, and Undo restores exact identities/values. |
| AC7 | R8 | Double-click opens once and never executes; step Save commits once, Cancel/close/Escape commit nothing. Disabled steps can still be edited/enabled. |
| AC8 | R9 | Actual drag/drop inserts or moves at the displayed target; drop outside/Escape makes no change. Keyboard reorder and scrolling preserve the selection and destination. |
| AC9 | R3/R4 | Owned temporary SQLite records verify exact output and original preservation. Unchanged text reports no change, duplicate output reuse reports the actual committed ID, deleted-source and native failures remain truthful, and cancellation cannot undo committed effects. |
| AC10 | R10 | Browse/edit/cancel do not save, enable or execute. No unsupported palette/menu placeholders; procedure shortcuts do not steal text editing. |

## Key decisions

Follow the supplied structured-step reference rather than requiring free-form wire drawing. Keep procedure editing, parameter drafts and execution separate. Use an application-owned typed step clipboard so editing steps does not replace the user's real Clipboard contents. Reuse original Clipboard/history/notification effects and invocation/activity ownership; do not synthesize Script/runtime/trust metadata for built-in functions.

Notifications expose the existing supported Info/Success/Error types and message content. Global notification position/style/duration remain authoritative. Ordinary workflow Save and import/replace are distinct operations, so editing does not inherit the import operation's reset behavior.

The workflow/action system remains an internal Extensions capability, not a first-level Actions feature, generic action panel or Quicker-compatible runtime. Its independent editor window remains. Other Tools implementation is paused; the approved [completion contract](completion.md) includes all existing extension roles while keeping subscriptions/ordinary-search participation separately default-off.

## Out of scope for the first release

Free-form graph wiring, subprogram conversion/grouping, general filesystem/HTTP/window/keyboard/process automation, resident execution and custom notification placement remain outside this slice. The approved [variable and node expansion](expansion.md) adds typed variables, text processing, explicit text sources and bounded structured conditions/loops. The existing P4–P8 capability order is unchanged; deferred actions are not presented as working blocks. No release packaging, installation or service/user-configuration mutation is authorized.

## Technical design and delivery

[Design](design.md) owns model/dispatch/identity/effect integration; [implementation plan](implement.md) owns ordered work and checks; [interaction contract](interactions.md) owns concrete editor behavior. The approved [expansion](expansion.md) extends these contracts with variable definitions and output mapping, additional text nodes, native text sources and structured control flow.

## Approved context-first completion

[Context-first authoring](context-authoring.md) records exact feature input/result boundaries. The approved [completion contract](completion.md) includes Clipboard action/committed, Downloads resolve/action/created/completed/failed, Quick Launch command/provider and Tools action; typed context/output/result binding, explicit failure continuation, target-scoped editor sessions and entry-specific trials. Manifest Handler remains registration owner, old definitions retain semantics and saved enablement, and only existing published effects/queries are exposed. Its acceptance augments AC1–AC10 with actual full-role dispatch; no standalone action product or deferred capability expansion is implied.
