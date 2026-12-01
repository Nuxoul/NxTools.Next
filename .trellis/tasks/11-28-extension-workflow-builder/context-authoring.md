# Context-first workflow authoring

Status: approved implementation in progress. [Completion contract](completion.md) and the linked approved snapshot define full existing-role coverage.

## Goal

Authors can tell where a function appears, when it runs, which feature information it receives and what its result means before adding steps. Existing independent-window, draft, checked-save and execution/effect owners remain.

## Confirmed product placement

The user keeps the workflow/action system as an Extensions authoring/execution capability, not a new first-level Actions module or generic mouse action panel. Quicker external-action execution/format compatibility is not selected. The independent workflow editor window remains part of Extensions. Other Tools investigation is recorded in [opportunities](../../../docs/ui/quicker-other-tools-opportunities.md), but its implementation is paused until this work is complete.

## Confirmed behavior and gaps

- New saves hard-code `clipboard/action`, single text input; editing rejects other feature/entry pairs. The editor has no registration/type fields. Evidence: `repo:rust/crates/nxtools-core/src/extensions/workflow.rs:55`, `repo:rust/crates/nxtools-core/src/extensions/workflow.rs:98`, `repo:rust/apps/nxtools-desktop/src/main_window/extensions_page/workflow_editor.rs:43`.
- Workflow admission only recognizes Clipboard/action, then requires `selection.item_id` and `selection.text`. Definition has no context schema and TextBinding has no named feature-field reference. Evidence: `repo:rust/crates/nxtools-extensions/src/runtime_workflow.rs:11`, `repo:rust/crates/nxtools-extensions/src/runtime_workflow.rs:133`, `repo:rust/crates/nxtools-extensions/src/workflow.rs:29`, `repo:rust/crates/nxtools-extensions/src/workflow.rs:143`.
- Trial input is a String plus optional Clipboard source ID, not a download request, selected tasks or Quick Launch query. A type selector alone cannot make those runs work. Evidence: `repo:rust/apps/nxtools-desktop/src/main_window/extensions_page/workflow_editor.rs:44`.

## Existing feature contracts

These are current extension-domain contracts, not already implemented no-code nodes.

| Feature / entry | Automatic invocation input | Required result or operation |
| --- | --- | --- |
| Downloads / resolve | Original chain URL, current effective request, stage index | One HTTP(S) URL, optional suggested filename/replacement request context/validity; or not handled. The original engine applies and validates it. |
| Downloads / action | IDs of selected download tasks | Query tasks explicitly; perform supported task operations through the engine. Generic completion text is not a resolver output or a task command. |
| Downloads / created, completed, failed | Task ID, committed status, generation and sequence | Event workflow; task details require a separate query. Events do not carry the private request. |
| Quick Launch / command | Keyword input; scripted result calculation receives the keyword-stripped query and a keyword-mode flag | Prepare candidates, then execute the selected candidate's action. Existing scripted commands can run while typing; this is not an implicit Enter-only effect boundary. |
| Quick Launch / provider | Full query in ordinary search, or stripped query in keyword mode | Publish typed candidates with stable ID/title/subtitle/action. Ordinary participation is separately default-off. |
| Clipboard / action | Selected item ID, content kind, and text/file paths or image dimensions | Use the selected snapshot; preserve original copy/history completion owners. Current no-code runtime supports the text form only. |
| Clipboard / committed | Committed item ID and kind | Read that exact record when content is needed; never substitute the latest history item. |

Download evidence: `repo:rust/apps/nxtools-desktop/src/extensions/download_resolver.rs:195`, `repo:rust/apps/nxtools-desktop/src/main_window/download_page.rs:2164`, `repo:rust/apps/nxtools-desktop/src/extensions/committed_events.rs:178`, `repo:rust/apps/nxtools-desktop/src/extensions/feature_adapters.rs:212`, `repo:rust/crates/nxtools-download/src/lib.rs:182`, `repo:rust/crates/nxtools-download/src/resolution.rs:342`.

Quick Launch evidence: `repo:rust/apps/nxtools-desktop/src/quick_launch/extension_providers.rs:49`, `repo:rust/apps/nxtools-desktop/src/quick_launch/extension_providers.rs:96`, `repo:rust/apps/nxtools-desktop/src/quick_launch/extension_providers.rs:350`, `repo:rust/crates/nxtools-finder/src/extensions.rs:175`, `repo:rust/apps/nxtools-desktop/src/quick_launch.rs:324`.

Clipboard evidence: `repo:rust/apps/nxtools-desktop/src/extensions/manual_actions.rs:193`, `repo:rust/apps/nxtools-desktop/src/clipboard/extension_adapter.rs:113`, `repo:rust/apps/nxtools-desktop/src/extensions/committed_events.rs:246`.

Registration and action legality: `repo:rust/crates/nxtools-extensions/src/lib.rs:256`. Canonical capability order remains `.trellis/tasks/10-25-extensions-capability-expansion/implement.md` P0–P8.

## Approved authoring flow

1. **Choose destination and trigger.** Create starts with 下载 / 速启 / 剪贴板, followed by the actual trigger subtype. The editor header retains the choice in plain language, such as “下载 · 链接解析”. Configure matching sites, keywords or accepted content only where applicable. “启用功能”, ordinary provider participation and automatic-event enablement remain distinct.
2. **Receive a named context.** A visible Start/input section automatically lists the selected entry's fields with type, optionality and examples. Input selectors expose names such as “下载 · 当前链接”, “剪贴板 · 所选文本”, “速启 · 查询文本”. Authors do not create plumbing variables merely to access invocation data. Optional absent fields remain explicit; there is no fabricated source URL or current-item fallback.
3. **Compose relevant operations.** Common text/variable/control nodes stay shared. Feature-specific data reads and effects appear only for compatible triggers, with the compiler/runtime enforcing the same contract. Snapshot fields and active queries are different: “触发时的任务状态” versus “查询任务当前状态”. Result publication during Quick Launch typing must not execute candidate open/copy/program effects.
4. **Define an explicit result.** Download resolution returns a validated link/result; Quick Launch returns candidate title/subtitle/action; Clipboard chooses copy, derived history or another actual supported effect. The last text value is not implicitly treated as all three contracts. Output fields can be used directly by later steps; saving a result as a named mutable variable is optional and can create its typed destination from the picker.
5. **Test the selected entry.** Resolver tests accept a sample request/URL and preview the rewrite without adding a task. Task actions choose real or owned fixture task IDs. Quick Launch tests show the query and candidate/action preview separately, without opening a target while typing. Clipboard tests distinguish selected history, live Clipboard and external selection. Automatic-event tests replay one explicit owned event snapshot, not a live subscription to user data. All use the production entry adapter and real cancellation/effect receipts.

The independent editor remains the workspace. Destination/trigger setup is a short creation decision, not a permanent multi-page wizard for each step. Read-only invocation context, user-defined mutable variables and execution results are visually distinct.

## Information boundaries

- Resolver input request includes URL, requested filename/directory, request context and optional source-page data. Request context and source-page URL are not the same field. Resolver output does not support arbitrary request edits, multiple downloads or submitting another download recursively.
- `downloads.get/list` expose task ID/status/request/resolution. `list_page` additionally exposes downloaded/total bytes. Final output path, failure reason, speed and completion time are not dedicated fields in the current host contract; do not offer them as working context fields without extending their owner.
- Clipboard selection has no source-app/source-URL field in the current extension snapshot. Image metadata is not image-pixel exchange. Preserve the P5 boundary.
- Quick Launch catalog search is not full-source search; P6 remains separate. Ordinary search providers keep their own opt-in, generation/cancellation and result quotas. No hidden execution while browsing, editing or typing.
- Existing script trust, native ownership, checked Core transactions, immutable import snapshots, correlation/privacy and original admission/event/cancellation owners remain. No generic host-method evaluator, new event broker, resident runtime, HTTP or image transport is implied.
- Existing saved Clipboard workflows must keep their registration and bindings on reopen. Changing a destination must not silently reinterpret old Input values or discard incompatible steps/references.

## Observable acceptance

- A new author can identify destination, trigger, available inputs and result without reading help or writing expressions/JSON.
- Save, reopen and actual dispatch preserve the chosen feature/entry and its settings; there is no fallback to Clipboard/action.
- Direct context fields do not require user-defined variables. Only fields actually supplied by that trigger are offered, and query-only information has a separately named read operation.
- Download resolver trial shows the effective input and validated output without task insertion. Task actions/events use their task identity, not a URL or Clipboard record masquerading as one.
- Quick Launch input changes retire the previous generation; returned candidates have real actions, and preparing a candidate cannot launch its action. Trial previews candidates before explicit action execution.
- Clipboard identity/provenance and actual Copy/history receipts survive failure/Stop. Metadata-only inputs cannot be mistaken for image content.
- Incompatible operations/bindings are caught before execution with readable fields, not silently removed or rebound. Cancellation, unsaved-close and independent-window behavior remain intact.

## Approved role coverage

All existing roles are included: Downloads resolve/action/created/completed/failed, Clipboard action/committed, Quick Launch command/provider and Tools action. Automatic events and ordinary-search participation retain separate default-off opt-ins; creation/save/trial never enables subscriptions. [Completion](completion.md) owns execution details and acceptance.

## Quicker reference evidence

The installed Quicker1.45.5 reference is navigable from [the source index](../../../docs/reference-code/quicker.md), [invocation/context contracts](../../../docs/reference-code/quicker-triggers.md), [subprogram authoring/runtime](../../../docs/reference-code/quicker-subprograms.md), [complete registered-node/control inventory](../../../docs/reference-code/quicker-nodes.md), [coverage and live evidence](../../../docs/reference-code/quicker-coverage.md) and [the UX analysis](../../../docs/ui/quicker-workflow-ux-analysis.md). It separates implementation/trigger/context, candidate generation/activation, interface/local state, output/action return/error/stop and body/parent/library save scopes. The catalog records139registry types in12categories,31tools/21implementations and15runtime form-control families; these are static identity/control coverage, not runtime availability or NxTools capability claims.

The study identifies target-unscoped editor reuse and fixed stop-on-failure as concrete NxTools gaps. Destination-specific context/results and entry-specific testing are the primary authoring gap. The authorized Quicker launch observed an existing-instance popup, but High-versus-Medium integrity blocked GUI input; no Quicker action-editor/native acceptance is claimed. The approved completion scope selects the source-backed principles without copying reference implementation or expanding deferred capability phases.

Additional caller evidence: [all event producers](../../../docs/reference-code/quicker-events.md) map15groups/28event keys to actual filter/template dictionaries and provider lifecycle; [secondary entries](../../../docs/reference-code/quicker-secondary-entries.md) trace accepted mouse/gesture/circle/floating/screenshot configuration and HTTP/URI completion, including installed companion/HTTP dependency exports. [Per-node parameter evidence](../../../docs/reference-code/quicker-node-ports.md) retains139rows of direct input/output-key declarations. Reference defects and incomplete native/OS boundaries are recorded as facts/limits, not selected NxTools behavior.
