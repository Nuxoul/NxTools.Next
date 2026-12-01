# Mouse Gestures Verification Record

Date: 2026-12-01  
Release packaged: Sequence `132` (`6dc55429-41b6-469f-afe2-0053991f5c2e`)

## Executed Automated Verification

| Layer | Command / Target | Result |
| --- | --- | --- |
| Rust Core | `cargo test -p nxtools-core --test mouse_gestures -- --test-threads=1` | `2 passed; 0 failed` |
| Rust Protocol | `cargo test -p nxtools-protocol mouse_gestures -- --test-threads=1` | `2 passed; 0 failed` |
| C# PlatformHost | `dotnet run --project csharp/NxTools.PlatformHost.Tests/NxTools.PlatformHost.Tests.csproj -- "mouse gesture"` | `selected=5 run=5 pass=5 skip=0 fail=0` |
| Rust Desktop (Mouse Gestures) | `cargo test -p nxtools-desktop --bin nxtools-desktop mouse_gestures -- --test-threads=1` | `9 passed; 0 failed` |
| Rust Desktop (Layout / Main Window) | `cargo test -p nxtools-desktop --bin nxtools-desktop rem_tests -- --test-threads=1` | `84 passed; 0 failed` |
| Rust Desktop (Desktop Management) | `cargo test -p nxtools-desktop --bin nxtools-desktop desktop_management -- --test-threads=1` | `83 passed; 0 failed` |
| Strict Clippy | `cargo clippy -p nxtools-core -p nxtools-protocol -p nxtools-desktop --bin nxtools-desktop --tests -- -D warnings` | `0 warnings; 0 errors` |
| Version & Architecture Gates | `product-version.tests.py` (5), `spec-contracts.py` (132 docs), `desktop-material-backgrounds.py`, `gpui-release-contracts.py`, `markdown-editor-contracts.py`, `gpui-component-catalog.py`, `git diff --check` | All PASS |
| Release 132 Packaging | `scripts/package-local.ps1 -SkipVerification` + independent RSA3072-PSS/SHA256 & 109-member/installer SHA256 verification | Signed `6dc55429-41b6-469f-afe2-0053991f5c2e`, `NxTools.Next-setup-0.7.5.exe` (`42,433,618` bytes), SHA256 `2B45BD63574B1A663693E05F7FAC14858DB418D506E9D185E58D57680F194E56` |

## Covered Behavioral Contracts

- **Short-click passthrough & jitter safety**: Sub-threshold right-button down/up never triggers gesture recognition and replays one marked synthetic click (`SyntheticClickMarker = 0x4E58_4D47`) so native context menus remain intact.
- **Single-fire commit & HUD safety**: `Started` / `Updated` show or update the passive non-activating topmost HUD without executing actions; `Committed` hides the HUD before dispatching and deduplicates repeated commits by `session_id`; unmatched patterns cancel silently without risky drag replay.
- **Cancellation & exclusion passthrough**: Escape / left-button / middle-button cancellation suppresses the trailing `WM_RBUTTONUP`; excluded process names (normalized, case-insensitive, optional `.exe`), fullscreen apps, runtime pause, and dialog recording mode pass right-button input directly through the hook without interception.
- **Settings UI & recording**: Official GPUI Kit 0.10.0 `TabBar`, `ListItem`, `Switch`, `Dialog`, `Form`, `Input`, `ToggleGroup`, `Button`, `Tag`, `Alert`, `Empty` inside the `Other Tools -> 鼠标手势` card and `620×540` resizable settings window; interactive right-drag pad pauses global hook via `recording=true`, rejects duplicate patterns inside the dialog, and restores `recording=false` on close.

## Quicker-Inspired UI / UX / Live Trail Refactor (Release 133)

Release packaged: Sequence `133` (`b1791c38-779a-4d9b-9e6d-62f1e6d62381`)  
Reference inspected: local `Quicker 1.45.5.0` (`GestureWindow.xaml` / `GestureVisualHost.cs`, `GesturesManagePage.xaml` / `ExeGesturesSettingsControl.xaml`, `AddGestureWindow.xaml`, `GestureActionEditWindow.xaml` / `QuickActionEditor.xaml`, `GesturesSettingPage.xaml`, `PresetGestures.cs`), recorded in `docs/reference-code/quicker-secondary-entries.md`.

| Layer | Command / Target | Result |
| --- | --- | --- |
| C# PlatformHost | `dotnet run --project csharp/NxTools.PlatformHost.Tests/NxTools.PlatformHost.Tests.csproj -- "mouse gesture"` | `selected=5 run=5 pass=5 skip=0 fail=0` |
| Rust Core | `cargo test -p nxtools-core --test mouse_gestures -- --test-threads=1` | `3 passed; 0 failed` |
| Rust Protocol | `cargo test -p nxtools-protocol mouse_gestures -- --test-threads=1` | `2 passed; 0 failed` |
| Rust Desktop (Mouse Gestures) | `cargo test -p nxtools-desktop --bin nxtools-desktop mouse_gestures -- --test-threads=1` | `10 passed; 0 failed` |
| Strict Clippy | `cargo clippy -p nxtools-core -p nxtools-protocol -p nxtools-desktop --bin nxtools-desktop --tests -- -D warnings` | `0 warnings; 0 errors` |
| Architecture & Hygiene | `product-version.tests.py` (5), `spec-contracts.py` (132 docs), `desktop-material-backgrounds.py`, `gpui-release-contracts.py`, `git diff --check` | All PASS |
| Release 133 Packaging | `scripts/package-local.ps1 -SkipVerification` + independent RSA3072-PSS/SHA256 & 109-member/installer SHA256 verification (`.diagnostics/packaging/20261201-051622-66876b22/`) | Signed `b1791c38-779a-4d9b-9e6d-62f1e6d62381`, `NxTools.Next-setup-0.7.5.exe` (`42,517,162` bytes), SHA256 `105335AE1B83AF7E334676A19EB8DB8C3C48AE086096F7EC0856E4742E71D861` |

### Added Behavioral Contracts

- **Full-monitor click-through trail overlay**: `MouseGestureCommand::PrepareOverlay` / `HideOverlay` applies `WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` across the active monitor working area; `HudView` paints live coalesced stroke trails with matched/unmatched color switch (primary blue vs muted gray) and supports cursor-follow or fixed bottom-center translucent hint placement; `Committed` hides the overlay before single-fire dispatch.
- **Trigger button & start-window activation**: Hook monitor and state machine support Right (default), Middle, X1, and X2 triggers with matching synthetic short-click passthrough and optional `activate_start_window` focus transfer before dispatching actions.
- **Per-app scene profiles (`AppGestureProfile`)**: Two-pane management UI (`全局默认` + per-app sidebar with manual entry and `点选窗口` picker), per-app full disable switch syncing `excluded_processes` directly into the native hook, and per-app gesture override / disable / inherit-from-global resolution.
- **Visual vector arrow-polyline cards & Quicker-style Add/Edit dialog**: `136×146` `ListItem` grid cards with `58×58` normalized arrow-polyline thumbnails (`preview.rs` offsets reversing legs for readability); Add/Edit dialog provides 18 visual preset tiles, a left-drag live stroke drawing pad (avoiding right-click conflicts), and real `on_key_down` live shortcut capture + quick shortcut chips.

## Post-133 Reliability, Blacklist, Layout & Freeform Custom Gestures (Release 134)

Release packaged: Sequence `134` (`bd765351-5040-4c07-9b2b-8af14517ff40`)

| Layer | Command / Target | Result |
| --- | --- | --- |
| C# PlatformHost | `dotnet run --project csharp/NxTools.PlatformHost.Tests/NxTools.PlatformHost.Tests.csproj -- "mouse gesture"` | `selected=5 run=5 pass=5 skip=0 fail=0` |
| Rust Core | `cargo test -p nxtools-core --test mouse_gestures -- --test-threads=1` | `5 passed; 0 failed` |
| Rust Protocol | `cargo test -p nxtools-protocol mouse_gestures -- --test-threads=1` | `2 passed; 0 failed` |
| Rust Desktop (Mouse Gestures) | `cargo test -p nxtools-desktop --bin nxtools-desktop mouse_gestures -- --test-threads=1` | `12 passed; 0 failed` |
| Strict Clippy | `cargo clippy -p nxtools-core -p nxtools-protocol -p nxtools-desktop --bin nxtools-desktop --tests -- -D warnings` | `0 warnings; 0 errors` |
| Architecture & Hygiene | `product-version.tests.py` (5), `spec-contracts.py` (132 docs), `desktop-material-backgrounds.py`, `gpui-release-contracts.py`, `git diff --check` | All PASS |
| Release 134 Packaging | `scripts/package-local.ps1 -SkipVerification` + independent RSA3072-PSS/SHA256 & 109-member/installer SHA256 verification (`.diagnostics/packaging/20261201-100205-c77e45fe/`) | Signed `bd765351-5040-4c07-9b2b-8af14517ff40`, `NxTools.Next-setup-0.7.5.exe` (`42,568,235` bytes), SHA256 `54726C4B9D2B69C81E654CB8549E728EE9839DB567060612E3C7A1520792D7CA` |

### Added Polish & User-Reported Fixes

- **Per-card switch when inheriting Global**: Each app scene card carries an inline `Switch` (plus inline `Undo` on overrides). Toggling an inherited global gesture OFF creates an app suppression override (`已屏蔽`); toggling an unmodified suppressed gesture back ON cleans up the redundant override and returns directly to `继承`.
- **Dedicated Blacklist tab (`黑名单`)**: Added 3-tab structure (`手势管理` / `黑名单` / `手势设置`) synced 1:1 with `app_profiles` / `excluded_processes` and the native hook, with process input (`Enter` supported), `点选窗口加入`, quick-add conflict chips, and 1-click removal.
- **App header clipping fix**: Restructured `mouse-gestures-app-header-bar` into a 2-row flex layout (`flex_1().min_w_0()` title + `flex_shrink_0()` disable switch on row 1, full-width wrapping description on row 2), widened cards to `152×154` with `.min_w_0()` guards, compacted the Add/Edit dialog to fit cleanly inside `580px` height (with `800×620` default settings window), and added explicit viewport-bounds regression assertions at both `780px` and `640px`.
- **Freeform custom single-stroke gestures**: Added 32-point arc-length resampled `[i16; 2]` templates (`0..=1000`), orientation-sensitive RMS Euclidean matcher (`DEFAULT_CUSTOM_MATCH_THRESHOLD = 0.72`), 8 freeform presets (`↗↘↙↖ V Z C O`), diagonal-capable `Pending -> Active` hook transition, automatic `track_trail=true` when custom strokes exist, vector `binding_preview_canvas`, and dual-mode (`四方向折线` / `自由自定义图形`) left-drag recording in the Add/Edit dialog.
- **Hook & live overlay hardening**: Added modifier-key passthrough (`Ctrl`/`Shift`/`Alt`/`Win`), real `ScanCode` (`MapVirtualKeyW`) + 11 OEM punctuation keys + `PrintScreen`/`Pause`, GPUI `"back"` -> `BrowserBack` capture, mixed-DPI overlay scaling fix, `pending_hud` first-gesture retention, contrast halo, customizable valid/invalid stroke colors, and up to 4 prefix continuation hints inside the HUD pill.

## Limitations & Open Manual Acceptance

- Full workspace test suites were not re-run during Release 134 (`-SkipVerification` used; pre-existing unmodified `examples/win10_corner_lab/` fails workspace `cargo fmt --check`).
- Local installation / upgrade was not executed.
- Physical native `WH_MOUSE_LL` / `WH_KEYBOARD_LL` behavior across live browsers with built-in right-button gestures, CAD/3D software right-drag viewports, exclusive/borderless fullscreen games, live full-monitor transparent click-through trail rendering across multi-DPI monitor layouts, and user visual inspection remain open for real-machine acceptance.
