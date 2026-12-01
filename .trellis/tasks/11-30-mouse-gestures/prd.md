# Mouse gestures under Other Tools

## Goal
Add `鼠标手势` under `其他工具` as a standalone right-button gesture tool that binds 4-direction polyline strokes directly to simple actions (keyboard shortcuts, window operations, built-in NxTools surfaces, or opening files/URLs) without introducing a workflow engine or action panel.

## Requirements
- **R1 — Standalone entry and defaults:** Disabled by default; enabled and configured under `其他工具 → 鼠标手势` using official GPUI Kit controls. Ships with editable/deletable preset bindings and reset-to-defaults.
- **R2 — Short right-click preservation and jitter immunity:** A short right click below the configured movement threshold preserves the native right-click context menu. Small accidental pointer movement does not trigger a gesture.
- **R3 — Execute once on release:** Previewing or matching a gesture shows a passive non-activating hint pill only and never executes early. Releasing the right button hides the hint first and executes the matched binding at most once; unmatched gestures cancel silently.
- **R4 — Cancel, pause, and application avoidance:** Escape, left/middle click, focus/lock loss, pause, disable, or disconnect cancels an active gesture without a stray context menu or delayed execution. Fullscreen applications auto-pause by default; excluded processes pass right-button input straight through inside the native hook without interception.
- **R5 — Direct action ownership:** Reuse existing owners (`SendInput` shortcuts and window operations in C# PlatformHost, `ShellOpenTarget`, existing Clipboard/Quick Launch/MainWindow owners in Rust). Never target the gesture HUD overlay itself.

## Acceptance criteria
| Criterion | Requirement | Observable outcome |
| --- | --- | --- |
| **AC1** | R1 | Settings persist under `AppConfig.mouse_gestures` without overwriting unrelated sections; invalid patterns, duplicate patterns, and invalid shortcuts/processes are rejected. |
| **AC2** | R2 | Below-threshold press/release replays one synthetic right-click marked so the hook passes it through without recursion; excluded processes and fullscreen apps never swallow `WM_RBUTTONDOWN`. |
| **AC3** | R3 | Threshold crossing enters Active, emits transitions only on pattern change, hides HUD before release dispatch, deduplicates by session ID, and ignores unmatched strokes. |
| **AC4** | R4 | Escape/left-click/pause/disable cancels cleanly and suppresses a trailing `WM_RBUTTONUP` after an active cancel; runtime pause is non-persistent. |
| **AC5** | R5 | Shortcuts and window ops target the original captured HWND; builtin actions summon Clipboard, Quick Launch, or MainWindow; OpenTarget reuses `ShellOpenTarget`. |
