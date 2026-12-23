# Selection dot floating toolbar (Phase 1) — Implementation Plan

## Ordered Checklist

1. **Core configuration & validation (`nxtools-core`)**
   - Add `rust/crates/nxtools-core/src/selection_dot.rs` (`SelectionDotSettings`, `SelectionDotDirection`, `SelectionDotButtonStyle`, `SelectionDotActionKind`, `SelectionDotActionItem`, `SelectionDotBrowserMode`, `SearchEngineEntry`, `SmartRecognitionToggles`, default presets, normalization, validation).
   - Wire `selection_dot` into `AppConfig`, `AppConfig::normalize`, `AppConfig::save`, and `AppConfig::update_selection_dot_settings` in `rust/crates/nxtools-core/src/lib.rs`.
   - Add unit tests: defaults (`enabled == false`, `clipboard_fallback_enabled == true`, `IconAndLabel`, `AutoHorizontal`), URL template `%s` validation, custom browser path validation, excluded-process normalization, backward-compatible deserialization, and locked section save isolation.

2. **Wire protocol (`nxtools-protocol`)**
   - Add `rust/crates/nxtools-protocol/src/selection_dot.rs` (`SelectionDotCommand`, `SelectionDotConfigureCommand`, `SelectionDotSurfaceCommand`, `SelectionDotHideCommand`, `SelectionDotOpenRegistryCommand`, `SelectionDotOpenBrowserCommand`, `SelectionDotEvent`, `SelectionCapturedEvent`, `SelectionCaptureSource`, `SelectionAnchorSource`, `SelectionDismissReason`).
   - Wire `PlatformCommand::SelectionDot` and `PlatformEvent::SelectionDot` in `rust/crates/nxtools-protocol/src/lib.rs`.
   - Add wire roundtrip, `deny_unknown_fields`, payload budget, and invalid-range rejection tests.

3. **PlatformHost native hook, capture & window adapter (`NxTools.PlatformHost`)**
   - Extend `csharp/NxTools.PlatformHost/Windows/NativeUiAutomation.cs`:
     - Add `ElementFromPoint(int x, int y)` and `TextPattern.ReadSelectionWithBounds(int maxLen, Action checkpoint)` using `IUIAutomationTextRange::GetBoundingRectangles` (slot 10) with strict `SafeArrayDestroy` / COM release.
   - Add `csharp/NxTools.PlatformHost/Windows/SelectionDot/`:
     - `SelectionDotContract.cs` (strict JSON parser + event envelope builder).
     - `SelectionDotTextCapture.cs` (two-tier capture: UIA `FocusedElement`/`ElementFromHandle`/`ElementFromPoint` + toggleable safe `Ctrl+C` fallback with `ClipboardCapturePause` isolation, snapshot/restore, and hard-coded terminal exclusion list; anchor resolution `UIA rect -> GetGUIThreadInfo rcCaret -> cursor`).
     - `SelectionDotHookMonitor.cs` (dedicated zero-blocking `WH_MOUSE_LL` drag + double/triple-click detector, non-client `WM_NCHITTEST` guard, on-demand dismiss listener only while dot/toolbar active).
     - `SelectionDotNativeActions.cs` (`OpenRegistryPath` via `LastKey` + `regedit`, `OpenBrowserUrl` default/custom exe).
     - `SelectionDotSession.cs` (per-pipe session lifecycle, detached command dispatch, clean stop/dispose).
   - Add `csharp/NxTools.PlatformHost/Windows/WindowsPlatformAdapter.SelectionDot.cs` (`PrepareSelectionDotWindow` with `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | HWND_TOPMOST` and client-inset compensation; `HideSelectionDotWindow`).
   - Wire into `PlatformCapabilities.cs` (`selection_dot_v1`), `PlatformCommandSequenceDispatcher.cs` (`DetachedCommands`), and `PlatformPipeClient.cs`.
   - Add C# safe fixture tests (`TestEffects`, zero live hook/clipboard/registry mutation) in `NxTools.PlatformHost.Tests` covering:
     - Contract parse/reject, drag & double-click state machine, non-client/own-process/fullscreen/blacklist suppression.
     - Two-tier capture: UIA hit skips fallback; UIA empty/password skips fallback; UIA unsupported runs paused-clipboard `Ctrl+C` and restores snapshot; terminal process blocks fallback.
     - Anchor fallback order (`UIA rect -> caret -> cursor`).
     - Registry path normalization & validation; browser URL scheme validation.

4. **Shared smart recognition engine & Desktop runtime (`nxtools-desktop`)**
   - Add `rust/apps/nxtools-desktop/src/tools/text_intelligence.rs` reusing `tools/link_detector.rs` and `tools/currency.rs`:
     - Implement all 12 default + 3 opt-in categories, precedence rules, safe recursive-descent arithmetic evaluator, cloud-drive passcode extractor, `file:///` percent decoder, color/timestamp converters, and whitelisted safe commands.
     - Add thorough unit tests (including precedence edge cases: cloud drive > URL, DOI > arithmetic, mobile excluded from QQ, UNC timeout cap, arbitrary command rejection).
   - Add `rust/apps/nxtools-desktop/src/tools/selection_dot/`:
     - `placement.rs`: pure 4-direction adaptive bounds calculator (`AutoHorizontal`, `AutoVertical`, `HorizontalOnly`, `VerticalOnly`, right↔left / down↔up / cross-axis fallback, multi-monitor negative-origin & 100/125/150% DPI scaling, dot-side anchor preservation). Add red-first placement tests!
     - `application.rs`: global `SelectionDotApplication` entity managing settings save, PlatformHost configure/reconnect resync, background recognition worker with generation retirement, single reused passive window lifecycle (`Hidden -> Dot -> Expanded -> Hidden`), hover/idle/dismiss timers, correlated diagnostics, and deferred cross-entity dispatch to `ClipboardApplication` (`note_panel_copied` + write), `DownloadApplication` (`open_floating_download`), `QuickLaunchApplication` (`show_floating_search`), `PlatformBridge` (`OpenShellTarget`, `OpenBrowserUrl`, `OpenRegistryPath`), and `ProcessWindowPickCoordinator`.
     - `mod.rs`: global registry & platform event routing.
   - Register in `rust/apps/nxtools-desktop/src/tools/mod.rs`, `src/main.rs`, and `src/platform_events.rs`.

5. **Desktop UI: passive dot/toolbar view, Other Tools card, and settings window (`nxtools-desktop`)**
   - Add `rust/apps/nxtools-desktop/src/tools/selection_dot/view.rs`:
     - Collapsed dot view (`20×20` in `24×24` passive surface, `70 ms` hover expand trigger).
     - Expanded toolbar view (horizontal & vertical layouts, `IconAndLabel` default + `IconOnly` with `Tooltip`, dynamic Smart Open button + multi-target expandable list, Download button, inline result pill with copy feedback, Search button + multi-engine switcher list, Copy, Quick Launch).
     - Hover-leave reconciliation matching `LinkPanelView::panel_hovered` (no frame loop).
   - Add `rust/apps/nxtools-desktop/src/tools/selection_dot/settings_view.rs` and `src/main_window/tools_page/selection_dot_settings.rs`:
     - Official GPUI Kit 0.12.0 `feature_settings_window` + `TabBar` (`常规` / `工具栏` / `搜索引擎` / `智能识别`) + `Form`/`Field` + `Switch` + `Select` + `NumberInput` + `Input` + `Button` + `ListItem` + `Alert` + `Tooltip`.
     - Reuse existing process window picker (`ProcessWindowPickCoordinator` + `WindowPickerOverlay`) for blacklist additions.
   - Add tool icon asset `rust/apps/nxtools-desktop/assets/icons/tools/selection-dot.png` (or verified fallback) and register 8th card in `tools_page.rs` (`card_count = 8`) + `selection_dot_tool_focus` in `main_window.rs`.
   - Add GPUI production tests:
     - Card switch toggle vs `配置…` non-bubbling, settings validation/persistence, deferred updates (no entity re-entry).
     - Passive dot -> hover expand -> action click (close-before-deferred-dispatch) -> dismiss lifecycle; both `IconAndLabel` and `IconOnly` modes; horizontal & vertical layouts; Light/Dark themes.

6. **Verification & architecture gates**
   - Always set workstation Cargo memory environment variables before any Cargo command:
     `$env:CARGO_BUILD_JOBS="1"; $env:CARGO_INCREMENTAL="0"; $env:RUSTFLAGS="-C codegen-units=256"`
   - Rust checks:
     - `cargo test -p nxtools-core selection_dot`
     - `cargo test -p nxtools-protocol selection_dot`
     - `cargo test -p nxtools-desktop selection_dot`
     - `cargo test -p nxtools-desktop text_intelligence`
     - `cargo test -p nxtools-desktop tools_page`
     - `cargo clippy -p nxtools-core -p nxtools-protocol -p nxtools-desktop --all-targets -- -D warnings`
     - `cargo fmt --all -- --check`
   - C# checks:
     - `dotnet build csharp/NxTools.PlatformHost/NxTools.PlatformHost.csproj --no-restore`
     - `dotnet run --project csharp/NxTools.PlatformHost.Tests/NxTools.PlatformHost.Tests.csproj --no-restore -- --fixtures`
   - Source/architecture gates:
     - `python tests/architecture/gpui-component-catalog.py`
     - `python tests/architecture/gpui-release-contracts.py`
     - `python tests/architecture/markdown-editor-contracts.py`
     - `python tests/architecture/spec-contracts.py`
   - Report source checks, compiled tests, isolated visual verification, and live Windows multi-app/DPI/user acceptance separately.

## Risky Files & Rollback Points

- `csharp/NxTools.PlatformHost/Windows/NativeUiAutomation.cs`: shared with OneCommander and `SelectedTextReader` — keep existing vtable slots and COM cleanup invariants untouched; add only additive `ElementFromPoint` and `ReadSelectionWithBounds` helpers with strict `SafeArrayDestroy`.
- `csharp/NxTools.PlatformHost/Windows/ClipboardCapturePause.cs` & `WindowsPlatformAdapter.EventWindow.cs`: shared with clipboard history and Link Detector — coordinate fallback pause through the existing `ClipboardCapturePause` owner without altering normal capture semantics.
- `csharp/NxTools.PlatformHost/Protocol/PlatformPipeClient.cs`: shared IPC session loop — keep `selection_dot` in `DetachedCommands` and dispose `SelectionDotSession` cleanly on disconnect.
- `rust/apps/nxtools-desktop/src/tools/link_detector.rs`: shared with Link Detector — expose read-only helpers/types without altering Link Detector's existing conservative capture behavior or budgets.
- `rust/apps/nxtools-desktop/src/main_window/tools_page.rs`: update `card_count` and focus list carefully without regressing existing 7 tool cards and layout tests.
