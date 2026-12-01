# Execution and authoring evidence

## Initial capability boundary

Before this task, source inspection found no general workflow authoring surface or executor: DeclarativeAction covered Website, Program, Folder, Items and Script; Items was a selectable menu, not sequential execution. The implemented typed text-workflow baseline is recorded in [outcomes](outcomes.md). Named variables, typed output mapping, branches and loops are the requested expansion below.

| Family | Existing capability | Required work for a real block |
| --- | --- | --- |
| Open website/folder/program | Existing declarative actions and native dispatch | Authoring forms and sequencing; program launch is not process completion or output capture |
| Clipboard text input | Explicit Clipboard-history selection/get/query | Bind the selected history item as input; arbitrary foreground selected text is a different, absent capability |
| Copy, derived history, notification | Existing UI/Clipboard adapters and native completion | Typed block binding and real terminal result; notification alone cannot prove a useful result |
| Text processing | Actual Python example operations | Built-in Rust operators for ordinary no-code use; do not require users to finish or generate a script manually |
| Variables, list values, if/else, foreach | No workflow model | Typed values/references, validation and a bounded execution model with explicit failure/cancellation semantics |
| Input/choice while running | Persistent settings fields and UI Dialog components exist | A typed invocation-time interaction, not reuse of settings as an implicit execution API |
| Downloads | Existing commands and original resolver routing | Readable composition and exact reference binding; preserve receipts, provenance and cancellation |
| Generic HTTP | Prepared client and isolated integration target; not in published host catalog or production composition | Complete the existing canonical P4 before presenting an executable HTTP block |
| Generic files, window/keys/process control | Product-native helpers are not published extension methods | Explicit typed native capabilities; no direct exposure of private HWND/process helpers as if already available |
| Progress/blob/storage | Existing v2 source contracts and configured owners | Block bindings; blob handles are not filesystem paths, retained storage is not a workflow variable model |

Method evidence: `repo:rust/crates/nxtools-extensions/src/api.rs#METHODS`, `repo:rust/apps/nxtools-desktop/src/extensions/feature_adapters.rs`, `repo:rust/apps/nxtools-desktop/src/extensions/ui_host.rs`, `repo:rust/apps/nxtools-desktop/src/clipboard/extension_adapter.rs`.

The earlier task ran the ten independent Desktop HTTP-client integration tests successfully. This does not publish `http.request`: the current catalog still omits it and the production extension service does not register the prepared client. Source: `repo:rust/apps/nxtools-desktop/tests/extension_http.rs`, `repo:rust/apps/nxtools-desktop/src/extensions/http_client.rs`; owning status: `.trellis/tasks/10-25-extensions-host-http/checkpoint.md`.

## Download editor findings

- `extensions_settings.rs:238` renders handler choices as package ID / handler ID.
- `extensions_settings.rs:1121` opens an empty route/domain and only lists already-saved hosts.
- `extensions_settings.rs:1252` saved-host select/open and `:1299` typed-host/load expose duplicate authoring paths.
- `extensions_settings.rs:1330` adds candidates with a technical availability note but no source-to-result view or per-step output explanation.
- The existing ordered resolver route is bounded to eight references. Not-handled continues, failure/cycle stops, and clearing the explicit chain preserves the original default/preference behavior. Replacing that with mirror failover would be a separate product behavior change.

Owner evidence: `repo:rust/apps/nxtools-desktop/src/main_window/extensions_settings.rs#render_chain`, `repo:rust/apps/nxtools-desktop/src/extensions/download_resolver.rs#resolve_chain`, `repo:rust/crates/nxtools-extensions/src/resolver_routing.rs`.

## Compatibility and lifecycle

- Built-in declarative actions and scripts have different current authorization contracts. A built-in workflow must not invent an interpreter identity or blindly apply a script-only trust filter. Imported effects and author-created flows need a deliberate policy consistent with existing owners.
- Workflow saves must use the original Core section transaction and package identity, preserving unrelated configuration. Opening/editing a draft cannot enable or run it.
- Cancellation cannot undo an effect already applied. Stop subsequent work and report completed effects truthfully; do not silently replay them.
- Preserve original invocation identity, native completion and actual cleanup ownership. Rust owns workflow state, GPUI renders it, C# owns Windows API effects.
- Define accepted/start, meaningful step transitions and terminal events with shared correlation, elapsed time and native error metadata. Never log step input/output, clipboard contents, URLs, arguments or credentials.
- Ordinary blocks should not require script authorship. An advanced Run Script block is not a substitute for the built-in action library.

## Canonical capability sequence

The existing plan remains P0 — Compatibility and transport foundation; P1 — Validated settings; P2 — Progress and bounded blob transport; P3 — Namespaced persistent storage; P4 — Proxy-aware HTTP; P5 — Clipboard PNG exchange; P6 — Independent full-source search; P7 — Resident W10; P8 — Cross-capability integration and handoff. P4 is the current in-progress capability stage; no later capability becomes available merely by adding it to a palette. Owner: `.trellis/tasks/10-25-extensions-capability-expansion/implement.md`.

## Leading technical slice

The user accepted the recommended built-in Clipboard-history text workflow as the first slice and added explicit context-menu, double-click parameter editing and drag/reorder requirements. It needs typed steps, previous-output binding, a real runner and save/reopen behavior; the [interaction contract](interactions.md) records the concrete editor behavior.

The supplied screenshot supports a structured step editor as a UX candidate. Prefer approved GPUI list/form/disclosure components and original state owners; investigate free-form wiring only if it is the intended interaction, not as decoration or a framework replacement.

## Invocation and persistence integration evidence

- Clipboard action validation currently rejects non-Script actions outside Tools/commands: `repo:rust/crates/nxtools-extensions/src/lib.rs#Manifest`. `available_for`, `start_manual`, runtime admission and UI-host dispatch require enabled/current script trust; adding a `Workflow` enum case alone cannot execute it. Owners: `repo:rust/apps/nxtools-desktop/src/extensions/manual_actions.rs`, `repo:rust/apps/nxtools-desktop/src/extensions.rs`, `repo:rust/apps/nxtools-desktop/src/extensions/service.rs`, `repo:rust/crates/nxtools-extensions/src/runtime.rs`, `repo:rust/apps/nxtools-desktop/src/extensions/ui_host.rs`.
- No-runtime packages reject script trust metadata and code file hashes. The new branch must use current built-in definition admission, not fake interpreter approval. Original script verification remains unchanged.
- Manual effects already own correlation/identity, committed IDs, four pending manual runs, cancellation and terminal projection. Script progress currently comes from `service.runtime.progress`; built-in step publication and draft execution are new integration work. Owner: `repo:rust/apps/nxtools-desktop/src/extensions/manual_runs.rs`.
- Clipboard content is bounded to131072 UTF-8 bytes, non-whitespace and no NUL at the effect seam; native copy has eight pending slots and a15-second deadline. `create_derived` requires an active source, rejects source-identical text and may return an existing updated item ID. Persistence precedes publication. Owners: `repo:rust/apps/nxtools-desktop/src/clipboard/extension_adapter.rs`, `repo:rust/apps/nxtools-desktop/src/clipboard_worker.rs`.
- Product notification types are Progress/Info/Success/Error. `common.notify` currently accepts title/message and produces Info only. Built-in severity can use the existing typed `NotificationCenter` without changing that public method or adding a new manager. Owners: `repo:rust/apps/nxtools-desktop/src/notifications.rs`, `repo:rust/apps/nxtools-desktop/src/extensions/ui_host.rs`.
- `import_extension_preview_checked` compares identity under the Core lock, but creation/replacement installs disabled and resets settings. `save_extension_settings` edits values, not definitions. Ordinary workflow editing therefore needs a narrow Core save operation, preserving state rather than disguising editing as import. Owners: `repo:rust/crates/nxtools-core/src/extensions.rs`, `repo:rust/crates/nxtools-extensions/src/registry.rs`.
- Original serialized manifest identity already covers no-runtime action data. No extra fingerprint/ledger is required. The [design](design.md) resolves these integration choices and the [plan](implement.md) assigns their regression seams.

## Variable and node expansion

The user supplied reference screenshots of workflow-level variable definitions and per-step output-to-variable mapping, then selected all three requested node families: text processing, text acquisition and flow control. The expansion includes real variable definitions/types/defaults/editing, variable-bound inputs, mapped step outputs, ordinary text composition/extraction/URL transforms, text sources, conditional branches and cancellable bounded loops. These are execution-model and authoring changes, not additional palette labels.

The screenshot's output fields distinguish success, content, URL-encoded content, source URL and error message. Each output must come from the owning operation; unavailable source metadata must not be invented. Variable names are presentation, while stable identities preserve bindings across renaming and step movement. The existing Script trust, runtime queue/cleanup, checked save and native effect owners remain.

Legacy text acquisition source gap: read-only `D:\Code\NxTools\Services\FloatingPlaceholderEngine.cs:174` implements CaptureSelectedText as read previous text -> clear Clipboard -> send Ctrl+C -> sleep120ms -> read text -> restore only a nonempty previous text. `D:\Code\NxTools\Views\MainWindow.axaml.cs:2589` calls Expand. This is not a lossless Clipboard-preservation contract; current target focus/caller lifecycle must be traced before adopting a selected-text node. No reference code or real Clipboard operation was executed.

Current source has PlatformCommand::ReadClipboardText and `repo:csharp/NxTools.PlatformHost/Windows/ClipboardTextReader.cs`; workflow exposure and current target/selection ownership require integration review. Existing clipboard.get/query methods read history rather than arbitrary foreground selected text.

## Quicker authoring reference

Installed Quicker1.45.5.0 was inspected through dnSpy static exports of Quicker.exe/Public/Common and an expanded main export for hidden generated bodies. [The reference index](../../../docs/reference-code/quicker.md) links editor lifecycle, palette/procedure, input/output forms, variables, information acquisition, save/history/backup and real run/debug/partial-run boundaries. [Invocation contracts](../../../docs/reference-code/quicker-triggers.md) separate trigger, InputParam, supplied ExtraData, active queries and entry-level returns. [Subprograms](../../../docs/reference-code/quicker-subprograms.md) cover definition ownership, interfaces, navigation/save/cancel, copies/conversions and runtime/API scopes/results. [The node/control catalog](../../../docs/reference-code/quicker-nodes.md) records all139static registry types in12categories,31parameter tools/21implementations and15runtime form-control families.

The primary design conclusion is context-first authoring, not palette expansion: destination/trigger, supplied fields, compatible operations, explicit business result and entry-specific trial must form one actual contract. Current target-unscoped editor reuse and stop-on-failure blocking recovery are source-backed product gaps. [Context authoring](context-authoring.md) retains the unresolved trigger-scope decision and no-implementation status for that expansion.

[Coverage and desktop evidence](../../../docs/reference-code/quicker-coverage.md) distinguish static findings from live acceptance. Authorized startup observed an existing-instance popup; High-versus-Medium integrity blocked GUI input. No Quicker action or exported code was executed, no existing action was saved and no user AppData/configuration was inspected. Reference presence does not approve new NxTools runtime capabilities.
