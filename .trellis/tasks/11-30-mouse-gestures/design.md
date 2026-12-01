# Mouse gestures design

## Boundary and ownership
- **Core (`rust/crates/nxtools-core/src/mouse_gestures.rs`)**: Durable settings, normalization, validation, default presets, and locked section persistence.
- **Protocol (`rust/crates/nxtools-protocol/src/mouse_gestures.rs`)**: Typed `PlatformCommand::MouseGestures` (`Configure`, `ExecuteAction`) and `PlatformEvent::MouseGesture` (`Started`, `Updated`, `Committed`, `Cancelled`, `HookHealth`).
- **PlatformHost (`csharp/NxTools.PlatformHost/Windows/MouseGestures/`)**:
  - `MouseGestureStateMachine`: pure deterministic state machine (`Idle` / `Pending` / `Active`) with DPI-scaled thresholds, 4-direction dominance filter, trailing-right-up suppression after active cancel, and synthetic-click marker passthrough.
  - `MouseGestureHookMonitor`: dedicated blocking hook thread (`WH_MOUSE_LL` + `WH_KEYBOARD_LL` for `VK_ESCAPE` cancel) installed only when enabled and unpaused. Process exclusion and fullscreen checks run synchronously in-process with zero IPC wait.
  - `MouseGestureActionExecutor`: detached executor for keyboard chords (`SendInput`) and window operations (`ToggleMaximize`, `Minimize`, `Close`, `ToggleTopmost`) targeting the captured non-overlay HWND.
  - `MouseGestureSession`: pipe-session owner that disposes the hook monitor cleanly on disconnect.
- **Desktop (`rust/apps/nxtools-desktop/src/tools/mouse_gestures/`)**:
  - `application.rs`: syncs configuration, maintains runtime pause/recording flags, deduplicates `Committed` sessions, routes builtin/open/native actions, and owns the passive HUD surface lifecycle.
  - `recognizer.rs`: pure Rust 4-direction polyline recognizer for the settings dialog's right-drag recorder pad.
  - `hud.rs`: retained hidden/non-activating/topmost compact pill window displaying direction arrows and matched action name.
  - `management.rs` + `main_window/tools_page/mouse_gestures_settings.rs`: Other Tools card and official GPUI Kit settings window (`TabBar`, `ListItem`, `Switch`, `Dialog`, `Form`/`Field`, `Input`, `ToggleGroup`, `Select`, `Tag`, `Alert`), reusing `WindowPickerOverlay` + `ProcessWindowPick` for one-click exclusion picking.

## Diagnostics
Every configure, gesture lifecycle transition (`started`/`committed`/`cancelled`), hook health change, and native action execution carries one correlation/session ID with elapsed time and native error codes. Pointer move frames and sensitive window text/clipboard payloads are never logged.
