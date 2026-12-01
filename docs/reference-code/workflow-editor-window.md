# Workflow editor window

## Independent window owners

The workflow builder is a modeless top-level editor, separate from the Extensions catalog. Create/Edit routes through `rust/apps/nxtools-desktop/src/main_window/extensions_page/workflow_host.rs` to `workflow_window.rs`. The window root retains the editor and its run-event subscription; the catalog does not render or own the editor lifetime. Reuse is keyed by package and Handler, never by the most recently opened window. Multiple workflow handlers require explicit selection. Each Create owns a fresh package/draft identity, registered at window creation so the same function can be recalled after saving.

The source-verified product reference is `rust/apps/nxtools-desktop/src/tools/markdown_reader/mod.rs::show_window`: `caption_window_options` -> GPUI `open_window` -> feature entity -> Base `Root`. Its `on_window_should_close` returns false and defers the request to the feature owner. `tools/markdown_reader/material.rs::prepare` joins `ui/material/runtime::when_ready`, then the original owner reveals with `activate_window`; failure retires the hidden window. This is a current NxTools.Next window-host reference, not legacy NxTools workflow-engine evidence.

`ui/components/titlebar.rs::caption_window_options` supplies Client decorations and the official TitleBar options. `controlled_titlebar` uses existing styled caption Buttons and RESIZABLE capabilities for minimize/maximize/close. Window drag/control behavior remains the shared caption and GPUI Windows backend. No C# window factory, custom native loop or framework amendment is introduced.

## Layout and lifecycle

- Default1280×800, minimum1040×640; normal activatable/resizable/minimizable window, with maximize support. The main window's dimensions and module navigation are independent.
- Compact workbench:264-DIP category/search/operation palette (248 below1100), flexible continuous procedure canvas with36-DIP single-line steps, and300-DIP inspector. The inspector keeps a258-DIP variable list above property tabs and fixed Save/Close actions. Each list/form scrolls independently. Variables are always present, not a Sheet or a modal layer.
  `workflow_editor/workbench.rs` composes the original editor entity, stable inputs and original dialogs. Name/description/registration live under 功能属性; finite context metadata and result configuration under 输入与结果. Trial results open in a200-DIP bottom dock; collapse never cancels a trial, Stop remains in the command row, and terminal feedback reopens the dock. Panel/category state is ephemeral and never part of the saved definition or Undo snapshots.
  The adopted [R2 presentation](../../ux-review/workflow-editor-density-44a52ae1-02/native-adoption.json) supersedes the old232-DIP palette/full-height-variable arrangement, without changing ten-role authoring, checked saves, typed defaults/results or execution owners.
- Step and variable parameter Dialogs use this editor's Root, persistent input entities, explicit Save/Cancel and fixed action footers. Closing a parameter draft does not close the editor.
- Opening, reuse, ready/failure and final close diagnostics carry one window correlation ID and fixed state/reason/native code/elapsed data, never names or workflow text.
- Native close, caption Close and editor Close defer to the same editor request. A pending save is retained. Dirty definitions prompt before discard. Running trials require an explicit stop-and-close decision, retain their real terminal/effect receipts and only then continue the dirty/close decision.
- Window destruction drops the original cancellation sender and run subscription. Late results cannot target another window or draft. Reopening after close creates a fresh owner; reopening the same live target preserves its exact draft. Different packages and different Handlers in the same package have distinct owners.
- Material-backed creation is hidden/nonfocused until the existing readiness barrier confirms that window's client/frame/material state. Each ready callback checks its own live handle; opening another editor cannot retire the first window's reveal. Disconnected Debug previews omit the platform, use isolated data and never substitute native acceptance.

## Verification boundary

Production GPUI regressions cover catalog-versus-editor window identity, modeless/resizable options, reuse, three-pane bounds, close/discard/continue, pending trial cancellation and retained terminal ownership. Debug HWND captures verify the standalone presentation in Light/Dark at normal/minimum sizes. Those results do not certify installed/mixed-DPI/native-provider or user visual acceptance.
