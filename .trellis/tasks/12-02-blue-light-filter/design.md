# Blue-light filter technical design

## 1. Architecture and Ownership Boundaries

| Layer | Files | Responsibility |
| --- | --- | --- |
| **Core** | `rust/crates/nxtools-core/src/blue_light_filter.rs`, `src/lib.rs` | Durable `BlueLightFilterSettings`, mode/preset/range constants, normalization, validation, Kelvin→RGB preview helper, and locked section persistence `AppConfig::update_blue_light_filter_settings`. |
| **Protocol** | `rust/crates/nxtools-protocol/src/blue_light_filter.rs`, `src/lib.rs` | Typed `PlatformCommand::BlueLightFilter(BlueLightFilterCommand)` and `PlatformEvent::BlueLightFilter(BlueLightFilterEvent)` with strict `#[serde(deny_unknown_fields)]` and validation. |
| **PlatformHost (C#)** | `csharp/NxTools.PlatformHost/Windows/BlueLightFilter/*`, `Protocol/PlatformPipeClient.cs`, `Protocol/PlatformCommandSequenceDispatcher.cs`, `Protocol/PlatformCapabilities.cs` | Dedicated STA color worker (`MagnificationDisplayColorBackend` primary + `GdiGammaDisplayColorBackend` fallback), smooth local transition interpolation, display/power/unlock re-apply listener, fullscreen auto-pause observer reusing `QuickLaunchSummonGate`, pipe-session stop/dispose restoration, and structured diagnostics. |
| **Desktop Runtime (Rust)** | `rust/apps/nxtools-desktop/src/tools/blue_light_filter/{mod,schedule,application}.rs`, `src/main.rs`, `src/platform_events.rs` | Global `BlueLightFilterApplication` entity: settings persistence, schedule & transition evaluator, 1-hour runtime pause timer (non-persistent), live slider coalescing, PlatformHost sync/reconnect resync, and runtime status projection. |
| **Desktop UI (Rust / GPUI Kit 0.10.0)** | `rust/apps/nxtools-desktop/src/tools/blue_light_filter/settings_view.rs`, `src/main_window/tools_page/blue_light_filter_settings.rs`, `src/main_window/tools_page.rs`, `src/main_window.rs`, `assets/icons/tools/blue-light-filter.png` | `其他工具` card + dedicated `feature_settings_window` built strictly with official GPUI Kit 0.10.0 controls including the exact `Color temperature` scale + `Slider` composition. |

## 2. Core Data Model & Schedule Math

### `BlueLightFilterSettings` (`nxtools-core`)
- Constants:
  - `MIN_KELVIN: u16 = 2000`, `MAX_KELVIN: u16 = 6500`, `STEP_KELVIN: u16 = 100`
  - `DEFAULT_DAY_KELVIN: u16 = 6500`, `DEFAULT_NIGHT_KELVIN: u16 = 3600`, `DEFAULT_MANUAL_KELVIN: u16 = 3600`
  - `DEFAULT_NIGHT_START_MINUTES: u16 = 22 * 60` (`22:00`), `DEFAULT_NIGHT_END_MINUTES: u16 = 7 * 60` (`07:00`)
  - `ALLOWED_TRANSITION_MINUTES: [u16; 4] = [0, 15, 30, 60]`, `DEFAULT_TRANSITION_MINUTES: u16 = 30`
- Struct fields (all `#[serde(default)]` for forward/backward compatibility):
  - `enabled: bool` (default `false`)
  - `mode: BlueLightFilterMode` (`Manual` | `Scheduled`, default `Manual`)
  - `manual_kelvin: u16` (default `3600`)
  - `day_kelvin: u16` (default `6500`)
  - `night_kelvin: u16` (default `3600`)
  - `night_start_minutes: u16` (`0..1440`, default `1320`)
  - `night_end_minutes: u16` (`0..1440`, default `420`)
  - `transition_minutes: u16` (default `30`)
  - `suppress_in_fullscreen: bool` (default `true`)
- Presets (display-only constants in Rust):
  - `睡前暖光` (`2700 K`), `夜间护眼` (`3600 K`), `柔和办公` (`4500 K`), `标准日光` (`6500 K`).
- Validation & normalization:
  - `kelvin` values must be in `2000..=6500` (snapped to `100 K` multiples on normalize, rejected if out of range on explicit validate).
  - `night_start_minutes` / `night_end_minutes` `< 1440`; if `mode == Scheduled` and `night_start_minutes == night_end_minutes`, validation rejects with actionable Chinese message `"夜间开始与结束时间不能相同"`.
  - `transition_minutes` must be in `[0, 15, 30, 60]`.

### Schedule Evaluator (`tools/blue_light_filter/schedule.rs`)
Pure deterministic function `evaluate_schedule(settings, now_minutes_of_day: f32) -> ScheduleSnapshot`:
- `Manual` mode: returns `(manual_kelvin, SchedulePhase::Manual)`.
- `Scheduled` mode (handles both normal e.g. `18:00–23:00` and midnight-crossing e.g. `22:00–07:00` using modular distance on the 1440-minute circle):
  - Compute `night_len = (night_end + 1440 - night_start) % 1440` and `day_len = 1440 - night_len`.
  - Effective ramp durations are clamped so ramps never overlap (`fade_in = min(transition, night_len)`, `fade_out = min(transition, day_len)`).
  - Distance since `night_start`: `d_night = (now - night_start).rem_euclid(1440.0)`.
    - If `d_night < fade_in`: linearly interpolate `day_kelvin -> night_kelvin` over `d_night / fade_in` (`TransitioningToNight`).
    - Else if `d_night < night_len`: `night_kelvin` (`Night`).
    - Else `d_day = d_night - night_len`:
      - If `d_day < fade_out`: linearly interpolate `night_kelvin -> day_kelvin` over `d_day / fade_out` (`TransitioningToDay`).
      - Else: `day_kelvin` (`Day`).
- Tick cadence in `BlueLightFilterApplication`:
  - Only runs a lightweight periodic check while `enabled == true` (15 s during active scheduled transition or when pause countdown is active; 60 s during steady scheduled day/night; **no timer at all** when disabled or steady manual unpaused!).
  - Only sends an IPC `Apply` command when the effective `(active, target_kelvin, suppress_in_fullscreen)` actually changes (or on PlatformHost reconnect).

## 3. Wire Protocol (`nxtools-protocol/src/blue_light_filter.rs`)

- Capability: `PlatformCapabilities.BlueLightFilter = "blue_light_filter_v1"`.
- Command (`PlatformCommand::BlueLightFilter`, wire name `"blue_light_filter"`, listed in `PlatformCommandSequenceDispatcher.DetachedCommands`):
  - `Apply(BlueLightFilterApplyCommand)`:
    - `active: bool` (false when disabled or temporarily paused -> restore neutral immediately)
    - `kelvin: u16` (`2000..=6500`; ignored/treated as `6500` when `!active`)
    - `transition_ms: u32` (`0..=5000`; `0` during live slider drag or reduced motion; e.g. `400` on toggle/pause/resume/preset)
    - `suppress_in_fullscreen: bool`
- Event (`PlatformEvent::BlueLightFilter`, wire name `"blue_light_filter"`):
  - `BlueLightFilterEvent`:
    - `state: BlueLightFilterNativeState` (`Inactive` | `Applied` | `PausedFullscreen` | `Failed`)
    - `backend: BlueLightFilterBackendKind` (`None` | `Magnification` | `GdiGamma`)
    - `applied_kelvin: u16`
    - `fullscreen_suppressed: bool`
    - `reason: Option<String>` (typed machine reason, e.g. `"magnification_fallback_gdi"`, `"display_reapplied"`, `"fullscreen_exclusive_d3d"`, `"fullscreen_borderless"`, or failure code)
    - `native_error_code: Option<i32>`

## 4. PlatformHost Native Engine (C#)

Under `csharp/NxTools.PlatformHost/Windows/BlueLightFilter/`:
- `BlueLightFilterContract.cs`: JSON command parser & event envelope builder mirroring Rust serde schema.
- `ColorTemperatureMath.cs`: Deterministic Tanner Helland Kelvin→`(R, G, B)` normalized to `6500 K = (1, 1, 1)`, building 5×5 `MAGCOLOREFFECT` (`float[25]`) and GDI `ushort[3 * 256]` ramp tables.
- `IDisplayColorBackend.cs`:
  - `MagnificationDisplayColorBackend`: `Magnification.dll` (`MagInitialize`, `MagSetFullscreenColorEffect`, `MagUninitialize`). Strict single-thread ownership; tracks `_initialized` and `_applied`; `Reset()` writes identity matrix before `MagUninitialize()`.
  - `GdiGammaDisplayColorBackend`: `user32.dll`/`gdi32.dll` (`EnumDisplayDevicesW`, `CreateDCW`, `DeleteDC`, `GetDeviceGammaRamp`, `SetDeviceGammaRamp`). Snapshots original per-device ramps lazily before first write; `Reset()` restores exact original ramps for every touched device (or linear ramp only if capture failed).
- `BlueLightFilterCoordinator.cs`:
  - Owns **one dedicated STA thread** (`IsBackground = true`, named `"NxTools.BlueLightFilter"`, no forced CPU affinity) created lazily on first `active = true` command and torn down cleanly on `Stop()` / `Dispose()`.
  - Runs a lightweight Win32 message loop (`NativeWindow`) on that same STA thread so `WM_DISPLAYCHANGE` (`0x007E`), `WM_POWERBROADCAST` (`0x0218`, resume events `0x0007`/`0x0012`), `WM_WTSSESSION_CHANGE` (`0x02B1`, `WTS_SESSION_UNLOCK = 0x8` via `WTSRegisterSessionNotification`), smooth-transition steps (~33ms bounded only during `transition_ms`), and fullscreen checks (500ms timer, ONLY while `active && suppress_in_fullscreen`) ALL execute on the exact same thread that initialized Magnification!
  - Fullscreen detection reuses `QuickLaunchSummonGate.QueryWindowsFullscreenState()` + `QuickLaunchSummonGate.Classify(observation)`. When fullscreen transitions `false -> true`, transitions to neutral (`6500 K`) and emits one `PausedFullscreen` event; when `true -> false`, re-applies target Kelvin and emits `Applied`.
  - Automatic fallback: if `MagnificationDisplayColorBackend.Apply` fails, logs `blue_light.backend_fallback`, switches to `GdiGammaDisplayColorBackend`, and reports `backend = gdi_gamma` + reason `"magnification_fallback_gdi"`.
  - Shutdown safety: `BlueLightFilterSession.Stop()` / `DisposeAsync()` signals the STA worker to synchronously restore identity/original ramp and exit (bounded timeout), wired into `PlatformPipeClient.cs` disconnect cleanup AND `AppDomain.CurrentDomain.ProcessExit`.

## 5. Desktop UI Component Selection Record (Mandatory per `ui-component-selection.md`)

- **Other Tools card (`tools_page.rs` + `blue_light_filter_settings.rs`)**:
  - Follows existing `render_tool_card` (`272 × 132` `ListItem`, `Switch::small`, `Badge::dot`, `Label`, `Button::small().outline()` `"配置…"`), updating `card_count = 7` and adding `blue_light_filter_tool_focus` in `MainWindow` + icon artwork `assets/icons/tools/blue-light-filter.png` (fallback `MaterialIcon::WbSunny` / `Brightness6` — verified against existing `MaterialIcon` enum before edit).
- **Settings window (`feature_settings_window`, size `520 × 520`, min `460 × 420`, resizable)**:
  - Shell: `feature_settings_window` (title/close header + first-row `启用防蓝光` `Switch` + scrollable body).
  - Status & pause bar: compact row with runtime status `Label` + semantic `Tag` (`已生效` / `已暂停` / `全屏已暂停` / `已停用`) and official `Button::small().outline()` (`暂停 1 小时` / `立即恢复`, disabled when tool is off).
  - Mode partition: `TabBar::new("blue-light-mode").segmented()` with two `Tab`s (`手动`, `定时`), controlled by `settings.mode`, deferred updates only.
  - Color temperature slider block (shared helper `render_temperature_slider` used for `当前色温` in manual mode and `白天色温` / `夜间色温` in scheduled mode):
    - Exact `gpui-kit v0.10.0` `slider_story.rs` composition:
      - Header row (`h_flex().items_center().justify_between()`): title + `{kelvin} K` (`text_sm`, `muted_foreground`)
      - Two-segment pill color scale (`h_flex().w_full().h_3()`): left `linear_gradient(90., warm -> neutral)` + right `linear_gradient(90., neutral -> cool)`, derived strictly from `cx.theme().warning`, `foreground`/`background`, `info`, `radius_full()`
      - Official `gpui_kit::component::slider::Slider::new(&state)` (`min: 2000., max: 6500., step: 100.`) directly underneath
    - Quick preset row: `h_flex().flex_wrap().gap_2()` of official `Button::small().outline()` (no `Toolbar.child` ghost override!).
  - Schedule section (visible in `定时` mode): `Form::horizontal().small()` with `compact_tool_field`:
    - `夜间开始` / `夜间结束`: official `TimeField::new(&state).small()` (`HourCycle::H23`, `TimePrecision::Minute`)
    - `过渡时长`: official `Select::new(&state)` (`立即` / `15 分钟` / `30 分钟` / `60 分钟`)
  - Avoidance section: `Form::horizontal().small()` with `compact_tool_field`:
    - `全屏应用自动暂停`: official `Switch::small()` + tooltip help (`description_help`).
  - Native feedback: `Alert::warning` only when `error` is present or backend fell back to GDI with driver clamping.
  - Callback discipline: every `SliderEvent::Change` (throttled live preview), `SliderEvent::Release` (durable save), `TimeFieldEvent::Change`, `SelectEvent::Confirm`, `Switch::on_change`, and `Button::on_click` updates local view state and defers cross-entity calls to `BlueLightFilterApplication` via `cx.defer` / `cx.defer_in`.

## 6. Diagnostics Contract

- Correlation ID (`Uuid`) carried from `BlueLightFilterApplication` -> `ProtocolEnvelope.Id` -> `BlueLightFilterSession` / `BlueLightFilterCoordinator`.
- Production events (structured, bounded, zero secrets, zero per-drag-pixel or per-animation-frame logging):
  - `blue_light.configure.started` / `blue_light.configure.completed` (enabled, mode, kelvin, paused, elapsed_ms, success, error)
  - `blue_light.apply.completed` (active, target_kelvin, backend, elapsed_ms, native_error_code)
  - `blue_light.fullscreen.changed` (suppressed, reason)
  - `blue_light.backend.fallback` (from, to, native_error_code)
  - `blue_light.display.reapplied` (trigger: `display_change` | `power_resume` | `session_unlock`)
  - `blue_light.restore.completed` (reason: `disabled` | `paused` | `disconnect` | `process_exit`, native_error_code)
