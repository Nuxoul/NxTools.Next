# Selection dot floating toolbar (Phase 1) — Technical Design

## 1. Architecture and Ownership Boundaries

| Layer | Files | Responsibility |
| --- | --- | --- |
| **Core (`nxtools-core`)** | `rust/crates/nxtools-core/src/selection_dot.rs`, `src/lib.rs` | Durable `SelectionDotSettings`, direction/style/action/recognition enums, preset search engines, validation & normalization, and locked section persistence `AppConfig::update_selection_dot_settings`. |
| **Protocol (`nxtools-protocol`)** | `rust/crates/nxtools-protocol/src/selection_dot.rs`, `src/lib.rs` | Typed `PlatformCommand::SelectionDot(SelectionDotCommand)` and `PlatformEvent::SelectionDot(SelectionDotEvent)` with `#[serde(deny_unknown_fields)]`, bounded budgets, and capability `selection_dot_v1`. |
| **PlatformHost (C#)** | `csharp/NxTools.PlatformHost/Windows/SelectionDot/*`, `Windows/NativeUiAutomation.cs`, `Windows/WindowsPlatformAdapter.SelectionDot.cs`, `Protocol/PlatformPipeClient.cs`, `Protocol/PlatformCommandSequenceDispatcher.cs`, `Protocol/PlatformCapabilities.cs` | Dedicated non-blocking `WH_MOUSE_LL` drag/double-click monitor, UIA `FocusedElement`/`GetBoundingRectangles` + caret anchor + safe `Ctrl+C` clipboard fallback (reusing `ClipboardCapturePause` + terminal hard-exclusion), passive `WS_EX_NOACTIVATE` window bounds/reveal/hide, `regedit` `LastKey` opener, custom browser launcher, and correlated diagnostics. |
| **Shared Recognition (`nxtools-desktop`)** | `rust/apps/nxtools-desktop/src/tools/link_detector.rs`, `src/tools/text_intelligence.rs` | Shared offline bounded recognizer reusing `link_detector` and `currency`: cloud drives + passcodes, URLs, local paths/`file:///`, download URIs, IPv4, BV/AV, DOI, registry, email, arithmetic evaluator, currency, color, timestamp, and opt-in courier/QQ/safe-command whitelist. |
| **Desktop Runtime (`nxtools-desktop`)** | `rust/apps/nxtools-desktop/src/tools/selection_dot/{mod,placement,application}.rs`, `src/main.rs`, `src/platform_events.rs` | Global `SelectionDotApplication` entity: settings persistence, PlatformHost sync/reconnect, background recognition worker with generation retirement, single reused passive window controller (`Hidden -> Dot -> Expanded -> Hidden`), 4-direction adaptive bounds math, deferred action routing (Shell/Browser/Download/Copy/QuickLaunch/Registry), and window-picker integration. |
| **Desktop UI (`nxtools-desktop`, GPUI Kit 0.12.0)** | `rust/apps/nxtools-desktop/src/tools/selection_dot/{view,settings_view}.rs`, `src/main_window/tools_page/selection_dot_settings.rs`, `src/main_window/tools_page.rs`, `src/main_window.rs`, `assets/icons/tools/selection-dot.png` | Passive GPUI dot & expanded toolbar view (icon+label default / icon-only option + engine switcher + multi-target picker), `其他工具` 8th tool card, and dedicated keyed settings window. |

---

## 2. Core Data Model (`nxtools-core/src/selection_dot.rs`)

### Enums and Settings Struct (all `#[serde(default)]`)

- `SelectionDotDirection`:
  - `AutoHorizontal` (default — `自动（横向优先）`)
  - `AutoVertical` (`自动（竖向优先）`)
  - `HorizontalOnly` (`固定横向`)
  - `VerticalOnly` (`固定竖向`)
- `SelectionDotButtonStyle`:
  - `IconAndLabel` (default — `图标 + 文字`)
  - `IconOnly` (`仅图标`)
- `SelectionDotActionKind`: `Search`, `Copy`, `QuickLaunch` (ordered `Vec<SelectionDotActionItem { kind, enabled }>`).
- `SelectionDotBrowserMode`: `SystemDefault` (default) | `CustomExecutable { path: String }`.
- `SearchEngineEntry { id: String, name: String, url_template: String, enabled: bool }`:
  - Built-in presets:
    1. `bing`: `必应` — `https://cn.bing.com/search?q=%s` (default)
    2. `baidu`: `百度` — `https://www.baidu.com/s?wd=%s`
    3. `google`: `Google` — `https://www.google.com/search?q=%s`
    4. `github`: `GitHub` — `https://github.com/search?q=%s`
    5. `zhihu`: `知乎` — `https://www.zhihu.com/search?type=content&q=%s`
    6. `bilibili`: `B站` — `https://search.bilibili.com/all?keyword=%s`
- `SmartRecognitionToggles`:
  - Default `true`: `cloud_drive`, `web_url`, `local_path`, `download_uri`, `ipv4`, `bilibili_id`, `doi`, `registry_path`, `email`, `arithmetic`, `currency`, `color`, `timestamp`.
  - Default `false`: `courier`, `qq_number`, `safe_commands`.
- `SelectionDotSettings`:
  - `enabled: bool` (default `false`)
  - `trigger_on_drag: bool` (default `true`)
  - `trigger_on_double_click: bool` (default `true`)
  - `clipboard_fallback_enabled: bool` (default `true`)
  - `suppress_in_fullscreen: bool` (default `true`)
  - `dot_auto_hide_seconds: u8` (`2..=15`, default `4`)
  - `direction: SelectionDotDirection` (default `AutoHorizontal`)
  - `button_style: SelectionDotButtonStyle` (default `IconAndLabel`)
  - `show_smart_actions: bool` (default `true`)
  - `show_download_action: bool` (default `true`)
  - `show_inline_results: bool` (default `true`)
  - `persistent_actions: Vec<SelectionDotActionItem>` (default `[Search, Copy, QuickLaunch]` all enabled)
  - `default_search_engine_id: String` (default `"bing"`)
  - `search_engines: Vec<SearchEngineEntry>` (max 32 entries)
  - `browser_mode: SelectionDotBrowserMode` (default `SystemDefault`)
  - `recognition: SmartRecognitionToggles`
  - `excluded_processes: Vec<String>` (max 256, normalized via `normalize_excluded_process`)

### Validation Rules
- `dot_auto_hide_seconds` in `2..=15`.
- Every `SearchEngineEntry` must have non-empty trimmed `name` (≤ 32 chars), non-empty `url_template` starting with `http://` or `https://`, containing `%s`, and free of control characters; at least one engine must exist, and `default_search_engine_id` must normalize to an existing enabled engine (falling back to the first enabled engine).
- `CustomExecutable { path }` must be a non-empty absolute `.exe` path without control characters.
- `excluded_processes` normalized lowercase without `.exe` suffix and rejected if containing invalid filename/control characters.

---

## 3. Wire Protocol (`nxtools-protocol/src/selection_dot.rs`)

- Capability: `PlatformCapabilities.SelectionDot = "selection_dot_v1"`.
- Listed in `PlatformCommandSequenceDispatcher.DetachedCommands` as `"selection_dot"` so hook/capture/window commands never block clipboard/quick-launch/archive commands.
- `SelectionDotCommand` (`#[serde(tag = "action", rename_all = "snake_case")]`, `deny_unknown_fields`):
  - `Configure(SelectionDotConfigureCommand)`: `enabled`, `trigger_on_drag`, `trigger_on_double_click`, `clipboard_fallback_enabled`, `suppress_in_fullscreen`, `excluded_processes`, `dot_window_handle` (optional active passive HWND so hook ignores clicks inside our own toolbar).
  - `PrepareSurface(SelectionDotSurfaceCommand)`: `window_handle`, `x`, `y`, `width`, `height`, `visible`, `generation` — applies `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | HWND_TOPMOST` (without `WS_EX_TRANSPARENT` since the dot/toolbar must receive hover & clicks!), sets client-inset-compensated device-pixel bounds, and shows with `SW_SHOWNA` when `visible == true`.
  - `HideSurface(SelectionDotHideCommand)`: `window_handle`, `generation` — hides with `SWP_HIDEWINDOW | SWP_NOACTIVATE`.
  - `OpenRegistryPath(SelectionDotOpenRegistryCommand)`: `path` — validates registry prefix, writes `HKCU\Software\Microsoft\Windows\CurrentVersion\Applets\Regedit\LastKey`, launches `regedit.exe`.
  - `OpenBrowserUrl(SelectionDotOpenBrowserCommand)`: `url`, `custom_browser_path: Option<String>` — validates `http://` or `https://` scheme; launches default shell or custom browser exe with URL argument.
- `SelectionDotEvent` (`#[serde(tag = "kind", rename_all = "snake_case")]`):
  - `SelectionCaptured(SelectionCapturedEvent)`:
    - `session_id: Uuid`, `correlation_id: Uuid`, `captured_at_unix_ms: i64`
    - `text: String` (UTF-8 bounded to ≤ 64 KiB)
    - `capture_source: SelectionCaptureSource` (`Uia` | `ClipboardFallback`)
    - `anchor_x: i32`, `anchor_y: i32` (screen device pixels of resolved caret/selection bottom-right)
    - `anchor_source: SelectionAnchorSource` (`UiaSelectionRect` | `CaretRect` | `CursorRelease`)
    - `cursor_monitor: Option<CursorMonitorSnapshot>`
    - `source_window_handle: i64`, `source_focus_window_handle: i64`, `source_process_id: u32`, `source_process_name: String`
  - `DismissRequested { reason: SelectionDismissReason }` (`OutsidePointer` | `Wheel` | `KeyPress` | `ForegroundChanged` | `NewSelectionStarted`) — emitted only while a dot/toolbar surface is active (`dot_window_handle != 0` and armed), never during idle typing or scrolling.
  - `HookHealthChanged { active: bool, error: Option<String>, native_error_code: Option<i32> }`.

---

## 4. PlatformHost Native Engine (C#)

Under `csharp/NxTools.PlatformHost/Windows/SelectionDot/`:

1. **`SelectionDotHookMonitor.cs`**
   - Dedicated `WH_MOUSE_LL` thread installed **only while `enabled == true`**.
   - **Zero blocking inside hook callback**: never calls UIA, Shell, `OpenProcess`, or IPC inside `LowLevelHookProc`; reuses an off-hook refreshed pointer/process context cache (same pattern as `MouseGestureHookMonitor.cs`).
   - Tracks two gestures:
     - **Drag selection**: `WM_LBUTTONDOWN` records start `(x, y)` and tick -> `WM_LBUTTONUP` checks Euclidean distance `>= 8 px` (scaled by DPI) and elapsed `< 15 s`.
     - **Double/triple-click selection**: `WM_LBUTTONUP` within `GetDoubleClickTime()` and `SM_CXDOUBLECLK`/`SM_CYDOUBLECLK` radius of the previous click.
   - Ignores events whose target HWND belongs to `desktopProcessId`, `Environment.ProcessId`, or the active `dot_window_handle`.
   - When `surfaceActive == true`, mouse-down outside `dot_window_handle`, `WM_MOUSEWHEEL` outside `dot_window_handle`, and an on-demand `WH_KEYBOARD_LL` key-down emit one coalesced `DismissRequested` event and disarm immediately; **zero keyboard hook exists when the dot is hidden**.
   - Passes candidate capture triggers to a single-slot bounded background worker channel (`DropOldest`, capacity 1) so rapid re-selections cancel stale work automatically.

2. **`SelectionDotTextCapture.cs` + `NativeUiAutomation.cs` extension**
   - Off-hook worker verifies:
     1. Foreground window is valid, not own process, not fullscreen (`QuickLaunchSummonGate`), not in `excluded_processes`.
     2. Start point was not non-client chrome (`WM_NCHITTEST` rejecting `HTCAPTION`, `HTVSCROLL`, `HTHSCROLL`, resize borders `HTLEFT..HTBOTTOMRIGHT`, `HTMINBUTTON..HTCLOSE`).
   - **Stage 1 — UIA (`NativeUiAutomation.cs`)**:
     - Runs on a bounded single-slot MTA worker with `400 ms` total budget (`SetTimeouts(350, disableAutoSetFocus: true)`).
     - Resolves candidate element in order: `automation.FocusedElement()` (checking `ProcessId == targetPid` and `!IsPassword`) -> `automation.ElementFromHandle(focusHwnd)` -> `automation.ElementFromPoint(mouseUpX, mouseUpY)`.
     - Calls `TextPattern().ReadSelectionWithBounds(MaximumTextLength, checkpoint)`:
       - Reads selection text (`IUIAutomationTextRange::GetText`, slot 12) AND bounding rectangles (`IUIAutomationTextRange::GetBoundingRectangles`, slot 10 — `SAFEARRAY` of `double` quads `[left, top, width, height]`).
       - Uses the last non-empty rect's `(left + width, top + height)` as `UiaSelectionRect` anchor!
     - Distinguishes:
       - `Success(text, rect?)` -> done, zero clipboard touch.
       - `Empty` or `Password` -> abort cleanly (do NOT run `Ctrl+C` fallback).
       - `Unsupported` / `TimedOut` -> proceed to Stage 2 only if `clipboard_fallback_enabled` is true.
   - **Stage 2 — Safe `Ctrl+C` Fallback**:
     - Checks hard-coded terminal exclusion set (`windowsterminal`, `cmd`, `powershell`, `pwsh`, `conhost`, `mintty`, `alacritty`, `wezterm-gui`, `kitty`, `tabby`, `hyper`, `putty`, `xshell`, `securecrt`): if matched, abort quietly.
     - Runs on dedicated STA clipboard helper:
       1. Verifies foreground HWND still matches `targetWindow` and no modifier keys (`Ctrl`/`Alt`/`Shift`/`Win`) are stuck down.
       2. Calls `WindowsPlatformAdapter` internal capture-pause guard (`ClipboardCapturePause`) to suppress clipboard-history & Link Detector events across the probe window.
       3. Snapshots `GetClipboardSequenceNumber()` and preserves existing standard clipboard payloads (`CF_UNICODETEXT`, `CF_HDROP`, or `CF_DIB` up to 8 MiB budget).
       4. Synthesizes `Ctrl+C` via `SendInput` (tagged with extra info) and polls `GetClipboardSequenceNumber()` every `10 ms` up to `150 ms`.
       5. If sequence changed, reads `CF_UNICODETEXT` (bounded ≤ 64 KiB).
       6. Restores snapshot inside `finally` (if sequence changed during probe), records post-restore sequence number as `ClipboardCapturePause` resume baseline so neither the synthetic copy nor the restore triggers a capture event!
   - **Anchor fallback**: if UIA did not supply a selection rectangle, query `GetGUIThreadInfo(targetThreadId)` -> if `rcCaret` is non-empty and `hwndCaret != 0`, `ClientToScreen(hwndCaret, (rcCaret.Right, rcCaret.Bottom))` (`CaretRect`); otherwise use `(mouseUpX, mouseUpY)` (`CursorRelease`).

3. **`WindowsPlatformAdapter.SelectionDot.cs` & `RegistryOpener.cs`**
   - `PrepareSelectionDotWindow(hwnd, x, y, w, h, visible)`: enforces `WS_POPUP`, `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST`, removes `WS_EX_APPWINDOW`, applies client-inset-compensated `SetWindowPos` with `SWP_NOACTIVATE | SWP_NOOWNERZORDER` + `SWP_SHOWWINDOW` or `SWP_HIDEWINDOW`, and verifies visibility readback.
   - `OpenRegistryPath(rawPath)`: normalizes `HKCU\`/`HKLM\`/`HKCR\`/`HKU\`/`HKCC\` -> `Computer\HKEY_...` (`计算机\HKEY_...`), writes `HKCU\Software\Microsoft\Windows\CurrentVersion\Applets\Regedit` value `LastKey`, and launches `regedit.exe` with `UseShellExecute = true` (`regedit` handles its own UAC prompt cleanly; no fragile `Alt+D` keystroke simulation).
   - `OpenBrowserUrl(url, customBrowserPath)`: validates `http://`/`https://`; uses `OpenShellTarget` when `customBrowserPath == null`, otherwise `Process.Start(customBrowserPath, [url])` with `UseShellExecute = false`.

---

## 5. Shared Rust Smart Recognition Engine (`tools/text_intelligence.rs`)

- Reuses `tools/link_detector.rs::detect_links` (for URLs, bare domains, drive/`%ENV%`/UNC local paths) and `tools/currency.rs` (for amount parsing & active snapshot conversion).
- Input budget: trims whitespace, inspects up to 64 KiB / 64 lines, runs on `cx.background_executor()` off GPUI thread with monotonic `generation` check before publishing.
- Output model:
  ```rust
  pub(crate) struct TextIntelligenceResult {
      pub primary_target: Option<SmartTarget>,
      pub all_targets: Vec<SmartTarget>,      // multi-link / multi-path support (capped at 16)
      pub download_targets: Vec<DownloadTarget>,
      pub inline_results: Vec<InlineResult>,  // arithmetic, currency, color, timestamp
  }
  ```
- **Precedence & disambiguation**:
  1. **Cloud drive + passcode** (matches the 8 providers from `EVER智识`: Baidu, Aliyun/alywp, Quark, Lanzou/lanzn, Weiyun, 189, 139, Xunlei; extracts 3–8 char alphanumeric code after `提取码/密码/访问码/pwd/key` markers).
  2. **Download-protocol URIs**: `magnet:?xt=...`, `ed2k://...`, `ftp://...`, `thunder://...`.
  3. **Local paths & `file:///`**: percent-decodes `file:///` -> normalized Windows path; probes local metadata (UNC capped by `link_detector`'s 600 ms / 4-inflight guard) -> `LocalDirectory` vs `LocalFile`.
  4. **Web URLs & bare domains** via `link_detector`.
  5. **Bilibili `BV` / `av`** (`^BV[A-Za-z0-9]{10}$` or `^av\d{1,12}$`, case-sensitive `BV` / case-insensitive `av`).
  6. **DOI** (`^10\.\d{3,5}/\S+$`) — checked before arithmetic so numeric DOIs like `10.1109/2018.123` never trigger division.
  7. **Registry path** (`^(计算机\\|Computer\\)?(HKEY_[A-Z_]+|HKCR|HKCU|HKLM|HKU|HKCC)\\.+`).
  8. **IPv4[:port]** (`0..=255` octets + optional `:1..=65535`).
  9. **Email** (`^[\w.+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+$`).
  10. **Arithmetic**: dedicated safe recursive-descent parser (no `eval`, bounded token/depth budget), normalizes `（）×÷` and optional trailing `=`, requires at least one binary operator so plain numbers don't compute themselves, rejects division by zero / `NaN` / `Inf`.
  11. **Currency**: delegates to `tools/currency.rs::parse_amount` + active snapshot rate against user's target currency.
  12. **Color & Timestamp**:
      - Color: `#RGB`, `#RRGGBB`, `#RRGGBBAA`, `rgb(r,g,b)` -> displays swatch + alternate format (`HEX <-> RGB`).
      - Timestamp: exact 10-digit (seconds) or 13-digit (ms) integer mapping to `1970-01-01..=2100-01-01` -> displays `YYYY-MM-DD HH:MM:SS` in local time.
  13. **Opt-in (default off)**:
      - Courier tracking (strict prefixes/checksum lengths for major Chinese/international carriers).
      - QQ (`^[1-9]\d{4,10}$` excluding `^1[3-9]\d{9}$`).
      - Safe system command whitelist (`ms-settings:[a-z0-9-]+`, `calc`, `notepad`, `mspaint`, `taskmgr`, `control`, `wt`, `cmd`, `powershell`).

---

## 6. 4-Direction Adaptive Placement & Passive Lifecycle (`tools/selection_dot/placement.rs`)

### Exact Surface Geometry (Logical DIP)
- **Dot state**: `24 × 24` logical DIP window (`20 × 20` visual dot + `2 DIP` shadow/border safety padding), positioned at `(anchor_x + 6, anchor_y + 4)` clamped inside `work_area`.
- **Expanded toolbar state**:
  - **Horizontal (`ExpandDirection::Right | Left`)**:
    - Height: `36 DIP` (`28 DIP` official `Button::small()` controls + `4 DIP` vertical padding + `1 DIP` border).
    - Width: content-measured from actual action list (icon+label ≈ `68–104 DIP` per button, icon-only ≈ `30 DIP` per button, result pill ≈ `84–140 DIP`, capped at `min(560, work_area.width - 16)` DIP).
    - **Expand Right**: `origin.x = dot_origin.x`, `origin.y = clamp(dot_origin.y, work_area.top, work_area.bottom - h)`.
    - **Expand Left**: `origin.x = dot_origin.x + dot_w - w` (keeps right edge anchored at the dot/pointer!), clamped to `work_area.left`.
  - **Vertical (`ExpandDirection::Down | Up`)**:
    - Width: `156 DIP` in `IconAndLabel` mode (`40 DIP` in `IconOnly` mode; expanded up to `188 DIP` if an inline result pill needs room).
    - Height: `padding + rows * 30 DIP` (capped at `min(360, work_area.height - 16)` DIP with internal scroll if needed).
    - **Expand Down**: `origin.y = dot_origin.y`, `origin.x = clamp(dot_origin.x, work_area.left, work_area.right - w)`.
    - **Expand Up**: `origin.y = dot_origin.y + dot_h - h` (keeps bottom edge anchored at the dot/pointer!), clamped to `work_area.top`.
- **Axis Selection Algorithm (`compute_toolbar_placement`)**:
  1. `HorizontalOnly`: try `Right` -> if overflows `work_area.right`, try `Left` -> pick whichever has larger available span and clamp.
  2. `VerticalOnly`: try `Down` -> if overflows `work_area.bottom`, try `Up` -> pick whichever has larger available span and clamp.
  3. `AutoHorizontal`: try `Right` -> try `Left` -> if neither fits without shrinking/clipping, try `Down` -> try `Up` -> fall back to `Right`/`Left` clamped.
  4. `AutoVertical`: try `Down` -> try `Up` -> if neither fits without clipping, try `Right` -> try `Left` -> fall back to `Down`/`Up` clamped.
- **Reused Window Transition**:
  - Follow `clipboard/link_placement.rs` pattern: create window hidden once, retain `AnyWindowHandle` + native `HWND`, update view state before requesting `PrepareSurface` (device pixels = logical × monitor scale) so there is zero white flash or competing GPUI resize.
  - All button callbacks hide/dismiss the passive surface first and schedule cross-entity calls (`ClipboardApplication`, `DownloadApplication`, `QuickLaunchApplication`, `PlatformBridge`) via `cx.defer(...)` to guarantee zero leased-entity reentry.

---

## 7. Desktop UI Component Selection Record (Mandatory per `ui-component-selection.md`)

Evaluated against GPUI Kit 0.12.0 (`docs/reference-code/gpui-kit-0120.md`, `docs/reference-code/gpui-kit-component-table.md`, `docs/reference-code/gpui-kit-component-index.md`):

| Surface | Official Kit 0.12.0 Component / Compound | Variant / Size / Parent Check | Notes / Narrow Exception |
| --- | --- | --- | --- |
| **Other Tools card** (`tools_page.rs`) | Existing `render_tool_card` (`ListItem`, `Switch::small`, `Badge::dot`, `Label`, `Button::small().outline()` `"配置…"`) | `272×132` card matching all 7 sibling cards; `card_count = 8` | Uses `assets/icons/tools/selection-dot.png` (or verified `MaterialIcon` fallback). |
| **Settings window** (`selection_dot_settings.rs`, `settings_view.rs`) | `feature_settings_window` + `TabBar`/`Tab` (4 sections: `常规`、`工具栏`、`搜索引擎`、`智能识别`) + `Form`/`Field` + `Switch` + `Select` + `NumberInput` + `Input` + `Button` + `ListItem` + `Alert` + `Tooltip` (`description_help`) | Resizable `560×520` (min `480×420`), matching `floating_assistant` settings window; standalone buttons (`添加引擎`、`拾取窗口`、`恢复默认`) use `Button::small().outline()` outside `Toolbar.child` so outlines are preserved at rest | `Toolbar.child` is NOT used for settings actions (avoids `ghost().compact()` override). |
| **Floating dot (collapsed)** (`selection_dot/view.rs`) | Passive GPUI `Root` hosting one circular/pill surface (`Theme::active(cx)` tokens: `surface` / `border` / `accent`, `Icon`) with hover listener | `20×20` visual dot in `24×24` passive `WS_EX_NOACTIVATE` window | Narrow documented exception: no Kit component owns an independent non-activating floating trigger dot HWND; all colors project `Theme::active(cx)` (no hardcoded palette). |
| **Expanded toolbar** (`selection_dot/view.rs`) | Passive GPUI `Root` hosting `Button` (`ghost().small()` for quiet compact floating-bar actions; `outline().xsmall()` or `Tag`-styled clickable `Button` for inline result pills) + `Icon` + `Label` + `Separator` + `Tooltip` (always attached in `IconOnly` mode and on truncated labels) | Horizontal (`flex_row`) or Vertical (`flex_col`, full-width left-aligned `Button::small().ghost()`); engine switcher & multi-link picker use a compact inline sub-list (`ListItem` rows) inside the same passive HWND expanded height rather than an activating OS modal | Using in-surface expandable sub-list for multi-engine / multi-link choices preserves `WS_EX_NOACTIVATE` and guarantees foreground selection never blurs; resizes via single `PrepareSurface` owner. |

---

## 8. Key Trade-Offs and Rollback Considerations

- **Safe `Ctrl+C` clipboard fallback vs non-text custom formats**: `CF_UNICODETEXT` / `CF_HDROP` / `CF_DIB` covers >99% of user clipboards cleanly; exotic proprietary OLE formats (e.g. Excel internal cell objects) are intentionally not deep-copied to keep probe latency under `150 ms` and memory bounded (`≤ 8 MiB`). Users who want zero clipboard interaction can toggle `Ctrl+C` fallback off in Settings at any time.
- **Registry `LastKey` vs `Alt+D` paste**: Writing `LastKey` before launching `regedit.exe` avoids cross-elevation UIPI keystroke failures and works reliably under UAC; if `regedit` is already open, note in UX/docs that Windows `regedit` reads `LastKey` on fresh launch (or close/reopen).
- **Hook isolation**: `SelectionDotHookMonitor` is completely independent of `MouseGestureHookMonitor` and uninstalls its hook whenever `enabled == false`; disabling `滑动小点` immediately restores zero hook overhead.
- **Rollback**: Feature is behind `AppConfig.selection_dot.enabled = false` by default and isolated into dedicated `selection_dot` modules across Core, Protocol, PlatformHost, and Desktop.
