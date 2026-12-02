# Blue-light filter implementation plan

## Ordered Checklist

1. **Core settings & math (`nxtools-core`)**
   - Add `rust/crates/nxtools-core/src/blue_light_filter.rs` (`BlueLightFilterMode`, `BlueLightFilterSettings`, Kelvin presets/constants, validation, normalization, Kelvin→RGB curve).
   - Wire `blue_light_filter` into `AppConfig`, `AppConfig::normalize`, `AppConfig::save`, and `AppConfig::update_blue_light_filter_settings` in `rust/crates/nxtools-core/src/lib.rs`.
   - Add unit tests covering defaults, range/schedule validation, backward-compatible deserialization, locked section save isolation, and Kelvin→RGB curve invariants (`6500 K == (1,1,1)` and monotonic warmth).

2. **Wire protocol (`nxtools-protocol`)**
   - Add `rust/crates/nxtools-protocol/src/blue_light_filter.rs` (`BlueLightFilterCommand`, `BlueLightFilterApplyCommand`, `BlueLightFilterEvent`, `BlueLightFilterNativeState`, `BlueLightFilterBackendKind`).
   - Wire `PlatformCommand::BlueLightFilter` and `PlatformEvent::BlueLightFilter` in `rust/crates/nxtools-protocol/src/lib.rs`.
   - Add wire roundtrip & strict unknown-field / out-of-range rejection tests.

3. **PlatformHost native color engine (`NxTools.PlatformHost`)**
   - Add `BlueLightFilter/` files under `csharp/NxTools.PlatformHost/Windows/BlueLightFilter/`:
     - `BlueLightFilterContract.cs`
     - `ColorTemperatureMath.cs`
     - `IDisplayColorBackend.cs`, `MagnificationDisplayColorBackend.cs`, `GdiGammaDisplayColorBackend.cs`
     - `BlueLightFilterCoordinator.cs` (dedicated STA worker thread, message window for `WM_DISPLAYCHANGE`/`WM_POWERBROADCAST`/`WM_WTSSESSION_CHANGE`, smooth local interpolation, `QuickLaunchSummonGate` fullscreen auto-pause)
     - `BlueLightFilterSession.cs` (pipe session owner with guaranteed stop/dispose restoration)
   - Wire into `PlatformCapabilities.cs`, `PlatformCommandSequenceDispatcher.cs` (`DetachedCommands`), and `PlatformPipeClient.cs` (session creation, command dispatch, disconnect `Stop()` + `DisposeAsync()`).
   - Register C# fixture tests (`TestEffects`, zero live screen mutation) in `NxTools.PlatformHost.Tests` covering wire parsing, Kelvin→matrix/LUT math, fallback from Magnification to GDI with original-ramp restore, fullscreen suppress/restore transitions, display-change re-apply, and disconnect cleanup.

4. **Desktop runtime & schedule engine (`nxtools-desktop`)**
   - Add `rust/apps/nxtools-desktop/src/tools/blue_light_filter/{mod,schedule,application}.rs`.
   - Implement `BlueLightFilterApplication` (global entity, locked config persistence, live drag coalescing, schedule evaluator + bounded periodic timer only when active, non-persistent 1-hour pause countdown, PlatformHost reconnect resync, diagnostics).
   - Register in `rust/apps/nxtools-desktop/src/tools/mod.rs`, `src/main.rs`, and route events/reconnect in `src/platform_events.rs`.
   - Add Rust runtime/schedule unit & GPUI tests (same-day & midnight-crossing schedule ramps, drag coalescing vs release persistence, non-persistent pause & expiry, reconnect resync, error reporting).

5. **Desktop UI & Other Tools card (`nxtools-desktop`)**
   - Add tool icon asset `rust/apps/nxtools-desktop/assets/icons/tools/blue-light-filter.png` (or verified asset/icon entry matching existing tool cards).
   - Add `rust/apps/nxtools-desktop/src/tools/blue_light_filter/settings_view.rs` implementing the exact GPUI Kit 0.10.0 `Color temperature` scale + `Slider` composition, presets, `手动`/`定时` `TabBar`, `TimeField` schedule editors, transition `Select`, fullscreen `Switch`, temporary pause button, and status/`Alert`.
   - Add `rust/apps/nxtools-desktop/src/main_window/tools_page/blue_light_filter_settings.rs`, wire card & window opening into `tools_page.rs` (`card_count = 7`), and add `blue_light_filter_tool_focus` in `main_window.rs`.
   - Add GPUI UI tests verifying card toggle vs `配置…` non-bubbling, exact official `Slider` + `TimeField` + `Switch` + `TabBar` controls, keyboard navigation, deferred updates (no entity re-entry), disabled/paused/fullscreen/error states, and Light/Dark theme rendering.

6. **Verification & spec check**
   - Always inherit workstation Cargo memory constraints (`$env:CARGO_BUILD_JOBS="1"; $env:CARGO_INCREMENTAL="0"; $env:RUSTFLAGS="-C codegen-units=256"`):
     - `cargo test -p nxtools-core blue_light_filter`
     - `cargo test -p nxtools-protocol blue_light_filter`
     - `cargo test -p nxtools-desktop blue_light_filter`
     - `cargo clippy -p nxtools-core -p nxtools-protocol -p nxtools-desktop --all-targets -- -D warnings`
     - `cargo fmt --all -- --check`
   - C# checks:
     - `dotnet build csharp/NxTools.PlatformHost/NxTools.PlatformHost.csproj --no-restore`
     - `dotnet run --project csharp/NxTools.PlatformHost.Tests/NxTools.PlatformHost.Tests.csproj --no-restore -- --fixtures`
   - Architecture/spec gates:
     - `python tests/architecture/gpui-component-catalog.py`
     - `python tests/architecture/gpui-release-contracts.py`
     - `python tests/architecture/spec-contracts.py`
   - Report source review, compiled tests, visual inspection, and live physical display acceptance separately.

## Risky Files & Rollback Points

- `csharp/NxTools.PlatformHost/Protocol/PlatformPipeClient.cs`: shared IPC loop — keep `BlueLightFilterSession` isolated and detached via `DetachedCommands` so a display call can never stall clipboard/quick-launch/archive commands.
- `Magnification.dll` / `SetDeviceGammaRamp`: never called in unit fixtures (`IDisplayColorBackend` test double only); live display test stays behind explicit user approval / real app launch.
- `rust/apps/nxtools-desktop/src/main_window/tools_page.rs`: preserve all 6 existing tool cards, focus handles, and layout tests when adding the 7th card.
