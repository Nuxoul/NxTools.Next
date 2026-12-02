# Blue-light filter under Other Tools

## Goal

Add `防蓝光` under `其他工具` as a standalone f.lux-inspired screen color-temperature tool that lets users drag a Kelvin color-temperature slider with real-time display warmth, switch between manual and scheduled day/night modes with smooth transitions, temporarily pause or auto-pause in fullscreen apps, and automatically restore normal display colors when disabled or exited.

## Confirmed Repository Constraints

- **Other Tools surface (`rust/apps/nxtools-desktop/src/main_window/tools_page.rs`)**: Uses a responsive grid of `272 × 132` `ListItem`-based tool cards (`card_count` updates from 6 to 7) with card toggle + `Switch`, status dot (`已启用`/`已停用`), and `配置…` button opening one keyed `feature_settings_window`.
- **Official GPUI Kit 0.10.0 color-temperature slider (`research/gpui-kit-temperature-slider.md`)**: Must match the user-approved upstream `gpui-kit v0.10.0` `slider_story.rs` pattern ("Color temperature — Place a color scale beside a regular slider"): header row (`色温` + `{kelvin} K`), theme-derived two-half `linear_gradient` warm→neutral→cool pill bar (`h_3`, `radius_full()`), and regular official `gpui_kit::component::slider::Slider` directly underneath. Scheduled time inputs use official `gpui_kit::component::time_field::TimeField`.
- **Architecture & diagnostic boundary (`AGENTS.md`, `.trellis/spec/platformhost/index.md`)**: Rust owns durable config, schedule math, runtime pause state, and GPUI layout; C# `PlatformHost` owns Windows display color APIs, fullscreen observation, system display/power recovery, and safe restoration; no vendor/GPUI Kit patches and no undocumented registry writes.

## Requirements

- **R1 — Other Tools entry and durable configuration**: Register `防蓝光` (`tool-blue-light-filter`) under `其他工具`, disabled by default. Persist settings under `AppConfig.blue_light_filter` via locked section update without clobbering unrelated config sections. Support ranges: Kelvin `2000–6500 K` (step `100 K`), schedule times `00:00–23:59`, transition duration `0` / `15` / `30` / `60` minutes.
- **R2 — Official GPUI Kit color-temperature UI**: Build the settings window on `feature_settings_window` using official Kit 0.10.0 controls only:
  - Color-temperature control matching the official `Color temperature` pattern (title + `{kelvin} K` readout, two-half theme-derived pill color scale bar, regular `Slider` directly below) plus quick preset outline buttons (`2700 K` 睡前暖光 / `3600 K` 夜间护眼 / `4500 K` 柔和办公 / `6500 K` 标准日光).
  - Mode selector (`TabBar::segmented`: `手动` vs `定时`): `手动` shows one color-temperature slider; `定时` shows night start/end `TimeField` (`H23`, minute precision, default `22:00`–`07:00`), transition duration `Select` (default `30 分钟`), and daytime/nighttime official color-temperature sliders (defaults `6500 K` / `3600 K`).
  - Fullscreen auto-pause `Switch` (default `true`), runtime temporary pause button (`暂停 1 小时` / `立即恢复`, non-persistent), and live status/error display (`Label`/`Tag`/`Alert`).
- **R3 — Real-time manual and scheduled color temperature**: Dragging the slider updates display warmth in real time (throttled/coalesced so IPC and DWM are never flooded; final commit persists on `SliderEvent::Release`). In `定时` mode, Rust evaluates local wall-clock time (including midnight-crossing ranges such as `22:00–07:00`) and smoothly interpolates between daytime and nighttime Kelvin over the configured transition window (respecting reduced-motion / immediate `0` min setting).
- **R4 — Temporary pause and fullscreen avoidance**: Triggering temporary pause suspends filtering for 1 hour (runtime-only, cleared on restart or manual resume) and immediately restores neutral display color. When `suppress_in_fullscreen` is enabled, PlatformHost detects exclusive D3D and borderless fullscreen foreground apps (reusing `QuickLaunchSummonGate`) and automatically restores neutral color until fullscreen ends; when disabled or paused, fullscreen polling does zero work.
- **R5 — Safe Windows color engine, recovery, and restoration**: PlatformHost applies display warmth on one dedicated STA thread using Windows Magnification API (`MagSetFullscreenColorEffect`) as primary backend (supporting full `2000–6500 K` with zero registry changes) with automatic GDI `SetDeviceGammaRamp` fallback (capturing/restoring original per-monitor ramps) if Magnification fails. Re-applies active warmth after display changes, sleep/wake resume, or session unlock; guarantees neutral restoration on tool disable, pause, IPC disconnect, or process exit, and surfaces typed native errors in the settings UI without losing saved settings.

## Out of Scope

- Per-process exclusion lists or window picker for color-temperature bypass.
- Software brightness dimming, sunset/sunrise geolocation lookup, or per-monitor independent color temperature sliders.
- Windows built-in Night Light CloudStore registry manipulation.
- Modifications to vendored GPUI Kit crates or custom hand-painted sliders.

## Acceptance Criteria

| Criterion | Requirement | Observable Outcome |
| --- | --- | --- |
| **AC1** | R1 | `防蓝光` card appears in `其他工具` (disabled by default), toggles via card/Switch without bubbling from `配置…`, and persists only `AppConfig.blue_light_filter` with strict validation/normalization. |
| **AC2** | R2 | Settings window renders the exact official Kit 0.10.0 color-scale + regular `Slider` layout, quick presets, `手动`/`定时` segmented switch, `TimeField` start/end editors, transition `Select`, fullscreen `Switch`, and temporary pause button with keyboard/Tab support and no clipped footer/controls in Light and Dark themes. |
| **AC3** | R3 | Manual slider drag/release updates target Kelvin and persists on release; scheduled evaluation handles same-day and midnight-crossing windows (`22:00–07:00`) and linear transition ramps accurately at boundary minutes. |
| **AC4** | R4 | 1-hour runtime pause is non-persistent, restores `6500 K` immediately, and auto-resumes on expiry or user click; fullscreen detection transitions suppress/restore cleanly and stops polling when tool is disabled or paused. |
| **AC5** | R5 | PlatformHost runs Magnification API on one STA thread, smoothly transitions without per-frame IPC logs, falls back to GDI Gamma Ramp with original-ramp restore if Magnification fails, re-applies on display/power/unlock notifications, and restores neutral color on disable/disconnect/exit. |
| **AC6** | R1–R5 | Diagnostics carry one correlation ID across Rust, IPC, and C# for configure/apply/restore/fullscreen/fallback transitions with elapsed time and Win32 error codes; no per-drag or per-animation-frame logging; all unit/UI/C# fixture tests and architecture checks pass. |
