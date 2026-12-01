use super::*;
use crate::main_window::{MainWindow, MainWindowShellContext};
use crate::notifications::NotificationCenter;
use gpui_kit::component::dialog::Confirm;
use gpui_kit::{
    AppContext, KeyDownEvent, Keystroke, Modifiers, MouseButton, TestAppContext, VisualTestContext,
    WeakEntity, point, px, size,
};
use nxtools_core::{AppConfig, SystemSettings};
use nxtools_protocol::mouse_gestures::MouseGestureCommand;
use nxtools_protocol::{Message, PlatformCommand};
use std::{cell::RefCell, path::PathBuf, rc::Rc, time::Duration};

fn mount_manager(
    cx: &mut TestAppContext,
) -> (
    Entity<MouseGesturesManager>,
    Entity<MouseGesturesApplication>,
    nxtools_ipc::PlatformServerEndpoint,
    tempfile::TempDir,
    PathBuf,
    &mut VisualTestContext,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().expect("mouse gestures ui fixture");
    let config_path = directory.path().join("config.json");
    let mut config = AppConfig::default();
    config.mouse_gestures.enabled = true;
    config.save_to(&config_path).expect("save ui config");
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
    let slot = Rc::new(RefCell::new(None));
    let manager_slot = slot.clone();
    let application = owner.clone();
    let (_, surface) = cx.add_window_view(move |window, cx| {
        let manager = cx.new(|cx| MouseGesturesManager::new(application, cx));
        *manager_slot.borrow_mut() = Some(manager.clone());
        gpui_kit::base::Root::new(manager, window, cx)
    });
    let manager = slot.borrow().clone().expect("mouse gestures manager");
    surface.simulate_resize(size(px(780.0), px(580.0)));
    settle(surface);
    (manager, owner, endpoint, directory, config_path, surface)
}

fn settle(surface: &mut VisualTestContext) {
    surface.run_until_parked();
    surface.executor().advance_clock(Duration::from_millis(250));
    surface.run_until_parked();
    surface.refresh().expect("manager frame");
    surface.run_until_parked();
}

fn confirm(surface: &mut VisualTestContext) {
    surface.update(|window, cx| window.dispatch_action(Box::new(Confirm { secondary: false }), cx));
    settle(surface);
}

#[gpui_kit::test]
fn mouse_gestures_manager_two_pane_scenes_app_disable_and_settings_tab_persist(
    cx: &mut TestAppContext,
) {
    let (manager, owner, endpoint, _dir, config_path, surface) = mount_manager(cx);
    assert!(surface.debug_bounds("mouse-gestures-manager").is_some());
    assert!(surface.debug_bounds("mouse-gestures-scene-rail").is_some());
    assert!(surface.debug_bounds("mouse-gestures-card-grid").is_some());
    assert_eq!(
        surface.read(|cx| owner.read(cx).settings().bindings.len()),
        8
    );

    // Add an app scene via Enter in the left rail -> auto-selects it and persists.
    let scene_input = surface.read(|cx| {
        manager
            .read(cx)
            .scene_input
            .clone()
            .expect("scene input mounted")
    });
    surface.update(|window, cx| {
        scene_input.update(cx, |input, cx| {
            input.set_value("AutoCAD.exe", window, cx);
            cx.emit(InputEvent::PressEnter {
                secondary: false,
                shift: false,
            });
        });
    });
    settle(surface);

    assert_eq!(
        surface.read(|cx| manager
            .read(cx)
            .selected_scene
            .as_deref()
            .map(str::to_owned)),
        Some("autocad".to_owned())
    );
    assert!(surface.read(|cx| scene_input.read(cx).value().is_empty()));

    // Regression gate for screenshot clipping: app-disable switch must stay completely inside
    // both the header bar and window bounds at both 780px and minimum 640px widths.
    for test_width in [780.0f32, 640.0f32] {
        surface.simulate_resize(size(px(test_width), px(580.0)));
        settle(surface);
        let header_bounds = surface
            .debug_bounds("mouse-gestures-app-header-bar")
            .expect("app header bar");
        let switch_bounds = surface
            .update(|window, _| {
                gpui_kit::base::test_support::find(
                    window,
                    &[],
                    &gpui_kit::ElementId::from("mouse-gestures-app-disable-autocad"),
                )
                .map(|entry| entry.bounds())
            })
            .expect("app disable switch");
        assert!(
            switch_bounds.right() <= header_bounds.right() + px(1.0)
                && switch_bounds.right() <= px(test_width),
            "app disable switch clipped at width {test_width}: switch={switch_bounds:?} header={header_bounds:?}"
        );
    }
    surface.simulate_resize(size(px(780.0), px(580.0)));
    settle(surface);

    // Inline 1-click app card switch suppresses an inherited global gesture ("L"),
    // and toggling it back ON cleanly removes the redundant override (returning to inherited state).
    let app_card_switch = surface
        .update(|window, _| {
            gpui_kit::base::test_support::find(
                window,
                &[],
                &gpui_kit::ElementId::from("mouse-gesture-app-toggle-autocad-L"),
            )
            .map(|entry| entry.bounds())
        })
        .expect("app card inline toggle for L");
    surface.simulate_click(app_card_switch.center(), Modifiers::default());
    settle(surface);
    let after_suppress = AppConfig::load_from(&config_path)
        .expect("app suppression persisted")
        .mouse_gestures;
    assert!(
        after_suppress
            .resolve_binding_for_process("L", "autocad.exe")
            .is_none(),
        "inline toggle must suppress inherited L in autocad"
    );
    let app_card_switch_back = surface
        .update(|window, _| {
            gpui_kit::base::test_support::find(
                window,
                &[],
                &gpui_kit::ElementId::from("mouse-gesture-app-toggle-autocad-L"),
            )
            .map(|entry| entry.bounds())
        })
        .expect("app card inline toggle back on for L");
    surface.simulate_click(app_card_switch_back.center(), Modifiers::default());
    settle(surface);
    let after_re_enable = AppConfig::load_from(&config_path)
        .expect("app re-enable persisted")
        .mouse_gestures;
    assert_eq!(
        after_re_enable
            .resolve_binding_for_process("L", "autocad.exe")
            .map(|b| b.name.as_str()),
        Some("后退")
    );
    assert!(
        after_re_enable
            .find_app_profile("autocad")
            .is_some_and(|p| p.bindings.is_empty()),
        "toggling an unmodified suppressed gesture back ON should cleanly revert to global inheritance"
    );

    // Toggle "在此软件下禁用手势" -> persists disabled=true and syncs excluded_processes=["autocad"].
    while endpoint.try_receive_command_for_contract_test().is_ok() {}
    let disable_bounds = surface
        .update(|window, _| {
            gpui_kit::base::test_support::find(
                window,
                &[],
                &gpui_kit::ElementId::from("mouse-gestures-app-disable-autocad"),
            )
            .map(|entry| entry.bounds())
        })
        .expect("app disable switch");
    surface.simulate_click(disable_bounds.center(), Modifiers::default());
    settle(surface);

    let persisted = AppConfig::load_from(&config_path)
        .expect("app disable persisted")
        .mouse_gestures;
    assert_eq!(persisted.excluded_processes, vec!["autocad".to_owned()]);
    assert!(
        persisted
            .find_app_profile("autocad")
            .is_some_and(|p| p.disabled)
    );
    let mut synced_excluded = false;
    while let Ok(env) = endpoint.try_receive_command_for_contract_test() {
        if matches!(
            env.message,
            Message::PlatformCommand(PlatformCommand::MouseGestures(
                MouseGestureCommand::Configure(ref cfg)
            )) if cfg.excluded_processes == vec!["autocad".to_owned()]
        ) {
            synced_excluded = true;
        }
    }
    assert!(
        synced_excluded,
        "disabling app scene must sync excluded_processes to hook"
    );

    // Switch to Blacklist tab (tab 1) -> add blender.exe via Enter, verify synced, then remove it.
    manager.update(surface, |manager, cx| {
        manager.tab = 1;
        cx.notify();
    });
    settle(surface);
    assert!(
        surface
            .debug_bounds("mouse-gestures-blacklist-tab")
            .is_some()
    );
    let blacklist_input = surface.read(|cx| {
        manager
            .read(cx)
            .blacklist_input
            .clone()
            .expect("blacklist input mounted")
    });
    surface.update(|window, cx| {
        blacklist_input.update(cx, |input, cx| {
            input.set_value("Blender.exe", window, cx);
            cx.emit(InputEvent::PressEnter {
                secondary: false,
                shift: false,
            });
        });
    });
    settle(surface);
    let with_blender = AppConfig::load_from(&config_path)
        .expect("blacklist persisted")
        .mouse_gestures;
    assert!(
        with_blender
            .excluded_processes
            .contains(&"blender".to_owned())
            && with_blender
                .excluded_processes
                .contains(&"autocad".to_owned())
    );
    let remove_blender = surface
        .update(|window, _| {
            gpui_kit::base::test_support::find(
                window,
                &[],
                &gpui_kit::ElementId::from("mouse-gestures-blacklist-remove-blender"),
            )
            .map(|entry| entry.bounds())
        })
        .expect("remove blender blacklist button");
    surface.simulate_click(remove_blender.center(), Modifiers::default());
    settle(surface);
    let without_blender = AppConfig::load_from(&config_path)
        .expect("blacklist remove persisted")
        .mouse_gestures;
    assert_eq!(
        without_blender.excluded_processes,
        vec!["autocad".to_owned()]
    );

    // Switch to Settings tab (tab 2) and verify stroke width + stroke color swatch + threshold steppers persist.
    surface.simulate_resize(size(px(780.0), px(1120.0)));
    manager.update(surface, |manager, cx| {
        manager.tab = 2;
        cx.notify();
    });
    settle(surface);

    let stroke_inc = surface
        .update(|window, _| {
            gpui_kit::base::test_support::find(
                window,
                &[],
                &gpui_kit::ElementId::from("mouse-gestures-stroke-width-inc"),
            )
            .map(|entry| entry.bounds())
        })
        .expect("stroke width inc");
    surface.simulate_click(stroke_inc.center(), Modifiers::default());
    settle(surface);
    assert_eq!(
        AppConfig::load_from(&config_path)
            .expect("stroke width persisted")
            .mouse_gestures
            .stroke_width,
        5
    );

    let emerald_swatch = surface
        .update(|window, _| {
            gpui_kit::base::test_support::find(
                window,
                &[],
                &gpui_kit::ElementId::from("mg-valid-emerald"),
            )
            .map(|entry| entry.bounds())
        })
        .expect("emerald stroke swatch");
    surface.simulate_click(emerald_swatch.center(), Modifiers::default());
    settle(surface);
    assert_eq!(
        AppConfig::load_from(&config_path)
            .expect("stroke color persisted")
            .mouse_gestures
            .valid_stroke_color,
        "#10B981"
    );

    let threshold_inc = surface
        .update(|window, _| {
            gpui_kit::base::test_support::find(
                window,
                &[],
                &gpui_kit::ElementId::from("mouse-gestures-threshold-inc"),
            )
            .map(|entry| entry.bounds())
        })
        .expect("threshold inc");
    surface.simulate_click(threshold_inc.center(), Modifiers::default());
    settle(surface);
    assert_eq!(
        AppConfig::load_from(&config_path)
            .expect("threshold persisted")
            .mouse_gestures
            .threshold_dip,
        18
    );
}

#[gpui_kit::test]
fn mouse_gestures_manager_dialog_supports_preset_left_drag_and_live_hotkey_capture(
    cx: &mut TestAppContext,
) {
    let (manager, owner, endpoint, _dir, config_path, surface) = mount_manager(cx);
    while endpoint.try_receive_command_for_contract_test().is_ok() {}

    // Open Add Gesture dialog -> sets recording = true on PlatformHost.
    surface.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.open_binding_dialog(None, None, false, window, cx)
        })
    });
    settle(surface);
    assert!(surface.update(|window, cx| window.has_active_dialog(cx)));
    let mut saw_recording_on = false;
    while let Ok(env) = endpoint.try_receive_command_for_contract_test() {
        if matches!(
            env.message,
            Message::PlatformCommand(PlatformCommand::MouseGestures(
                MouseGestureCommand::Configure(ref cfg)
            )) if cfg.recording
        ) {
            saw_recording_on = true;
        }
    }
    assert!(
        saw_recording_on,
        "opening gesture dialog must pause global hook with recording=true"
    );

    // Switch to Left-Drag Recording tab and draw Right then Down with LEFT button -> "RD".
    manager.update(surface, |manager, cx| {
        manager.draft.as_mut().expect("draft").pattern_tab = 1;
        cx.notify();
    });
    settle(surface);

    let pad = surface
        .debug_bounds("mouse-gestures-recorder-pad")
        .expect("left-drag recorder pad");
    let start = point(pad.left() + px(24.0), pad.top() + px(20.0));
    let mid = point(start.x + px(56.0), start.y);
    let end = point(mid.x, mid.y + px(48.0));
    surface.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    surface.simulate_mouse_move(mid, Some(MouseButton::Left), Modifiers::default());
    surface.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
    surface.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    settle(surface);
    assert_eq!(
        surface.read(|cx| manager
            .read(cx)
            .draft
            .as_ref()
            .expect("active draft")
            .pattern
            .clone()),
        "RD"
    );

    // Click shortcut capture box and send real Ctrl+Shift+K keydown event.
    let capture_box = surface
        .debug_bounds("mouse-gestures-hotkey-capture")
        .expect("hotkey capture box");
    surface.simulate_mouse_down(
        capture_box.center(),
        MouseButton::Left,
        Modifiers::default(),
    );
    surface.simulate_mouse_up(
        capture_box.center(),
        MouseButton::Left,
        Modifiers::default(),
    );
    settle(surface);
    surface.simulate_event(KeyDownEvent {
        keystroke: Keystroke {
            modifiers: Modifiers {
                control: true,
                shift: true,
                ..Default::default()
            },
            key: "k".into(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    });
    settle(surface);
    surface.read(|cx| {
        let draft = manager.read(cx).draft.as_ref().expect("draft");
        assert_eq!(
            draft.shortcut_modifiers,
            vec!["Ctrl".to_owned(), "Shift".to_owned()]
        );
        assert_eq!(draft.shortcut_key, "K");
    });

    // Duplicate pattern ("L") is rejected without closing the dialog.
    surface.update(|window, cx| {
        let name_input = manager
            .read(cx)
            .draft
            .as_ref()
            .expect("draft")
            .name_input
            .clone();
        name_input.update(cx, |input, cx| input.set_value("自定义快捷键", window, cx));
        manager.update(cx, |manager, _| {
            manager.draft.as_mut().expect("draft").pattern = "L".into();
        });
    });
    confirm(surface);
    assert!(surface.update(|window, cx| window.has_active_dialog(cx)));
    assert!(surface.read(|cx| {
        manager
            .read(cx)
            .error
            .as_deref()
            .is_some_and(|err| err.contains("已被其他规则占用"))
    }));
    assert_eq!(
        surface.read(|cx| owner.read(cx).settings().bindings.len()),
        8
    );

    // Restore unused "RD" and confirm -> saves 9th rule with Ctrl+Shift+K, closes dialog, restores recording=false.
    manager.update(surface, |manager, _| {
        manager.draft.as_mut().expect("draft").pattern = "RD".into();
    });
    confirm(surface);
    assert!(!surface.update(|window, cx| window.has_active_dialog(cx)));
    assert!(surface.read(|cx| manager.read(cx).draft.is_none()));
    let saved = AppConfig::load_from(&config_path)
        .expect("saved new binding")
        .mouse_gestures;
    assert_eq!(saved.bindings.len(), 9);
    let created = saved
        .bindings
        .iter()
        .find(|b| b.pattern == "RD" && b.name == "自定义快捷键")
        .expect("saved RD binding");
    assert_eq!(created.action.summary(), "Ctrl+Shift+K");

    let mut saw_recording_off = false;
    while let Ok(env) = endpoint.try_receive_command_for_contract_test() {
        if matches!(
            env.message,
            Message::PlatformCommand(PlatformCommand::MouseGestures(
                MouseGestureCommand::Configure(ref cfg)
            )) if !cfg.recording
        ) {
            saw_recording_off = true;
        }
    }
    assert!(
        saw_recording_off,
        "closing gesture dialog must restore recording=false"
    );

    // Verify GPUI "back" -> "BrowserBack", OEM "=" capture, and dialog Copy -> Paste Action flow.
    let browser_back_ev = KeyDownEvent {
        keystroke: Keystroke {
            modifiers: Modifiers::default(),
            key: "back".into(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    };
    assert_eq!(
        dialog::capture_keystroke_to_shortcut(&browser_back_ev),
        Some((Vec::new(), "BrowserBack".to_owned()))
    );
    let zoom_in_ev = KeyDownEvent {
        keystroke: Keystroke {
            modifiers: Modifiers {
                control: true,
                ..Default::default()
            },
            key: "=".into(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    };
    assert_eq!(
        dialog::capture_keystroke_to_shortcut(&zoom_in_ev),
        Some((vec!["Ctrl".to_owned()], "=".to_owned()))
    );

    let saved_rd = created.clone();
    surface.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.copied_action = Some((
                "非常长的已复制手势动作名称测试".to_owned(),
                nxtools_core::GestureAction::shortcut(&["Ctrl"], "W"),
            ));
            manager.open_binding_dialog(
                Some(saved_rd.clone()),
                Some("msedge.exe".to_owned()),
                true,
                window,
                cx,
            );
        });
    });
    settle(surface);
    surface.update(|window, _| {
        let viewport = window.viewport_size();
        for id in [
            "mouse-gestures-dialog-copy-action",
            "mouse-gestures-dialog-paste-action",
            "mouse-gestures-dialog-revert-global",
            "mouse-gestures-dialog-submit",
        ] {
            let bounds = gpui_kit::base::test_support::find(window, &[], &id.into())
                .unwrap_or_else(|| panic!("dialog action {id} must exist"))
                .bounds();
            assert!(
                bounds.left() >= px(0.0)
                    && bounds.right() <= viewport.width
                    && bounds.top() >= px(0.0)
                    && bounds.bottom() <= viewport.height,
                "dialog action {id} must fit without clipping: {bounds:?} vs {viewport:?}"
            );
        }
    });
    surface.update(|window, cx| window.close_dialog(cx));
    settle(surface);

    // Open saved RD rule, copy its action, close, open new dialog, paste -> transfers Ctrl+Shift+K and name.
    surface.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.open_binding_dialog(Some(saved_rd), None, false, window, cx);
        });
    });
    settle(surface);
    let copy_id = surface.read(|cx| {
        manager
            .read(cx)
            .draft
            .as_ref()
            .expect("edit draft")
            .dialog_id
    });
    manager.update(surface, |manager, cx| {
        manager.copy_draft_action(copy_id, cx);
    });
    surface.update(|window, cx| window.close_dialog(cx));
    settle(surface);

    surface.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.open_binding_dialog(None, None, false, window, cx);
        });
    });
    settle(surface);
    let paste_id = surface.read(|cx| {
        manager
            .read(cx)
            .draft
            .as_ref()
            .expect("new draft")
            .dialog_id
    });
    surface.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.paste_copied_action_into_draft(paste_id, window, cx);
        });
    });
    settle(surface);
    surface.read(|cx| {
        let draft = manager.read(cx).draft.as_ref().expect("pasted draft");
        assert_eq!(
            draft.shortcut_modifiers,
            vec!["Ctrl".to_owned(), "Shift".to_owned()]
        );
        assert_eq!(draft.shortcut_key, "K");
        assert_eq!(draft.name_input.read(cx).value().as_str(), "自定义快捷键");
    });

    // Switch open dialog into freeform custom drawing mode, draw a diagonal stroke, and save it.
    manager.update(surface, |manager, cx| {
        let draft = manager.draft.as_mut().expect("draft");
        draft.pattern_tab = 1;
        draft.custom_mode = true;
        cx.notify();
    });
    settle(surface);
    let pad = surface
        .debug_bounds("mouse-gestures-recorder-pad")
        .expect("freeform pad");
    let p0 = point(pad.left() + px(20.0), pad.bottom() - px(14.0));
    let p1 = point(p0.x + px(32.0), p0.y - px(32.0));
    let p2 = point(p1.x + px(32.0), p1.y - px(32.0));
    surface.simulate_mouse_down(p0, MouseButton::Left, Modifiers::default());
    surface.simulate_mouse_move(p1, Some(MouseButton::Left), Modifiers::default());
    surface.simulate_mouse_move(p2, Some(MouseButton::Left), Modifiers::default());
    surface.simulate_mouse_up(p2, MouseButton::Left, Modifiers::default());
    settle(surface);
    surface.read(|cx| {
        let draft = manager.read(cx).draft.as_ref().expect("freeform draft");
        assert_eq!(draft.custom_points.len(), 32);
    });
    confirm(surface);
    assert!(!surface.update(|window, cx| window.has_active_dialog(cx)));
    let with_custom = AppConfig::load_from(&config_path)
        .expect("saved custom stroke")
        .mouse_gestures;
    assert_eq!(with_custom.bindings.len(), 10);
    assert!(
        with_custom
            .bindings
            .iter()
            .any(|b| b.is_custom_stroke() && b.custom_points.len() == 32),
        "saved freeform custom stroke must persist 32 normalized sample points"
    );
}

#[gpui_kit::test]
fn mouse_gestures_other_tools_card_renders_and_toggles_independently_of_configure_button(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().expect("tools card fixture");
    let config_path = directory.path().join("config.json");
    let config = AppConfig::default();
    config.save_to(&config_path).expect("save config");
    let (bridge, _endpoint) = nxtools_ipc::platform_bridge(32);
    let owner = cx.new(|_| {
        MouseGesturesApplication::new(
            Rc::new(bridge),
            config,
            config_path.clone(),
            WeakEntity::new_invalid(),
            WeakEntity::new_invalid(),
        )
    });
    cx.update(|cx| crate::tools::mouse_gestures::register(owner, cx));
    let notifications = cx.new(|_| NotificationCenter::default());
    let (_, surface) = cx.add_window_view(move |window, cx| {
        let main = cx.new(|cx| {
            MainWindow::new(
                WeakEntity::new_invalid(),
                WeakEntity::new_invalid(),
                WeakEntity::new_invalid(),
                MainWindowShellContext {
                    settings: None,
                    platform: None,
                    system_settings: Rc::new(RefCell::new(SystemSettings::default())),
                },
                notifications,
                window,
                cx,
            )
        });
        gpui_kit::base::Root::new(main, window, cx)
    });
    surface.simulate_resize(size(px(1060.0), px(650.0)));
    settle(surface);

    let tools_nav = surface
        .debug_bounds("main-module-其他工具")
        .expect("other tools nav");
    surface.simulate_click(tools_nav.center(), Modifiers::default());
    settle(surface);

    let card = surface
        .debug_bounds("tool-mouse-gestures-card")
        .expect("mouse gestures other-tools card");
    assert_eq!(
        card.size,
        size(
            px(crate::main_window::tools_page::TOOL_CARD_WIDTH),
            px(crate::main_window::tools_page::TOOL_CARD_HEIGHT),
        )
    );

    let card_switch = surface
        .debug_bounds("tool-mouse-gestures-switch")
        .expect("mouse gestures explicit switch");
    surface.simulate_click(card_switch.center(), Modifiers::default());
    settle(surface);
    assert!(surface.read(|cx| {
        crate::tools::mouse_gestures::current(cx)
            .expect("installed owner")
            .read(cx)
            .settings()
            .enabled
    }));
}
