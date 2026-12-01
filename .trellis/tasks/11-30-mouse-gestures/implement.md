# Mouse gestures implementation plan

1. **Core settings & persistence**: Add `nxtools-core/src/mouse_gestures.rs`, wire into `AppConfig`, add unit tests.
2. **Protocol contracts**: Add `nxtools-protocol/src/mouse_gestures.rs`, wire `PlatformCommand`/`PlatformEvent`, add wire roundtrip & validation tests.
3. **PlatformHost native engine**: Add `MouseGestures/` state machine, hook monitor, action executor, session, wire into `PlatformPipeClient` & `PlatformCommandSequenceDispatcher`, add C# unit tests.
4. **Desktop runtime & HUD**: Add `tools/mouse_gestures/{mod,recognizer,application,hud}.rs`, wire into `main.rs` and `platform_events.rs`.
5. **Desktop UI & Other Tools card**: Add `tools/mouse_gestures/management.rs`, `tools_page/mouse_gestures_settings.rs`, reuse `WindowPickerOverlay`, register card in `tools_page.rs`.
6. **Verification**: Add Rust desktop tests (recognizer, application lifecycle/dedup, HUD, UI dialogs/exclusions), run Rust tests, C# tests, strict Clippy, and architecture/spec contracts.
