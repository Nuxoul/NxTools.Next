# Native workflow workbench

Status: implemented and verified. The user's textual adoption binds [R2 review](../../../ux-review/workflow-editor-density-44a52ae1-02/review.json) and its three changes: workbench-shell, single-line-steps, variable-list. [Decision](../../../ux-review/workflow-editor-density-44a52ae1-02/native-adoption.json). This presentation belongs to sections2 and5 of the original task; section names/order and Extensions P0–P8 are unchanged.

## Layout

The independent modeless editor remains1280×800 by default and1040×640 minimum. Its compact command row sits above a264-DIP category/search/operation palette (248 below1100), elastic continuous canvas and300-DIP inspector. Steps are36-DIP single-line rows with16px names/14px summaries. The inspector keeps a258-DIP variable list above real properties. Name/description/registration summaries are under 功能属性; finite context and business-result configuration under 输入与结果. Registration uses the fixed TabBar suffix; Save/Close stay in the fixed footer.

Variable rows show name/type, with full typed defaults in the original edit Dialog. Filtering, new/edit/delete/order and reference guards remain. The palette filters the32 finite operations by the actual role. Multi-selection, step clipboard, real GPUI drag/keyboard reorder, Undo, parameter Save/Cancel and textbox-native shortcuts retain their original owners.

Actual trial results use a200-DIP dock below the canvas. Opening an empty dock does not create a trial. Collapsing changes only presentation, never cancellation/subscription ownership. Stop stays in the top command row, and terminal results/rejections reopen the dock. Accepted/applied receipts and failures remain truthful.

## Owners and components

`workflow_editor.rs` retains the entity, draft, stable inputs, dirty/history, checked save and close owner. `workflow_editor/workbench.rs` composes existing view modules without a second property or run controller. Category/tab/dock state is ephemeral and never enters Handler persistence or Undo snapshots. `workflow_window.rs` retains keyed window reuse, Root, material readiness and deferred native/caption close.

Locked Kit/Base/Component/Assets0.10.0/defaultpre0.3.12. Official ListItem hosts compact rows with original selection/context/drag callbacks. Small styled Buttons select categories, and the existing InputState owns search. Properties use Form/Field, Input/Textarea, Small underline TabBar/Tab, vertical one-column DescriptionList/Tag and the original registration/result Dialogs. Run/Save/Stop/Close remain Medium32 outlined Buttons through Toolbar.content; Undo/Redo retain quiet Toolbar child adaptation. Layout divs arrange these controls without repainting substitutes.

All ten roles, exact package/hash/Handler transactions, Script trust, default-off providers/subscriptions, typed bindings/results, admission, causality/deduplication, query generation/native ACK and Stop/terminal close boundaries are unchanged. No model/compiler/runtime/Core/IPC/native API/framework changes belong to this layout replacement. Other Tools remains paused.

## Verification

- Current workflow suite:77 passed,0 failed,0 ignored. Compact9-step/6-variable geometry, readable minimum context, registration Cancel, panel-only snapshots and collapsed-trial cancellation are covered alongside the original editing/window/runtime regressions.
- Complete current Desktop suite:2411 passed,0 failed,4 explicit native fixtures ignored. Fresh owned Archive worker, independent TAR/stream samples and native create-result/repair-progress exports were used; both exports passed.
- Strict Desktop product/test Clippy (`-D warnings`), scoped format, spec/component catalog/release, pinned Markdown and preview-isolation source gates passed. One bounded view review found no concrete supported-use regression.
- New Debug built. Actual production-render HWND captures were inspected in [Dark default](evidence/native-r2-dark-default.png), [Dark minimum](evidence/native-r2-dark-minimum.png), [Light default](evidence/native-r2-light-default.png) and [Light minimum](evidence/native-r2-light-minimum.png).
- Actual isolated pointer interaction opened/cancelled registration and step parameters, switched input/result properties, opened an honest empty result dock, saved9 steps/6 variables with the exact Handler and package disabled/no extension opt-ins, then cleanly closed the HWND. Minimum-window dirty close prompted and discarded only its scratch draft. [Saved state](evidence/native-r2-saved.png), [input/results](evidence/native-r2-io-and-dock.png), [dirty close](evidence/native-r2-dirty-close.png).

Every Cargo command used CARGO_BUILD_JOBS=1, CARGO_INCREMENTAL=0 and RUSTFLAGS=-C codegen-units=256. Preview configuration/history/assets were isolated, with no PlatformHost/indexer/runtime connection; all owned preview processes were cleaned up. No commit, Release package, installation, service, installed-state/trust or real user Clipboard change was performed.

## Remaining acceptance

Physical keyboard/drag, mixed-DPI, IME/accessibility, real external providers, the ignored native fixtures, installed-version and user visual acceptance remain separate. The current driver exposes control names but no actionable AX indices for these GPUI windows. Compiled GPUI pointer/key/drag/focus and cancellation/close regressions passed; screenshots and source checks do not certify physical or user acceptance. Global Desktop all-target strict Clippy remains outside this product/test result because of the existing win10_corner_lab example lints.
