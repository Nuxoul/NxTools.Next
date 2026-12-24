use super::*;
use crate::tools::mouse_gestures::hud::{
    HudPlacement, compute_cursor_hint_offset, compute_overlay_bounds,
};
use crate::tools::mouse_gestures::preview::{
    fit_points_to_bounds, parse_hex_hsla, pattern_polyline_points,
};
use crate::tools::mouse_gestures::recognizer::StrokeRecorder;
use gpui_kit::{AppContext, Bounds, Entity, TestAppContext, point, px, size};
use nxtools_core::{AppConfig, AppGestureProfile, GestureAction, MouseGestureBinding};
use nxtools_protocol::mouse_gestures::{
    MouseGestureCommand, MouseGestureEvent, MouseGestureNativeAction, MouseGesturePhase,
    MouseGesturePoint, MouseGestureTriggerButton, MouseGestureWindowOp,
};
use nxtools_protocol::process_window_pick::{
    ProcessWindowPickChanged, ProcessWindowPickCommand, WindowPickCandidate, WindowPickRect,
    WindowPickState,
};
use nxtools_protocol::{CursorMonitorSnapshot, Message, PlatformCommand, ShellOpenAction};

fn fixture(
    cx: &mut TestAppContext,
    enabled: bool,
) -> (
    Entity<MouseGesturesApplication>,
    nxtools_ipc::PlatformServerEndpoint,
    tempfile::TempDir,
    PathBuf,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().expect("mouse gestures fixture dir");
    let config_path = directory.path().join("config.json");
    let mut config = AppConfig::default();
    config.mouse_gestures.enabled = enabled;
    config.save_to(&config_path).expect("save fixture config");
    let (bridge, endpoint) = nxtools_ipc::platform_bridge(64);
    endpoint.set_connected_for_contract_test(true);
    let owner = cx.new(|_| {
        MouseGesturesApplication::new(
            Rc::new(bridge),
            config,
            config_path.clone(),
            WeakEntity::new_invalid(),
            WeakEntity::new_invalid(),
        )
    });
    (owner, endpoint, directory, config_path)
}

fn drain_commands(
    endpoint: &nxtools_ipc::PlatformServerEndpoint,
) -> Vec<nxtools_protocol::Envelope> {
    let mut commands = Vec::new();
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        commands.push(envelope);
    }
    commands
}

fn sample_monitor() -> CursorMonitorSnapshot {
    CursorMonitorSnapshot {
        display_id: 1,
        work_left: 0,
        work_top: 0,
        work_width: 1920,
        work_height: 1040,
        dpi: 96,
    }
}

fn gesture_event(
    session_id: Uuid,
    phase: MouseGesturePhase,
    pattern: &str,
    target_hwnd: i64,
    process: &str,
    points: Vec<MouseGesturePoint>,
) -> MouseGestureEvent {
    MouseGestureEvent {
        session_id,
        phase,
        pattern: pattern.to_owned(),
        cursor_x: points.last().map_or(640, |p| p.x),
        cursor_y: points.last().map_or(420, |p| p.y),
        cursor_monitor_dpi: 96,
        cursor_monitor: Some(sample_monitor()),
        target_window_handle: target_hwnd,
        target_focus_window_handle: target_hwnd,
        target_process_id: 4200,
        target_process_name: process.to_owned(),
        points,
        reason: None,
        native_error_code: 0,
    }
}

#[test]
fn stroke_recorder_rejects_jitter_and_diagonal_then_records_multi_segment_and_raw_points() {
    let mut recorder = StrokeRecorder::default();
    recorder.begin(100.0, 100.0);
    assert!(recorder.is_active());
    assert_eq!(recorder.raw_points().len(), 1);

    // Below threshold jitter does not activate a segment.
    let _ = recorder.move_to(108.0, 106.0, 16.0, 28.0);
    assert!(recorder.pattern().is_empty());

    // Pure 45-degree diagonal fails the 1.35:1 axis dominance check.
    let _ = recorder.move_to(130.0, 130.0, 16.0, 28.0);
    assert!(recorder.pattern().is_empty());

    // Clear downward motion starts D.
    assert!(recorder.move_to(100.0, 132.0, 16.0, 28.0));
    assert_eq!(recorder.pattern(), "D");
    assert!(recorder.raw_points().len() >= 2);

    // Continuing straight down advances anchor without duplicating D.
    let _ = recorder.move_to(102.0, 168.0, 16.0, 28.0);
    assert_eq!(recorder.pattern(), "D");

    // Corner turns R -> U -> L up to 4 segments.
    assert!(recorder.move_to(140.0, 168.0, 16.0, 28.0));
    assert_eq!(recorder.pattern(), "DR");
    assert!(recorder.move_to(140.0, 130.0, 16.0, 28.0));
    assert_eq!(recorder.pattern(), "DRU");
    assert!(recorder.move_to(102.0, 130.0, 16.0, 28.0));
    assert_eq!(recorder.pattern(), "DRUL");

    // Fifth segment is ignored (max 4 segments).
    let _ = recorder.move_to(102.0, 175.0, 16.0, 28.0);
    assert_eq!(recorder.pattern(), "DRUL");

    assert_eq!(recorder.finish().as_deref(), Some("DRUL"));
    assert!(!recorder.is_active());

    recorder.begin(50.0, 50.0);
    assert!(recorder.move_to(90.0, 50.0, 16.0, 28.0));
    recorder.cancel();
    assert!(!recorder.is_active());
    assert!(recorder.raw_points().is_empty());
    assert_eq!(recorder.finish(), None);
}

#[test]
fn preview_polyline_offsets_reversing_legs_and_fits_inside_bounds() {
    let ud = pattern_polyline_points("UD");
    assert!(
        ud.len() >= 4,
        "UD reversal inserts offset vertex for visual legibility"
    );
    assert!(
        ud.iter().any(|&(x, _)| x > 0.1),
        "return leg must offset horizontally so lines do not overlap"
    );

    let bounds = Bounds::new(point(px(10.0), px(20.0)), size(px(60.0), px(60.0)));
    let fitted = fit_points_to_bounds(&ud, bounds, 8.0);
    assert_eq!(fitted.len(), ud.len());
    for pt in fitted {
        assert!(pt.x >= px(17.9) && pt.x <= px(62.1));
        assert!(pt.y >= px(27.9) && pt.y <= px(72.1));
    }
}

#[test]
fn overlay_bounds_and_cursor_hint_clamping_respect_monitor_and_dpi() {
    let monitor = sample_monitor();
    let bounds = compute_overlay_bounds(HudPlacement {
        monitor: Some(monitor),
    });
    assert_eq!(bounds, (0, 0, 1920, 1040));

    // Near bottom-right corner at 1.5x scale flips hint back inside viewport.
    let (hx, hy) = compute_cursor_hint_offset(1910, 1030, 0, 0, 1920, 1040, 1.5);
    assert!(hx >= 14.0 && hx + 240.0 <= 1920.0 / 1.5);
    assert!(hy >= 14.0 && hy + 44.0 <= 1040.0 / 1.5);
}

#[gpui_kit::test]
fn mouse_gestures_lifecycle_config_sync_and_runtime_pause_not_persisted(cx: &mut TestAppContext) {
    let (owner, endpoint, _dir, config_path) = fixture(cx, false);
    owner.update(cx, |app, cx| {
        app.handle(PlatformNotification::Connected, cx);
    });
    let commands = drain_commands(&endpoint);
    assert_eq!(commands.len(), 1);
    assert!(matches!(
        &commands[0].message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::Configure(cfg)
        )) if !cfg.enabled
            && !cfg.paused
            && !cfg.recording
            && cfg.trigger_button == MouseGestureTriggerButton::Right
            && cfg.track_trail
    ));

    owner.update(cx, |app, cx| app.set_enabled(true, cx));
    cx.run_until_parked();
    let commands = drain_commands(&endpoint);
    assert!(commands.iter().any(|env| matches!(
        &env.message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::Configure(cfg)
        )) if cfg.enabled && !cfg.paused
    )));
    assert!(
        AppConfig::load_from(&config_path)
            .expect("persisted enabled")
            .mouse_gestures
            .enabled
    );

    // Runtime pause syncs to PlatformHost without writing paused state to disk.
    owner.update(cx, |app, cx| app.toggle_paused(cx));
    assert!(owner.read_with(cx, |app, _| app.paused()));
    let commands = drain_commands(&endpoint);
    assert!(commands.iter().any(|env| matches!(
        &env.message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::Configure(cfg)
        )) if cfg.enabled && cfg.paused
    )));
    assert!(
        AppConfig::load_from(&config_path)
            .expect("config remains enabled on disk")
            .mouse_gestures
            .enabled
    );

    // Recording flag propagates to native hook so dialog interactions stay isolated.
    owner.update(cx, |app, cx| app.set_recording(true, cx));
    let commands = drain_commands(&endpoint);
    assert!(commands.iter().any(|env| matches!(
        &env.message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::Configure(cfg)
        )) if cfg.recording
    )));

    // Disabling clears paused and persists enabled = false.
    owner.update(cx, |app, cx| app.set_enabled(false, cx));
    cx.run_until_parked();
    assert!(!owner.read_with(cx, |app, _| app.paused()));
    assert!(
        !AppConfig::load_from(&config_path)
            .expect("persisted disabled")
            .mouse_gestures
            .enabled
    );
}

#[gpui_kit::test]
fn mouse_gestures_overlay_shows_live_trail_updates_and_hides_before_single_commit(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _dir, _config_path) = fixture(cx, true);
    let session = Uuid::new_v4();

    // Started opens click-through full-monitor overlay via PrepareOverlay without executing any action.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session,
                MouseGesturePhase::Started,
                "D",
                4242,
                "msedge.exe",
                vec![
                    MouseGesturePoint { x: 640, y: 380 },
                    MouseGesturePoint { x: 640, y: 420 },
                ],
            ))),
            cx,
        );
    });
    cx.run_until_parked();
    let commands = drain_commands(&endpoint);
    assert!(commands.iter().any(|env| matches!(
        &env.message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::PrepareOverlay(cmd)
        )) if cmd.visible
            && cmd.width == 1920
            && cmd.height == 1040
            && cmd.generation == 1
            && cmd.session_id == Some(session)
    )));
    assert!(!commands.iter().any(|env| matches!(
        &env.message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::ExecuteAction(_)
        ))
    )));

    // Trail & Updated append live points in place without re-sending PrepareOverlay or executing actions.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session,
                MouseGesturePhase::Trail,
                "D",
                4242,
                "msedge.exe",
                vec![MouseGesturePoint { x: 640, y: 460 }],
            ))),
            cx,
        );
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session,
                MouseGesturePhase::Updated,
                "DR",
                4242,
                "msedge.exe",
                vec![MouseGesturePoint { x: 700, y: 460 }],
            ))),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(owner.read_with(cx, |app, _| app.active_trail.len()), 4);
    assert!(drain_commands(&endpoint).is_empty());

    // Committed hides overlay FIRST, then executes the bound Ctrl+W shortcut ONCE.
    let commit = gesture_event(
        session,
        MouseGesturePhase::Committed,
        "DR",
        4242,
        "msedge.exe",
        Vec::new(),
    );
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(commit.clone())),
            cx,
        );
    });
    cx.run_until_parked();
    let commands = drain_commands(&endpoint);
    assert_eq!(commands.len(), 2, "expected HideOverlay then ExecuteAction");
    assert!(matches!(
        &commands[0].message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::HideOverlay(cmd)
        )) if cmd.generation == 2
    ));
    assert_eq!(commands[1].correlation_id, Some(session));
    assert!(matches!(
        &commands[1].message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::ExecuteAction(cmd)
        )) if cmd.session_id == session
            && cmd.target_window_handle == 4242
            && matches!(
                &cmd.native_action,
                MouseGestureNativeAction::Shortcut { modifiers, key }
                    if modifiers == &["Ctrl".to_owned()] && key == "W"
            )
    ));

    // Replayed Committed for the same session_id is deduplicated.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(commit)),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(drain_commands(&endpoint).is_empty());

    // Unbound gesture commits silently (no action command).
    let unbound_session = Uuid::new_v4();
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                unbound_session,
                MouseGesturePhase::Committed,
                "UDLR",
                4242,
                "msedge.exe",
                Vec::new(),
            ))),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(drain_commands(&endpoint).is_empty());

    // Started + Cancelled hides overlay and executes nothing.
    let cancelled_session = Uuid::new_v4();
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                cancelled_session,
                MouseGesturePhase::Started,
                "L",
                4242,
                "msedge.exe",
                vec![MouseGesturePoint { x: 600, y: 400 }],
            ))),
            cx,
        );
    });
    cx.run_until_parked();
    let _ = drain_commands(&endpoint);
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                cancelled_session,
                MouseGesturePhase::Cancelled,
                "L",
                4242,
                "msedge.exe",
                Vec::new(),
            ))),
            cx,
        );
    });
    cx.run_until_parked();
    let commands = drain_commands(&endpoint);
    assert_eq!(commands.len(), 1);
    assert!(matches!(
        &commands[0].message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::HideOverlay(cmd)
        )) if cmd.generation == 4
    ));
}

#[gpui_kit::test]
fn mouse_gestures_fast_commit_before_hud_open_never_shows_overlay(cx: &mut TestAppContext) {
    let (owner, endpoint, _dir, _config_path) = fixture(cx, true);
    let session = Uuid::new_v4();
    // Started schedules deferred HudSurface::open; Committed arrives BEFORE the deferred open runs.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session,
                MouseGesturePhase::Started,
                "R",
                4242,
                "msedge.exe",
                vec![
                    MouseGesturePoint { x: 400, y: 400 },
                    MouseGesturePoint { x: 440, y: 400 },
                ],
            ))),
            cx,
        );
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session,
                MouseGesturePhase::Committed,
                "R",
                4242,
                "msedge.exe",
                Vec::new(),
            ))),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(owner.read_with(cx, |app, _| app.hud.is_none()));
    let commands = drain_commands(&endpoint);
    assert!(
        !commands.iter().any(|env| matches!(
            &env.message,
            Message::PlatformCommand(PlatformCommand::MouseGestures(
                MouseGestureCommand::PrepareOverlay(_)
            ))
        )),
        "overlay must never be shown when gesture ended before deferred HudSurface::open finished"
    );
}

#[gpui_kit::test]
fn mouse_gestures_custom_freeform_stroke_dispatches_action_and_forces_trail_tracking(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _dir, _config_path) = fixture(cx, true);
    let custom_id = Uuid::new_v4();
    let mut settings = owner.read_with(cx, |app, _| app.settings().clone());
    // Even with visual track off, having a custom stroke binding must keep native track_trail=true.
    settings.show_track = false;
    settings.bindings.push(MouseGestureBinding {
        id: custom_id,
        enabled: true,
        pattern: nxtools_core::custom_gesture_pattern_key(custom_id),
        name: "斜向右上新标签".into(),
        action: GestureAction::shortcut(&["Ctrl"], "T"),
        custom_points: nxtools_core::freeform_preset_points("diag_ur"),
    });
    owner.update(cx, |app, cx| {
        app.save_settings(settings, Uuid::new_v4(), cx)
    });
    cx.run_until_parked();
    let cfg_commands = drain_commands(&endpoint);
    assert!(cfg_commands.iter().any(|env| matches!(
        &env.message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::Configure(cfg)
        )) if cfg.track_trail
    )));

    // Diagonal up-right stroke (pattern = "") matches custom template live and dispatches Ctrl+T on commit.
    let session = Uuid::new_v4();
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session,
                MouseGesturePhase::Started,
                "",
                9001,
                "chrome.exe",
                vec![
                    MouseGesturePoint { x: 300, y: 400 },
                    MouseGesturePoint { x: 340, y: 360 },
                ],
            ))),
            cx,
        );
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session,
                MouseGesturePhase::Trail,
                "",
                9001,
                "chrome.exe",
                vec![MouseGesturePoint { x: 400, y: 300 }],
            ))),
            cx,
        );
    });
    cx.run_until_parked();
    let _ = drain_commands(&endpoint);

    let hud_view = owner.read_with(cx, |app, _| app.hud.as_ref().expect("hud").view.clone());
    let content = hud_view
        .read_with(cx, |view, _| view.content().cloned())
        .expect("hud content");
    assert_eq!(content.action_label.as_deref(), Some("斜向右上新标签"));

    let mut commit_ev = gesture_event(
        session,
        MouseGesturePhase::Committed,
        "",
        9001,
        "chrome.exe",
        Vec::new(),
    );
    commit_ev.cursor_x = 400;
    commit_ev.cursor_y = 300;
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(commit_ev)),
            cx,
        );
    });
    cx.run_until_parked();
    let commands = drain_commands(&endpoint);
    assert!(commands.iter().any(|env| matches!(
        &env.message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::ExecuteAction(cmd)
        )) if matches!(
            &cmd.native_action,
            MouseGestureNativeAction::Shortcut { modifiers, key }
                if modifiers == &["Ctrl".to_owned()] && key == "T"
        )
    )));
}

#[gpui_kit::test]
fn mouse_gestures_first_gesture_keeps_freshest_pending_hud_trail_and_candidates(
    cx: &mut TestAppContext,
) {
    // Hex color parsing falls back cleanly on invalid input.
    let fallback = gpui_kit::hsla(0.5, 0.5, 0.5, 1.0);
    assert_eq!(parse_hex_hsla("not-hex", 1.0, fallback), fallback);
    let emerald = parse_hex_hsla("#10B981", 0.9, fallback);
    assert!((emerald.a - 0.9).abs() < 0.01 && emerald.s > 0.5);

    let (owner, endpoint, _dir, _config_path) = fixture(cx, true);
    let session = Uuid::new_v4();

    // Emit Started("D") AND Trail("D") BEFORE async HudSurface::open finishes:
    // the newly opened overlay must display the latest trail and continuation candidates.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session,
                MouseGesturePhase::Started,
                "D",
                4242,
                "msedge.exe",
                vec![
                    MouseGesturePoint { x: 640, y: 380 },
                    MouseGesturePoint { x: 640, y: 420 },
                ],
            ))),
            cx,
        );
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session,
                MouseGesturePhase::Trail,
                "D",
                4242,
                "msedge.exe",
                vec![MouseGesturePoint { x: 640, y: 470 }],
            ))),
            cx,
        );
    });
    cx.run_until_parked();

    let hud_view = owner.read_with(cx, |app, _| {
        app.hud.as_ref().expect("hud opened").view.clone()
    });
    let snapshot = hud_view
        .read_with(cx, |view, _| view.content().cloned())
        .expect("hud content populated");
    assert_eq!(snapshot.pattern, "D");
    assert_eq!(
        snapshot.trail.len(),
        3,
        "pending trail updates must not be dropped during first open"
    );
    assert_eq!(snapshot.valid_stroke_color, "#2563EB");
    assert_eq!(
        snapshot.candidates,
        vec![
            ("L".to_owned(), "恢复标签页".to_owned()),
            ("R".to_owned(), "关闭标签页".to_owned()),
        ]
    );
    assert!(!drain_commands(&endpoint).is_empty());
}

#[gpui_kit::test]
fn mouse_gestures_per_app_override_suppression_and_window_operation_dispatch(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _dir, _config_path) = fixture(cx, true);
    let mut settings = owner.read_with(cx, |app, _| app.settings().clone());
    settings.activate_start_window = true;
    settings.bindings.push(MouseGestureBinding {
        id: Uuid::new_v4(),
        enabled: true,
        pattern: "RL".into(),
        name: "打开示例站点".into(),
        action: GestureAction::OpenTarget {
            target: "https://example.com".into(),
        },
        custom_points: Vec::new(),
    });
    settings.app_profiles.push(AppGestureProfile {
        process_name: "msedge".into(),
        disabled: false,
        bindings: vec![
            MouseGestureBinding {
                id: Uuid::new_v4(),
                enabled: true,
                pattern: "DR".into(),
                name: "Edge 专用关闭".into(),
                action: GestureAction::shortcut(&["Ctrl"], "F4"),
                custom_points: Vec::new(),
            },
            MouseGestureBinding {
                id: Uuid::new_v4(),
                enabled: false,
                pattern: "U".into(),
                name: "Edge 屏蔽最大化".into(),
                action: GestureAction::WindowOperation {
                    operation: GestureWindowOperation::ToggleMaximize,
                },
                custom_points: Vec::new(),
            },
        ],
    });
    owner.update(cx, |app, cx| {
        app.save_settings(settings, Uuid::new_v4(), cx)
    });
    cx.run_until_parked();
    let _ = drain_commands(&endpoint);

    // Edge DR uses app override (Ctrl+F4) with activate_start_window=true.
    let edge_dr = Uuid::new_v4();
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                edge_dr,
                MouseGesturePhase::Committed,
                "DR",
                7777,
                "msedge.exe",
                Vec::new(),
            ))),
            cx,
        );
    });
    let commands = drain_commands(&endpoint);
    assert_eq!(commands.len(), 1);
    assert!(matches!(
        &commands[0].message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::ExecuteAction(cmd)
        )) if cmd.activate_start_window
            && matches!(
                &cmd.native_action,
                MouseGestureNativeAction::Shortcut { modifiers, key }
                    if modifiers == &["Ctrl".to_owned()] && key == "F4"
            )
    ));

    // Edge U is explicitly suppressed -> zero commands.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                Uuid::new_v4(),
                MouseGesturePhase::Committed,
                "U",
                7777,
                "msedge.exe",
                Vec::new(),
            ))),
            cx,
        );
    });
    assert!(drain_commands(&endpoint).is_empty());

    // Notepad U inherits global ToggleMaximize window operation.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                Uuid::new_v4(),
                MouseGesturePhase::Committed,
                "U",
                8888,
                "notepad.exe",
                Vec::new(),
            ))),
            cx,
        );
    });
    let commands = drain_commands(&endpoint);
    assert_eq!(commands.len(), 1);
    assert!(matches!(
        &commands[0].message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::ExecuteAction(cmd)
        )) if cmd.target_window_handle == 8888
            && matches!(
                cmd.native_action,
                MouseGestureNativeAction::WindowOperation {
                    operation: MouseGestureWindowOp::ToggleMaximize
                }
            )
    ));

    // Custom RL binding -> OpenShellTarget.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                Uuid::new_v4(),
                MouseGesturePhase::Committed,
                "RL",
                8888,
                "notepad.exe",
                Vec::new(),
            ))),
            cx,
        );
    });
    let commands = drain_commands(&endpoint);
    assert_eq!(commands.len(), 1);
    assert!(matches!(
        &commands[0].message,
        Message::PlatformCommand(PlatformCommand::OpenShellTarget(cmd))
            if cmd.target == "https://example.com" && cmd.action == ShellOpenAction::Open
    ));
}

#[gpui_kit::test]
fn mouse_gestures_scene_window_pick_creates_app_profile_and_syncs_configure(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _dir, config_path) = fixture(cx, true);
    let overlay = cx.update(WindowPickerOverlay::open).expect("overlay");
    let session_id = Uuid::new_v4();
    owner.update(cx, |app, _| {
        app.pending_pick = Some(PendingScenePick {
            session_id,
            overlay,
            show_command: None,
            default_disabled: true,
        });
    });

    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::ProcessWindowPickChanged(
                ProcessWindowPickChanged {
                    session_id,
                    state: WindowPickState::Hover,
                    viewport: Some(WindowPickRect {
                        left: 0,
                        top: 0,
                        width: 1920,
                        height: 1080,
                    }),
                    candidate: None,
                    native_error_code: None,
                },
            )),
            cx,
        );
    });
    cx.run_until_parked();
    let commands = drain_commands(&endpoint);
    assert!(commands.iter().any(|env| matches!(
        &env.message,
        Message::PlatformCommand(PlatformCommand::ProcessWindowPick(
            ProcessWindowPickCommand::ShowOverlay { session_id: id }
        )) if *id == session_id
    )));

    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::ProcessWindowPickChanged(
                ProcessWindowPickChanged {
                    session_id,
                    state: WindowPickState::Selected,
                    viewport: None,
                    candidate: Some(WindowPickCandidate {
                        window_handle: 9100,
                        process_id: 5500,
                        process_name: "  Blender.EXE ".to_owned(),
                        left: 100,
                        top: 100,
                        width: 800,
                        height: 600,
                    }),
                    native_error_code: None,
                },
            )),
            cx,
        );
    });
    cx.run_until_parked();

    assert!(!owner.read_with(cx, |app, _| app.picking_window()));
    assert_eq!(
        owner
            .update(cx, |app, _| app.take_last_picked_app())
            .as_deref(),
        Some("blender")
    );
    assert_eq!(
        AppConfig::load_from(&config_path)
            .expect("saved exclusion")
            .mouse_gestures
            .excluded_processes,
        vec!["blender".to_owned()]
    );
    let commands = drain_commands(&endpoint);
    assert!(commands.iter().any(|env| matches!(
        &env.message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::Configure(cfg)
        )) if cfg.excluded_processes == vec!["blender".to_owned()]
    )));
}

#[gpui_kit::test]
fn mouse_gestures_destroys_hud_window_on_disable_and_recreates_lazily_on_reenable(
    cx: &mut TestAppContext,
) {
    let (owner, _endpoint, _dir, _config_path) = fixture(cx, true);
    let session = Uuid::new_v4();
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session,
                MouseGesturePhase::Started,
                "D",
                4242,
                "msedge.exe",
                vec![MouseGesturePoint { x: 640, y: 400 }],
            ))),
            cx,
        );
    });
    cx.run_until_parked();
    let hud_window = owner.read_with(cx, |app, cx| {
        let window = app.hud.as_ref().expect("hud opened during gesture").window;
        assert!(cx.windows().contains(&window));
        window
    });

    // Disabling mouse gestures destroys the HUD GPUI window and clears `hud` to None.
    owner.update(cx, |app, cx| app.set_enabled(false, cx));
    cx.run_until_parked();
    owner.read_with(cx, |app, cx| {
        assert!(app.hud.is_none());
        assert!(!cx.windows().contains(&hud_window));
    });

    // Re-enabling keeps HUD destroyed until a new gesture actually draws.
    owner.update(cx, |app, cx| app.set_enabled(true, cx));
    cx.run_until_parked();
    assert!(owner.read_with(cx, |app, _| app.hud.is_none()));

    let next_session = Uuid::new_v4();
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                next_session,
                MouseGesturePhase::Started,
                "R",
                4242,
                "msedge.exe",
                vec![MouseGesturePoint { x: 700, y: 400 }],
            ))),
            cx,
        );
    });
    cx.run_until_parked();
    owner.read_with(cx, |app, cx| {
        let recreated = app.hud.as_ref().expect("hud lazily recreated").window;
        assert_ne!(recreated, hud_window);
        assert!(cx.windows().contains(&recreated));
    });
}

#[gpui_kit::test]
fn mouse_gestures_hud_hide_cancels_pending_deferred_refresh_and_coalesces_trails(
    cx: &mut TestAppContext,
) {
    let (owner, _endpoint, _dir, _config_path) = fixture(cx, true);
    let session = Uuid::new_v4();
    let warmup = Uuid::new_v4();
    send_hud_event(&owner, warmup, MouseGesturePhase::Started, cx);
    send_hud_event(&owner, warmup, MouseGesturePhase::Cancelled, cx);
    let previous = owner.read_with(cx, |app, _| {
        app.hud
            .as_ref()
            .expect("warm surface")
            .deferred_refresh_runs
            .get()
    });

    // Started + multiple Trail updates + Committed before GPUI drains deferred closures:
    // hide() must invalidate the queued deferred refresh so the hidden overlay is never repainted.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session,
                MouseGesturePhase::Started,
                "R",
                4242,
                "msedge.exe",
                vec![MouseGesturePoint { x: 400, y: 400 }],
            ))),
            cx,
        );
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session,
                MouseGesturePhase::Trail,
                "R",
                4242,
                "msedge.exe",
                vec![MouseGesturePoint { x: 440, y: 400 }],
            ))),
            cx,
        );
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session,
                MouseGesturePhase::Committed,
                "R",
                4242,
                "msedge.exe",
                Vec::new(),
            ))),
            cx,
        );
    });
    cx.run_until_parked();

    owner.read_with(cx, |app, _| {
        let hud = app.hud.as_ref().expect("hud exists");
        assert!(!hud.visible);
        assert_eq!(
            hud.deferred_refresh_runs.get(),
            previous,
            "hide() must cancel queued deferred refresh before it repaints hidden overlay"
        );
    });

    // Multiple trail updates while active coalesce into a single deferred refresh.
    let session2 = Uuid::new_v4();
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session2,
                MouseGesturePhase::Started,
                "D",
                4242,
                "msedge.exe",
                vec![MouseGesturePoint { x: 400, y: 400 }],
            ))),
            cx,
        );
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session2,
                MouseGesturePhase::Trail,
                "D",
                4242,
                "msedge.exe",
                vec![MouseGesturePoint { x: 400, y: 440 }],
            ))),
            cx,
        );
        app.handle(
            PlatformNotification::Event(PlatformEvent::MouseGesture(gesture_event(
                session2,
                MouseGesturePhase::Trail,
                "D",
                4242,
                "msedge.exe",
                vec![MouseGesturePoint { x: 400, y: 480 }],
            ))),
            cx,
        );
    });
    cx.run_until_parked();

    owner.read_with(cx, |app, _| {
        let hud = app.hud.as_ref().expect("hud exists");
        assert!(hud.visible);
        assert_eq!(
            hud.deferred_refresh_runs.get(),
            previous + 1,
            "multiple updates in one turn must coalesce into a single deferred refresh"
        );
    });
}

fn send_hud_event(
    owner: &Entity<MouseGesturesApplication>,
    session: Uuid,
    phase: MouseGesturePhase,
    cx: &mut TestAppContext,
) {
    owner.update(cx, |app, cx| {
        let event = gesture_event(session, phase, "R", 4242, "editor.exe", vec![]);
        app.handle_gesture_event(event, cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn compact_hint_reuses_then_releases_the_idle_window(cx: &mut TestAppContext) {
    let (owner, endpoint, _dir, _) = fixture(cx, true);
    owner.update(cx, |app, _| {
        app.settings.show_track = false;
        app.settings.show_hint = true;
    });
    let first = Uuid::new_v4();
    send_hud_event(&owner, first, MouseGesturePhase::Started, cx);
    let original = owner.read_with(cx, |app, _| app.hud.as_ref().expect("hint").window);
    assert!(drain_commands(&endpoint).iter().any(|env| matches!(&env.message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(MouseGestureCommand::PrepareOverlay(cmd)))
            if cmd.width < 1920 && cmd.height < 1040 && cmd.width > 0 && cmd.height > 0)));
    send_hud_event(&owner, first, MouseGesturePhase::Cancelled, cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(1500));
    let second = Uuid::new_v4();
    send_hud_event(&owner, second, MouseGesturePhase::Started, cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    owner.read_with(cx, |app, _| {
        assert_eq!(app.hud.as_ref().expect("reused").window, original)
    });
    send_hud_event(&owner, second, MouseGesturePhase::Cancelled, cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(2100));
    cx.run_until_parked();
    owner.read_with(cx, |app, cx| {
        assert!(app.hud.is_none());
        assert!(!cx.windows().contains(&original));
    });
}

#[gpui_kit::test]
fn overlay_receipts_and_generation_survive_window_recreation(cx: &mut TestAppContext) {
    let (owner, endpoint, _dir, _) = fixture(cx, true);
    let first = Uuid::new_v4();
    send_hud_event(&owner, first, MouseGesturePhase::Started, cx);
    send_hud_event(&owner, first, MouseGesturePhase::Cancelled, cx);
    let commands = drain_commands(&endpoint);
    let hide = commands.last().expect("hide command").id;
    let failed = |command_id| PlatformNotification::CommandResult {
        correlation_id: command_id,
        result: nxtools_protocol::PlatformCommandResult {
            success: false,
            error: None,
            native_error_code: Some(5),
            data: None,
        },
    };
    owner.update(cx, |app, cx| app.handle(failed(hide), cx));
    cx.run_until_parked();
    assert!(owner.read_with(cx, |app, _| app.hud.is_none()));
    send_hud_event(&owner, Uuid::new_v4(), MouseGesturePhase::Started, cx);
    let commands = drain_commands(&endpoint);
    let show = commands.last().expect("recreated show");
    assert!(matches!(&show.message,
        Message::PlatformCommand(PlatformCommand::MouseGestures(MouseGestureCommand::PrepareOverlay(cmd)))
            if cmd.generation > 2));
    owner.update(cx, |app, cx| app.handle(failed(hide), cx));
    assert!(owner.read_with(cx, |app, _| app.hud.is_some()));
    owner.update(cx, |app, cx| app.handle(failed(show.id), cx));
    assert!(owner.read_with(cx, |app, _| app.hud.is_none()));
}

#[gpui_kit::test]
fn pause_and_suppressed_visuals_do_not_keep_a_surface(cx: &mut TestAppContext) {
    let (owner, _endpoint, _dir, _) = fixture(cx, true);
    send_hud_event(&owner, Uuid::new_v4(), MouseGesturePhase::Started, cx);
    owner.update(cx, |app, cx| {
        app.toggle_paused(cx);
        assert!(app.hud.is_none());
        app.settings.show_hint = false;
        app.settings.show_track = false;
        app.toggle_paused(cx);
    });
    send_hud_event(&owner, Uuid::new_v4(), MouseGesturePhase::Started, cx);
    assert!(owner.read_with(cx, |app, _| app.hud.is_none()));
}
