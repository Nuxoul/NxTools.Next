use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use nxtools_core::{
    AppConfig, ClipboardHotKey, ClipboardHotKeyModifier, CustomQuickActionEntry, MaterialStyle,
    SelectionDotButtonStyle, SelectionDotClickAction, SelectionDotDirection,
    SelectionDotProcessFilterMode, SelectionDotSettings, SelectionDotTriggerModifier,
};
use nxtools_ipc::{PlatformNotification, PlatformServerEndpoint};
use nxtools_protocol::selection_dot::{
    SelectionAnchorSource, SelectionCaptureSource, SelectionCapturedEvent, SelectionDismissEvent,
    SelectionDismissReason, SelectionDotCommand, SelectionDotEvent,
};
use nxtools_protocol::window_material::{
    MaterialSurface, SystemMaterialCapabilitiesChanged, WindowMaterialStyle,
};
use nxtools_protocol::{CursorMonitorSnapshot, Message, PlatformCommand, PlatformEvent};
use uuid::Uuid;

use super::application::SelectionDotApplication;
use super::placement::ExpandDirection;
use super::settings_view::SelectionDotSettingsView;
use super::view::{ExpandedSubList, SurfaceStage};
use crate::notifications::NotificationCenter;

fn harness(
    cx: &mut TestAppContext,
    initial: SelectionDotSettings,
) -> (
    tempfile::TempDir,
    PathBuf,
    PlatformServerEndpoint,
    Entity<SelectionDotApplication>,
    Entity<NotificationCenter>,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().expect("temp dir");
    let config_path = dir.path().join("config.json");
    let mut config = AppConfig {
        selection_dot: initial,
        ..Default::default()
    };
    config.blue_light_filter.enabled = true;
    config.save_to(&config_path).expect("seed config");

    let (bridge, endpoint) = nxtools_ipc::platform_bridge(128);
    endpoint.set_connected_for_contract_test(true);
    let notifications = cx.new(|_| NotificationCenter::default());
    let network_policy =
        nxtools_network::NetworkPolicy::new(nxtools_core::NetworkSettings::default())
            .expect("network policy");
    let owner = cx.new(|_| {
        SelectionDotApplication::new(
            Rc::new(bridge),
            config,
            config_path.clone(),
            network_policy,
            gpui_kit::WeakEntity::new_invalid(),
            gpui_kit::WeakEntity::new_invalid(),
            gpui_kit::WeakEntity::new_invalid(),
            notifications.clone(),
        )
    });
    (dir, config_path, endpoint, owner, notifications)
}

fn drain_commands(endpoint: &PlatformServerEndpoint) -> Vec<PlatformCommand> {
    let mut out = Vec::new();
    while let Ok(env) = endpoint.try_receive_command_for_contract_test() {
        if let Message::PlatformCommand(cmd) = env.message {
            out.push(cmd);
        }
    }
    out
}

fn monitor_1080p() -> CursorMonitorSnapshot {
    CursorMonitorSnapshot {
        display_id: 1,
        dpi: 96,
        work_left: 0,
        work_top: 0,
        work_width: 1920,
        work_height: 1040,
    }
}

fn capture_event(text: &str, anchor_x: i32, anchor_y: i32) -> SelectionCapturedEvent {
    SelectionCapturedEvent {
        session_id: Uuid::new_v4(),
        correlation_id: Uuid::new_v4(),
        captured_at_unix_ms: 1_735_000_000_000,
        text: text.into(),
        capture_source: SelectionCaptureSource::Uia,
        anchor_x,
        anchor_y,
        anchor_source: SelectionAnchorSource::UiaSelectionRect,
        cursor_monitor: Some(monitor_1080p()),
        source_window_handle: 100,
        source_focus_window_handle: 101,
        source_process_id: 2000,
        source_process_name: "chrome".into(),
    }
}

#[gpui::test]
fn dot_to_4_direction_expand_and_baidu_cloud_action_lifecycle(cx: &mut TestAppContext) {
    let (_dir, _path, endpoint, owner, _notifications) = harness(
        cx,
        SelectionDotSettings {
            enabled: true,
            dot_size_px: 30,
            direction: SelectionDotDirection::AutoHorizontal,
            button_style: SelectionDotButtonStyle::IconAndLabel,
            ..Default::default()
        },
    );

    owner.update(cx, |app, cx| app.start(cx));
    cx.update(|cx| {
        crate::theme::set_appearance_preferences(
            nxtools_core::ThemePreference::Dark,
            MaterialStyle::Acrylic,
            cx,
        );
        let mut caps = crate::ui::material::UiMaterialCapabilities::default();
        caps.connected();
        caps.apply(SystemMaterialCapabilitiesChanged {
            correlation_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            revision: 1,
            supported: true,
            transparency_enabled: true,
            high_contrast: false,
            energy_saver: false,
            remote_session: false,
            native_error_code: 0,
            system_backdrop: true,
            rounded_corners: true,
        });
        cx.set_global(caps);
    });
    let _ = drain_commands(&endpoint);

    // Capture near right edge -> dot opens once, registers native Acrylic Transient material, expand flips Left.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::SelectionDot(
                SelectionDotEvent::SelectionCaptured(capture_event(
                    "链接：https://pan.baidu.com/s/1abcDEF234 提取码：8k9p",
                    1860,
                    300,
                )),
            )),
            cx,
        );
    });
    cx.run_until_parked();

    let (gen1, stage1, _, _) = owner
        .read_with(cx, |app, _| app.test_active_state())
        .expect("dot should be active");
    assert_eq!(stage1, SurfaceStage::Dot);
    let hwnd = owner
        .read_with(cx, |app, _| app.test_surface_hwnd())
        .expect("reused passive HWND");
    let open_commands = drain_commands(&endpoint);
    assert!(
        open_commands.iter().any(|c| matches!(
            c,
            PlatformCommand::ApplyWindowMaterial(m)
                if m.window_handle == hwnd
                    && m.surface == MaterialSurface::Transient
                    && m.style == WindowMaterialStyle::Acrylic
        )),
        "expected native Acrylic Transient material request for selection dot HWND"
    );
    assert!(
        open_commands.iter().any(|c| matches!(
            c,
            PlatformCommand::SelectionDot(SelectionDotCommand::PrepareSurface(s))
                if s.window_handle == hwnd && s.width == 30 && s.height == 30
        )),
        "expected custom 30px dot size in PrepareSurface"
    );

    // Expand toolbar -> must flip Left because anchor_x = 1860 is near right edge of 1920.
    owner.update(cx, |app, cx| app.request_expand(gen1, cx));
    cx.run_until_parked();
    let (_, stage2, dir2, _) = owner
        .read_with(cx, |app, _| app.test_active_state())
        .expect("toolbar expanded");
    assert_eq!(stage2, SurfaceStage::Expanded);
    assert_eq!(dir2, ExpandDirection::Left);

    // Trigger smart target -> hides passive surface and sends OpenBrowserUrl with ?pwd=8k9p!
    let target = owner
        .read_with(cx, |app, _| {
            app.test_active_snapshot()
                .and_then(|s| s.intelligence.targets.first().cloned())
        })
        .expect("baidu cloud target");
    let _ = drain_commands(&endpoint);
    owner.update(cx, |app, cx| app.execute_smart_target(gen1, target, cx));
    cx.run_until_parked();

    assert!(
        owner
            .read_with(cx, |app, _| app.test_active_state())
            .is_none()
    );
    let commands = drain_commands(&endpoint);
    assert!(commands.iter().any(|c| matches!(
        c,
        PlatformCommand::SelectionDot(SelectionDotCommand::HideSurface(h)) if h.window_handle == hwnd
    )));
    assert!(commands.iter().any(|c| matches!(
        c,
        PlatformCommand::SelectionDot(SelectionDotCommand::OpenBrowserUrl(b))
            if b.url == "https://pan.baidu.com/s/1abcDEF234?pwd=8k9p"
    )));

    // Second capture reuses the EXACT same passive HWND.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::SelectionDot(
                SelectionDotEvent::SelectionCaptured(capture_event("Rust GPUI", 300, 300)),
            )),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        owner.read_with(cx, |app, _| app.test_surface_hwnd()),
        Some(hwnd)
    );
    let (gen2, _, _, _) = owner
        .read_with(cx, |app, _| app.test_active_state())
        .expect("second capture active");
    owner.update(cx, |app, cx| app.request_expand(gen2, cx));
    cx.run_until_parked();
    assert_eq!(
        owner
            .read_with(cx, |app, _| app.test_active_state())
            .map(|s| s.2),
        Some(ExpandDirection::Right)
    );

    // Sub-list toggle (SearchEngines) works without destroying the session.
    owner.update(cx, |app, cx| {
        app.toggle_sub_list(gen2, ExpandedSubList::SearchEngines, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        owner
            .read_with(cx, |app, _| app.test_active_state())
            .map(|s| s.3),
        Some(ExpandedSubList::SearchEngines)
    );

    // Search with explicit engine ID ("baidu") sends encoded URL.
    let _ = drain_commands(&endpoint);
    owner.update(cx, |app, cx| {
        app.execute_search(gen2, Some("baidu".into()), cx);
    });
    cx.run_until_parked();
    let search_cmds = drain_commands(&endpoint);
    assert!(search_cmds.iter().any(|c| matches!(
        c,
        PlatformCommand::SelectionDot(SelectionDotCommand::OpenBrowserUrl(b))
            if b.url == "https://www.baidu.com/s?wd=Rust%20GPUI"
    )));
}

#[gpui::test]
fn dismiss_event_and_non_baidu_passcode_notice_and_registry_route(cx: &mut TestAppContext) {
    let (_dir, _path, endpoint, owner, notifications) = harness(
        cx,
        SelectionDotSettings {
            enabled: true,
            ..Default::default()
        },
    );

    // Quark cloud link with passcode -> opens URL and notifies passcode copied.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::SelectionDot(
                SelectionDotEvent::SelectionCaptured(capture_event(
                    "https://pan.quark.cn/s/abcdef1234 提取码: 9x8y",
                    300,
                    300,
                )),
            )),
            cx,
        );
    });
    cx.run_until_parked();
    let (gen1, _, _, _) = owner
        .read_with(cx, |app, _| app.test_active_state())
        .expect("quark active");
    let target = owner
        .read_with(cx, |app, _| {
            app.test_active_snapshot()
                .and_then(|s| s.intelligence.targets.first().cloned())
        })
        .expect("quark target");
    owner.update(cx, |app, cx| app.execute_smart_target(gen1, target, cx));
    cx.run_until_parked();
    assert!(!notifications.read_with(cx, |n, _| n.items().is_empty()));

    // Registry path -> routes to SelectionDotCommand::OpenRegistryPath.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::SelectionDot(
                SelectionDotEvent::SelectionCaptured(capture_event(
                    r"HKCU\Software\Microsoft",
                    300,
                    300,
                )),
            )),
            cx,
        );
    });
    cx.run_until_parked();
    let (gen2, _, _, _) = owner
        .read_with(cx, |app, _| app.test_active_state())
        .expect("registry active");
    let reg_target = owner
        .read_with(cx, |app, _| {
            app.test_active_snapshot()
                .and_then(|s| s.intelligence.targets.first().cloned())
        })
        .expect("registry target");
    let _ = drain_commands(&endpoint);
    owner.update(cx, |app, cx| app.execute_smart_target(gen2, reg_target, cx));
    cx.run_until_parked();
    assert!(drain_commands(&endpoint).iter().any(|c| matches!(
        c,
        PlatformCommand::SelectionDot(SelectionDotCommand::OpenRegistryPath(r))
            if r.path == r"HKCU\Software\Microsoft"
    )));

    // Native DismissRequested hides active dot cleanly.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::SelectionDot(
                SelectionDotEvent::SelectionCaptured(capture_event("plain text", 300, 300)),
            )),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(
        owner
            .read_with(cx, |app, _| app.test_active_state())
            .is_some()
    );
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::SelectionDot(
                SelectionDotEvent::DismissRequested(SelectionDismissEvent {
                    reason: SelectionDismissReason::KeyPress,
                }),
            )),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(
        owner
            .read_with(cx, |app, _| app.test_active_state())
            .is_none()
    );
}

#[gpui::test]
fn settings_view_renders_cleanly_and_persists_changes(cx: &mut TestAppContext) {
    let (_dir, config_path, _endpoint, owner, _notifications) =
        harness(cx, SelectionDotSettings::default());

    let _window = cx.add_window(|window, cx| {
        let view = cx.new(|cx| SelectionDotSettingsView::new(owner.clone(), window, cx));
        gpui_kit::base::Root::new(view, window, cx)
    });
    cx.run_until_parked();

    owner.update(cx, |app, cx| {
        app.set_enabled(true, cx);
        let _ = app.add_excluded_process("WeChat.exe", cx);
    });
    cx.run_until_parked();

    let reloaded = AppConfig::load_from(&config_path).expect("reload config");
    assert!(reloaded.selection_dot.enabled);
    assert_eq!(reloaded.selection_dot.excluded_processes, vec!["wechat"]);
    assert!(reloaded.blue_light_filter.enabled);
}

#[gpui::test]
fn pause_click_action_open_all_custom_action_and_filter_sync(cx: &mut TestAppContext) {
    let (_dir, _config_path, endpoint, owner, _notifications) = harness(
        cx,
        SelectionDotSettings {
            enabled: true,
            dot_click_action: SelectionDotClickAction::Search,
            trigger_modifier: SelectionDotTriggerModifier::Alt,
            process_filter_mode: SelectionDotProcessFilterMode::Whitelist,
            excluded_processes: vec!["chrome".into()],
            summon_hotkey: Some(ClipboardHotKey::new(
                vec![ClipboardHotKeyModifier::Alt],
                "Q",
                "Alt+Q",
            )),
            custom_actions: vec![CustomQuickActionEntry {
                id: "deepl".into(),
                name: "DeepL".into(),
                url_template: "https://www.deepl.com/translator#auto/zh/%s".into(),
                enabled: true,
            }],
            ..Default::default()
        },
    );

    owner.update(cx, |app, cx| app.start(cx));
    let startup_cmds = drain_commands(&endpoint);
    assert!(startup_cmds.iter().any(|c| matches!(
        c,
        PlatformCommand::SelectionDot(SelectionDotCommand::Configure(cfg))
            if cfg.enabled
                && cfg.trigger_modifier == "alt"
                && cfg.process_filter_mode == "whitelist"
                && cfg.summon_hotkey_key == "Q"
    )));

    // Temporary pause sends enabled=false to PlatformHost; resume sends enabled=true.
    owner.update(cx, |app, cx| app.pause_for_minutes(30, cx));
    assert!(owner.read_with(cx, |app, _| app.is_temporarily_paused()));
    let pause_cmds = drain_commands(&endpoint);
    assert!(pause_cmds.iter().any(|c| matches!(
        c,
        PlatformCommand::SelectionDot(SelectionDotCommand::Configure(cfg)) if !cfg.enabled
    )));
    owner.update(cx, |app, cx| app.resume_from_pause(cx));
    assert!(!owner.read_with(cx, |app, _| app.is_temporarily_paused()));
    let resume_cmds = drain_commands(&endpoint);
    assert!(resume_cmds.iter().any(|c| matches!(
        c,
        PlatformCommand::SelectionDot(SelectionDotCommand::Configure(cfg)) if cfg.enabled
    )));

    // Dot click action = Search dispatches search directly without waiting to expand.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::SelectionDot(
                SelectionDotEvent::SelectionCaptured(capture_event("hello world", 300, 300)),
            )),
            cx,
        );
    });
    cx.run_until_parked();
    let (gen1, _, _, _) = owner
        .read_with(cx, |app, _| app.test_active_state())
        .expect("dot active");
    let _ = drain_commands(&endpoint);
    owner.update(cx, |app, cx| app.handle_dot_click(gen1, cx));
    cx.run_until_parked();
    assert!(drain_commands(&endpoint).iter().any(|c| matches!(
        c,
        PlatformCommand::SelectionDot(SelectionDotCommand::OpenBrowserUrl(b))
            if b.url.contains("hello%20world")
    )));

    // Multi-URL open-all dispatches OpenBrowserUrl for every target.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::SelectionDot(
                SelectionDotEvent::SelectionCaptured(capture_event(
                    "https://example.com https://rust-lang.org",
                    300,
                    300,
                )),
            )),
            cx,
        );
    });
    cx.run_until_parked();
    let (gen2, _, _, _) = owner
        .read_with(cx, |app, _| app.test_active_state())
        .expect("multi-url active");
    let _ = drain_commands(&endpoint);
    owner.update(cx, |app, cx| app.execute_open_all_smart_targets(gen2, cx));
    cx.run_until_parked();
    let open_all_cmds = drain_commands(&endpoint);
    let opened_urls: Vec<String> = open_all_cmds
        .into_iter()
        .filter_map(|c| match c {
            PlatformCommand::SelectionDot(SelectionDotCommand::OpenBrowserUrl(b)) => Some(b.url),
            _ => None,
        })
        .collect();
    assert_eq!(opened_urls.len(), 2);

    // Custom quick action dispatches encoded %s URL.
    owner.update(cx, |app, cx| {
        app.handle(
            PlatformNotification::Event(PlatformEvent::SelectionDot(
                SelectionDotEvent::SelectionCaptured(capture_event("Rust", 300, 300)),
            )),
            cx,
        );
    });
    cx.run_until_parked();
    let (gen3, _, _, _) = owner
        .read_with(cx, |app, _| app.test_active_state())
        .expect("custom active");
    let _ = drain_commands(&endpoint);
    owner.update(cx, |app, cx| {
        app.execute_custom_action(gen3, "deepl".into(), cx)
    });
    cx.run_until_parked();
    assert!(drain_commands(&endpoint).iter().any(|c| matches!(
        c,
        PlatformCommand::SelectionDot(SelectionDotCommand::OpenBrowserUrl(b))
            if b.url == "https://www.deepl.com/translator#auto/zh/Rust"
    )));
}
