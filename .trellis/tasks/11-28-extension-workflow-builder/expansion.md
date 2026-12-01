# Variables and executable node expansion

Status: implemented and verified by compiled/domain/GPUI/injected-native tests and inspected Debug previews; physical native and user acceptance remain separate. See [outcomes](outcomes.md). This extends the initial workflow slice without changing the capability-plan P0–P8 order.

## Variables and compatibility

A definition owns up to64 variables with stable UUID, unique nonblank display name and a typed default. Types are Text, Boolean, Number (i64) and TextList. Names are presentation; bindings and output destinations use IDs. Text/list values share the128KiB UTF-8 budget, with at most1024 list items. Defaults initialize each run independently. Variable edits, order and deletion participate in the existing32-edit undo history. Deleting or changing the type of a referenced variable is rejected rather than silently rebinding.

Definition `variables` and step `outputs` are additive default-empty fields omitted from serialization when empty. Existing literal/input/step bindings retain their wire representation. A TextBinding::Variable points only to Text. Structured typed outputs map to compatible variables; each output field and destination occurs at most once in a step. Results retain final typed variables only for the active editor result, never diagnostic text. Copying steps preserves variable IDs and remaps every internal step binding, including secondary bindings; missing cross-definition variables remain explicit errors.

## Executable actions

Retain the nine existing actions and add:

- Concat: two text bindings plus a literal separator.
- Split: literal nonempty separator -> TextList `items` and numeric `count`.
- Join: TextList variable plus literal separator -> text.
- Find: first literal nonempty match -> matched text or empty text, Boolean `found`, Unicode scalar `index` (-1 if absent).
- Extract: first text between literal nonempty start/end delimiters -> text and Boolean `found`; absent delimiters produce empty text/false.
- UrlEncode / UrlDecode: UTF-8 URI component encoding (unreserved ASCII unchanged, space becomes %20); decode rejects invalid percent escapes or invalid UTF-8, with no form-style plus conversion.
- GetText: explicit InputHistory, CurrentClipboard or ForegroundSelection source. InputHistory is the immutable invocation history text; no latest-item substitution.
- SetVariable: assign a literal typed value to an existing same-type variable.
- If: text Equals / NotEquals / Contains / IsEmpty condition with literal comparison.
- IfVariable: typed variable equality against a same-type literal, including Boolean success flags.
- Else / EndIf; Repeat(count1–100) / EndRepeat. These are structured paired markers, not arbitrary jumps. Nesting is at most8 and a run executes at most4096 visited steps. Zero-work cycles cannot run forever. Compiler rejects missing/mismatched/disabled structural markers; disabled ordinary body steps remain supported.

All ordinary successful steps expose Boolean `success` and Text `error_message`; text-producing actions expose `content`. GetText also exposes `url_encoded_content` and `source_url`. Source URL is empty when the source provides none; it is not inferred from content. Split exposes `items`/`count`, Find exposes `found`/`index`, Extract exposes `found`. On terminal operation failure, success=false and a fixed payload-free error code can be mapped before stopping; content variables retain their prior values. Cancellation never changes failure into success. Executed branches and loop bodies use the same variables/effects/cancellation owner. Earlier step-output reads fail if their producer was not executed; authors can use initialized variables for conditional data flow.

## Native sources

Current Clipboard reuses ReadClipboardText and its bounded native reader. Foreground selection uses a captured external root/focus HWND and process identity, with a new read-only UIA TextPattern command. No clipboard mutation, Ctrl+C fallback, activation or global hook is permitted. Unsupported providers, unavailable targets, empty selection, native failure, busy and timeout are distinct. Per-run cancellation retires read results while native occupancy remains held until actual return. Editor tests without an eligible external target return unavailable; they do not read the editor itself.

## Presentation and lifecycle

The builder uses an independent modeless, resizable/maximizable window, default1280×800 and minimum1040×640. Its232-DIP searchable palette, flexible procedure/results and300-DIP variable pane are visible together; all lists scroll independently. Component0.10.0 ListItem rows show variable name/type/default summary. Search and Medium32 New Variable sit above the list; selection exposes Edit/Delete/Sort with official PopupMenu up/down commands. Form/Field + Dialog edit names/defaults with explicit Save/Cancel; Select owns typed destinations/sources and Textarea multiline defaults. No synthetic image variable type or custom ordinary controls. The window Root owns the editor and run subscription independently of the catalog. Native/caption/editor Close share deferred unsaved/stop/terminal handling. Parameter forms restore their persistent procedure or variable-input focus. Main outlined actions use Toolbar.content. See [window reference](../../../docs/reference-code/workflow-editor-window.md).

## Verification

Domain regressions detect type mismatches, renamed bindings, invalid structures, skipped producer reads, loop limits/cancellation, Unicode and URL errors, output mapping on success/failure, fresh defaults and legacy wire/hash drift. Production GPUI regressions cover variable Save/Cancel/undo and actual output mapping. Native tests use owned providers or injected read seams; no user Clipboard or reference program is executed. Existing saved/draft admission, Core checked saves, publication retirement and effect receipts remain authoritative.

## Typed entry completion

The compiler/runtime supports all ten existing roles: Clipboard action/committed; Downloads resolve/action/created/completed/failed; Quick Launch command/provider; Tools action. Registration stays in Manifest Handler. The25 finite context fields describe identity/type/optionality/source/read time; direct context and named step-output bindings do not require intermediate variables or arbitrary JSON paths.

The32 operation kinds retain the original24 and add ReadClipboard, ReadDownload, DownloadOperation, Open, Program, BindVariable, IfValue and JoinValues. Role-aware compilation excludes click effects and active queries from resolver/provider calculation. The18 finite output fields describe only results actually supplied by each operation.

Action, NotHandled, Resolve and Candidates are distinct business results. Candidate declarations do not execute while typing, calculating, browsing or previewing. Explicit Stop/Continue defaults preserve old serialization: Continue keeps the failed step, fixed error and native receipts, and reports CompletedWithFailures. Cancellation cannot continue. Every run and loop iteration retires previous producer values.

The exact-Handler checked transaction preserves sibling registrations, settings, enablement, aliases and data identity. Events and ordinary providers remain separately opt-in/default-off. Built-in admission does not require fabricated Script trust; Script approval is unchanged. Contextual trials and all real dispatch paths retain original capacity, causality, deduplication, query generation, native ACK and cleanup owners.
