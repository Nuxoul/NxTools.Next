use super::*;
use gpui_kit::{AppContext, KeyUpEvent, Keystroke, Modifiers, TestAppContext};
use nxtools_core::{AppConfig, SystemSettings};
use std::{cell::RefCell, rc::Rc};

#[gpui_kit::test]
fn desktop_management_tool_manage_is_separate_and_keyboard_toggle_commits_once(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().expect("owned tool fixture");
    let config_path = directory.path().join("config.json");
    let config = AppConfig::default();
    config.save_to(&config_path).expect("config");
    let (bridge, _endpoint) = nxtools_ipc::platform_bridge(32);
    let owner = cx.new(|_| {
        desktop_management::DesktopManagementApplication::new(
            Rc::new(bridge),
            config,
            config_path,
            Vec::new(),
        )
    });
    cx.update(|cx| desktop_management::register(owner.clone(), cx));
    let notifications = cx.new(|_| crate::notifications::NotificationCenter::default());
    let (main, surface) = cx.add_window_view(move |window, cx| {
        let mut main = MainWindow::new(
            gpui_kit::WeakEntity::new_invalid(),
            gpui_kit::WeakEntity::new_invalid(),
            gpui_kit::WeakEntity::new_invalid(),
            crate::main_window::MainWindowShellContext {
                settings: None,
                platform: None,
                system_settings: Rc::new(RefCell::new(SystemSettings::default())),
            },
            notifications,
            window,
            cx,
        );
        main.shell.activate(crate::shell::MainModule::Tools);
        main
    });
    surface.simulate_resize(size(px(1060.0), px(540.0)));
    surface.refresh().expect("tool frame");
    let card = surface
        .debug_bounds("tool-desktop-management-card")
        .expect("actual tile");
    assert_eq!(card.size, size(px(TOOL_CARD_WIDTH), px(TOOL_CARD_HEIGHT)));
    let manage = surface.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| {
                snapshot.label() == Some("管理…") && snapshot.role() == Some(gpui_kit::Role::Button)
            })
            .expect("official Manage button")
            .bounds()
    });
    surface.simulate_click(manage.center(), Modifiers::default());
    surface.run_until_parked();
    assert!(!surface.read(|cx| owner.read(cx).settings().enabled));
    let settings_window = surface.read(|cx| {
        *main
            .read(cx)
            .tool_settings_windows
            .get(CARD.id)
            .expect("keyed manager")
    });
    assert_eq!(
        surface.read(|cx| main.read(cx).tool_settings_windows.len()),
        1
    );
    surface.simulate_click(manage.center(), Modifiers::default());
    surface.run_until_parked();
    assert_eq!(
        surface.read(|cx| *main
            .read(cx)
            .tool_settings_windows
            .get(CARD.id)
            .expect("reused manager")),
        settings_window
    );
    surface.simulate_click(card.center(), Modifiers::default());
    surface.run_until_parked();
    assert!(
        !surface.read(|cx| owner.read(cx).settings().enabled),
        "clicking tool card body opens/reuses settings without toggling enablement"
    );
    assert_eq!(
        surface.read(|cx| main.read(cx).tool_settings_windows.len()),
        1
    );
    surface.update(|window, cx| {
        let focus = main.read(cx).desktop_tool_focus.clone();
        focus.focus(window, cx);
    });
    surface.simulate_keystrokes("space");
    surface.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("space").expect("Space"),
    });
    surface.run_until_parked();
    assert!(
        !surface.read(|cx| owner.read(cx).settings().enabled),
        "card keyboard activation reuses settings without toggling enablement"
    );
    let switch = surface
        .debug_bounds("tool-desktop-management-switch")
        .expect("explicit switch");
    surface.simulate_click(switch.center(), Modifiers::default());
    surface.run_until_parked();
    assert!(surface.read(|cx| owner.read(cx).settings().enabled));
    surface.simulate_click(switch.center(), Modifiers::default());
    surface.run_until_parked();
    assert!(!surface.read(|cx| owner.read(cx).settings().enabled));
    assert_eq!(
        surface.read(|cx| main.read(cx).tool_settings_windows.len()),
        1
    );
}
