# Selection dot floating toolbar (Phase 1)

## Goal

Add `滑动小点` under `其他工具` as a standalone, non-activating text-selection quick bar. When the user selects text with the pointer in an eligible Windows application, a compact dot appears at the bottom-right of the caret/selection endpoint; hovering the dot expands a 4-direction screen-aware toolbar (left/right horizontally or up/down vertically) that classifies the selected text and surfaces typed smart actions alongside browser search, copy, and Quick Launch search.

## Background and Existing Boundaries

- **Other Tools workspace:** `rust/apps/nxtools-desktop/src/main_window/tools_page.rs:27-70,810-931` hosts `272×132` tool cards with independent enable Switch + `配置…` button opening a keyed `feature_settings_window`.
- **Tool lifecycle and IPC:** Standalone tools register in `rust/apps/nxtools-desktop/src/main.rs:426-445,643-654` and `rust/apps/nxtools-desktop/src/platform_events.rs:145-148`, persist under dedicated sections in `rust/crates/nxtools-core/src/lib.rs`, and communicate over `rust/crates/nxtools-protocol/src/lib.rs` and `csharp/NxTools.PlatformHost/Protocol/PlatformPipeClient.cs:32-36`.
- **Native hooks, exclusions, and window picker:** `csharp/NxTools.PlatformHost/Windows/MouseGestures/MouseGestureHookMonitor.cs:10-75` owns the non-blocking `WH_MOUSE_LL` pattern; `QuickLaunchSummonGate.cs:70-90` owns fullscreen detection; `ProcessWindowPickCoordinator.cs` owns interactive app-blacklist picking.
- **Native UIA and clipboard pause:** `csharp/NxTools.PlatformHost/Windows/SelectedTextReader.cs:12-132` and `NativeUiAutomation.cs:118-250,560-593` implement native COM `CUIAutomation8` `TextPattern` reading with `IsPassword` skip and bounded timeouts; `ClipboardCapturePause.cs:6-41` owns sequence-guarded capture suspension; `rust/apps/nxtools-desktop/src/clipboard.rs:1390` (`note_panel_copied`) and `tools/link_panel.rs:119-121` suppress Link Detector clipboard echoes.
- **Passive non-activating surface:** `rust/apps/nxtools-desktop/src/clipboard/link_placement.rs:6-155`, `tools/link_panel.rs:129-136`, and `vendor/gpui-pre-windows-0315/src/events.rs` (`WM_MOUSEACTIVATE` -> `MA_NOACTIVATE`) establish the single reused hidden-create -> `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | HWND_TOPMOST` -> native device-pixel `SetWindowBounds` -> `SW_SHOWNA` lifecycle and hover-leave reconciliation.
- **Reusable product owners:**
  - `rust/apps/nxtools-desktop/src/tools/link_detector.rs:8-250` (source-aware URL/bare-domain/local-path/`%ENV%`/bounded-UNC detection).
  - `rust/apps/nxtools-desktop/src/tools/currency.rs:1-120` (offline/cached money parsing and conversion).
  - `rust/apps/nxtools-desktop/src/downloads/floating_assistant.rs:51-82` (`DownloadApplication::open_floating_download`) and `DownloadApplication::admits_link_download` (New Download confirmation intake).
  - `rust/apps/nxtools-desktop/src/quick_launch/floating_assistant.rs:4-50` (`QuickLaunchApplication::show_floating_search`, Quick Launch prefill).
  - `csharp/NxTools.PlatformHost/Windows/WindowsPlatformAdapter.cs:1029` (`OpenShellTarget`, typed `Open` and `SelectInExplorer`).
- **External recognition reference:** `C:\Users\Administrator\Documents\EVER智识_20261223_131854.qka` (`智能识别` rules, cloud-drive passcode patterns, search engine dictionary).
- **UI component authority:** GPUI Kit 0.12.0 / default `gpui-pre` 0.3.15 (`docs/reference-code/gpui-kit-0120.md`, `.trellis/spec/shared/ui-component-selection.md`).

## Requirements

- **R1 — Standalone entry and settings persistence:**
  - Disabled by default. Registered under `其他工具` as `滑动小点` (`tool-selection-dot`) with tile Switch and `配置…` button opening a keyed settings window.
  - Persist under `AppConfig.selection_dot` via locked section update without overwriting unrelated sections.
  - Configurable settings:
    - Trigger & behavior: master switch, drag-selection trigger (default on), double/triple-click selection trigger (default on), dot auto-hide dwell (`2–15 s`, default `4 s`), fullscreen auto-suppression (default on), `Ctrl+C` clipboard fallback toggle (default on), process blacklist with existing window picker.
    - Layout & appearance: expansion direction preference (`自动（横向优先）` default, `自动（竖向优先）`, `固定横向`, `固定竖向`) and toolbar button style (`图标 + 文字` default, `仅图标`).
    - Toolbar actions: visibility and ordering for persistent actions (`搜索`、`复制`、`快找`) plus smart-action toggle (`智能打开`、`下载`、`即时结果`).
    - Search engines: built-in presets (`必应`、`百度`、`Google`、`GitHub`、`知乎`、`B站`), selectable default engine, CRUD for custom `%s` URL templates, and browser opening target (`系统默认浏览器` default or custom browser executable path).
    - Smart recognition categories: per-category toggles matching R4 defaults.

- **R2 — Selection detection, two-tier text capture, and bottom-right caret anchoring:**
  - Detect pointer drag selection (`WM_LBUTTONDOWN` -> movement beyond drag threshold -> `WM_LBUTTONUP`) and optional double/triple-click selection inside a dedicated zero-blocking `WH_MOUSE_LL` monitor installed only while enabled.
  - Exclude own processes (`NxTools.exe` / `PlatformHost`), fullscreen apps (`QuickLaunchSummonGate`), password controls (`IsPassword`), non-client drags (caption/border/scrollbar via `WM_NCHITTEST`), and blacklisted processes.
  - Read non-empty selected text without stealing focus from the foreground application:
    1. **Primary (non-intrusive UIA):** Native COM `CUIAutomation8` `TextPattern` querying `FocusedElement()` and pointer-target fallback with bounded timeout and strict COM cleanup.
    2. **Fallback (toggleable safe `Ctrl+C`, default enabled):** Triggered only when UIA returns `selection_unsupported` (never on confirmed empty selection or password control). Permanently disabled for terminal processes (`windowsterminal`, `cmd`, `powershell`, `pwsh`, `conhost`, `mintty`, `alacritty`, `wezterm-gui`, `kitty`). Suspends clipboard monitoring via `ClipboardCapturePause`, snapshots existing clipboard text/common data and sequence number, sends `Ctrl+C`, waits up to `150 ms` for sequence increment, reads selected text, restores the snapshot, and resumes capture without emitting clipboard-history items or Link Detector popups.
  - Resolve dot anchor in priority order: (1) last bounding rectangle `(Right, Bottom)` of the UIA selection range, (2) Win32 `GetGUIThreadInfo().rcCaret` converted to screen `(Right, Bottom)`, (3) pointer release `(X, Y)`. Apply a small bottom-right offset (`+6, +4` DIP) so the dot does not obscure text or pointer.

- **R3 — Non-activating dot and 4-direction adaptive toolbar:**
  - Reuse a single hidden passive GPUI window (`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | HWND_TOPMOST`); never steal foreground focus on show, hover, expansion, or action clicks.
  - Start in compact dot state (`20×20` DIP). Hovering the dot for a brief anti-brush delay (`70 ms`) expands into the action toolbar; expanding keeps the dot-side edge anchored near the pointer so the surface never jumps away from the cursor.
  - Default button style is **icon + short label** in both horizontal and vertical layouts (with inline result pills such as `= 42.5` or `≈ ¥145` always displaying their value); switching to **icon-only** renders compact icon buttons with official Kit `Tooltip` labels while retaining inline result pill text.
  - Rust computes final logical geometry and device-pixel bounds clamped to the active monitor's `work_area` and DPI from `CursorMonitorSnapshot`:
    - Horizontal preference expands right by default and flips left when `anchor_x + width > work_area.right`, clamping Y into `work_area`.
    - Vertical preference expands down by default and flips up when `anchor_y + height > work_area.bottom`, clamping X into `work_area`.
    - Auto modes flip along the primary axis first and fall back to the cross axis if neither primary direction fits within `work_area`.
  - Dismiss cleanly on dot idle timeout, pointer leave grace (`300 ms`, reconciled via `is_window_hovered()` + client coordinates), outside pointer press, wheel scroll, key press, foreground change, disable, disconnect, or superseding selection. Honor system `reduced_motion`.

- **R4 — Shared Rust smart text recognition engine:**
  - Run bounded, offline, generation-scoped classification off the GPUI thread (reusing/extracting `link_detector` and `currency`):
    - **Default-enabled categories** (evaluated in priority order):
      1. Cloud-drive share link + optional passcode (`百度网盘`、`阿里云盘`、`夸克网盘`、`蓝奏云`、`微云`、`天翼云`、`移动云盘/和彩云`、`迅雷云盘`). Baidu appends `?pwd=<code>`; other providers open URL and copy extracted passcode with a brief notification.
      2. Download-protocol URIs (`magnet:?`, `ed2k://`, `ftp://`, `thunder://`).
      3. Local file / directory paths: drive paths, `%ENV%` expanded paths, bounded-timeout UNC paths, and percent-decoded `file:///` URIs (distinguishing existing file vs directory).
      4. Web URLs and known-TLD bare domains (via shared `link_detector`).
      5. Bilibili `BV` / `av` IDs (`https://www.bilibili.com/video/<id>`).
      6. Academic DOI (`^10\.\d{3,5}/\S+` -> `https://doi.org/<doi>`), evaluated before arithmetic so numeric DOIs are never misclassified as math.
      7. Windows Registry paths (`^(计算机\\)?(HKEY_.*|HKCR|HKCU|HKLM|HKU|HKCC)\\.+`).
      8. IPv4 addresses with optional port (`http://<ip[:port]>`).
      9. Email addresses (`mailto:<email>`).
      10. Safe arithmetic expressions (`+ - * / × ÷ () （）`, optional trailing `=`, rounded cleanly to up to 6 significant fractional digits with trailing zeros trimmed).
      11. Currency amounts via existing `tools/currency.rs` catalog and active rate snapshot.
      12. Color literals (HEX `#RGB`/`#RRGGBB`/`#RRGGBBAA`, `rgb(...)`) and Unix timestamps (10-digit seconds / 13-digit milliseconds in valid range `1970..=2100`).
    - **Opt-in categories (default disabled to avoid false positives):**
      - Courier tracking numbers (`https://www.kuaidi100.com/?nu=<id>`).
      - QQ numbers (`5–11` digits, explicitly excluding 11-digit PRC mobile numbers `^1[3-9]\d{9}$` -> `tencent://message/?uin=<id>&Site=&Menu=yes`).
      - Whitelisted safe system commands / URIs (`ms-settings:...`, `calc`, `notepad`, `mspaint`, `taskmgr`, `control`, `wt`, `cmd`, `powershell`). Never execute arbitrary selected text via `ShellExecute`.

- **R5 — Contextual and persistent toolbar actions:**
  - **Contextual leading actions** (shown only when matched):
    - Typed Smart Open with dynamic icon + concise Chinese label (`打开网页`、`打开网盘`、`打开文件夹`、`定位文件`、`打开 B站`、`打开 DOI`、`定位注册表`、`发送邮件`、`打开 QQ`、`查快递`、`运行命令`). When multiple URLs/paths are detected in one selection, show count (e.g. `打开网页 (3)`) and allow picking any target or opening primary.
    - Download (`下载`): shown for `DownloadApplication::admits_link_download` URLs and download-protocol URIs; hides the toolbar first and defers to `DownloadApplication::open_floating_download` (confirmation dialog, never silent start).
    - Inline result pill for arithmetic (`= <val>`), currency (`≈ <val>`), color (swatch + converted HEX/RGB), or timestamp (formatted local datetime): clicking copies the computed result with echo suppression and shows a brief confirmation.
  - **Persistent actions** (visibility and order configurable):
    - Browser Search (`搜索`): left-click encodes selected text into the default search engine `%s` URL and opens via configured browser; when multiple engines are configured, a compact engine switcher opens the configured engine list without activating the toolbar.
    - Copy (`复制`): writes selected text to clipboard via existing owner and calls `note_panel_copied` so Link Detector does not pop up redundantly.
    - Quick Launch Search (`快找`): hides toolbar and defers to `QuickLaunchApplication::show_floating_search` using the active monitor snapshot.
  - Every action closes/hides the toolbar before deferred cross-entity dispatch and never synchronously updates another leased GPUI entity inside a view callback.

- **R6 — Diagnostics and privacy:**
  - Carry one `correlation_id` across C# hook trigger -> text capture -> IPC event -> Rust recognition -> passive window presentation -> action execution.
  - Log accepted/start, capture source (`uia` / `clipboard_fallback`), recognition kind counts, expansion direction, elapsed time, terminal action status, and native error codes.
  - Never log selected text, URLs, paths, passcodes, clipboard contents, or per-pointer-move frames.

## Acceptance Criteria

| Criterion | Requirement | Observable outcome |
| --- | --- | --- |
| **AC1** | R1 | `滑动小点` card renders in `其他工具` disabled by default; toggling and editing settings persists only `AppConfig.selection_dot`, validates `%s` templates and process names, and preserves all 7 existing tool cards. |
| **AC2** | R2 | Drag/double-click selection reads via UIA first and falls back to paused-clipboard `Ctrl+C` (with snapshot/restore and zero clipboard-history/Link-Detector echo) only on `selection_unsupported` when enabled; terminal processes never receive synthetic `Ctrl+C`; anchor priority (`UIA rect -> caret -> cursor`) and all exclusions (own process, fullscreen, password, non-client, blacklist) hold in unit/native fixture tests. |
| **AC3** | R3 | Single reused passive window transitions `Hidden -> Dot -> Expanded -> Hidden` with `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | HWND_TOPMOST` and zero focus theft; default icon+label and opt-in icon-only modes render official GPUI Kit 0.12.0 controls; 4-direction placement flips right↔left, down↔up, and cross-axis across monitor edges and 100/125/150% DPI while keeping the dot edge anchored to the pointer. |
| **AC4** | R4 | Shared Rust recognizer tests pass for all 12 default + 3 opt-in categories, precedence boundaries (cloud drive > URL, DOI > arithmetic, mobile excluded from QQ), UNC probe timeout cap, `file:///` percent decoding, and rejection of arbitrary unwhitelisted commands. |
| **AC5** | R5 | Smart Open routes each type to its proper Shell/browser/Explorer/regedit owner; cloud-drive non-Baidu links copy passcode with notice; Download opens New Download confirmation without silent start; Copy suppresses Link Detector echo; Browser Search encodes query into `%s` template and supports multi-engine switching; Quick Launch prefill populates the existing popup. |
| **AC6** | R6 | Structured lifecycle logs correlate across C#/IPC/Rust by `correlation_id` and contain zero selected-text, URL, path, or passcode payloads. |

## Out of Scope (Phase 2)

- User-defined custom regex recognition rules (`名称 | 正则 | 模板`).
- Multi-engine combo search groups (launching multiple engines in parallel).
- Mounting `nxtools-extensions` text workflows directly onto the selection toolbar.
- Inline paste-back editing after arithmetic evaluation (appending `=result` directly into the source editor).
- Browser extension DOM injection for auto-filling non-Baidu cloud-drive passcodes.
