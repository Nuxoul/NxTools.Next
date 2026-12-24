use super::*;
use gpui_kit::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, size};
use nxtools_core::{AppConfig, DesktopBasket, DesktopManagementSettings};
use std::{cell::RefCell, rc::Rc};

fn mount(
    cx: &mut TestAppContext,
) -> (
    Entity<DrawerView>,
    Entity<DesktopManagementApplication>,
    tempfile::TempDir,
    Uuid,
    nxtools_ipc::PlatformServerEndpoint,
    &mut VisualTestContext,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().expect("owned drawer fixture");
    let basket = Uuid::new_v4();
    let config = AppConfig {
        desktop_management: DesktopManagementSettings {
            enabled: true,
            auto_sync_desktop_shortcuts: true,
            baskets: vec![DesktopBasket {
                id: basket,
                name: "收纳筐完整名称".into(),
                directory: directory.path().to_path_buf(),
                display_device_name: "FIXTURE".into(),
                edge: DesktopEdge::Right,
                anchor: 0.5,
                panel_width: 360.0,
                panel_height: 320.0,
                layout: Default::default(),
                order: Vec::new(),
                auto_collapse_on_outside_click: true,
                auto_collapse_on_open: true,
                panel_opacity: 94,
                item_origins: Default::default(),
            }],
        },
        ..Default::default()
    };
    let (bridge, endpoint) = nxtools_ipc::platform_bridge(32);
    let owner = cx.new(|_| {
        DesktopManagementApplication::new(
            Rc::new(bridge),
            config,
            directory.path().join("config.json"),
            Vec::new(),
        )
    });
    owner.update(cx, |app, _| {
        app.snapshots.insert(
            basket,
            super::super::application::Snapshot {
                entries: (0..12)
                    .map(|index| Entry {
                        name: format!("item-{index}.txt"),
                        path: directory.path().join(format!("item-{index}.txt")),
                        is_directory: false,
                    })
                    .collect(),
                ..Default::default()
            },
        );
    });
    let slot = Rc::new(RefCell::new(None));
    let view_slot = slot.clone();
    let application = owner.downgrade();
    let (_, surface) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| DrawerView::new(application, basket, window, cx));
        *view_slot.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("production drawer");
    surface.simulate_resize(size(px(360.0), px(320.0)));
    view.update(surface, |view, cx| {
        view.set_presentation(
            true,
            point(px(328.0), px(100.0)),
            size(px(32.0), px(120.0)),
            cx,
        );
    });
    surface.run_until_parked();
    surface.refresh().expect("drawer frame");
    (view, owner, directory, basket, endpoint, surface)
}

#[gpui_kit::test]
fn drawer_production_cells_preserve_ctrl_shift_selection_and_page_budget(cx: &mut TestAppContext) {
    let (view, _owner, directory, _basket, _endpoint, surface) = mount(cx);
    let cell = |surface: &mut VisualTestContext, index| {
        let selector = match index {
            0 => "desktop-drawer-item-0",
            2 => "desktop-drawer-item-2",
            3 => "desktop-drawer-item-3",
            _ => panic!("unregistered fixture cell"),
        };
        surface
            .debug_bounds(selector)
            .expect("visible official cell")
            .center()
    };
    let first = cell(surface, 0);
    surface.simulate_click(first, Modifiers::default());
    let third = cell(surface, 2);
    surface.simulate_click(
        third,
        Modifiers {
            control: true,
            ..Default::default()
        },
    );
    surface.read(|cx| {
        let view = view.read(cx);
        assert_eq!(view.selected.len(), 2);
        assert!(view.selected.contains(&directory.path().join("item-0.txt")));
        assert!(view.selected.contains(&directory.path().join("item-2.txt")));
    });
    let fourth = cell(surface, 3);
    surface.simulate_click(
        fourth,
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    surface.read(|cx| {
        let view = view.read(cx);
        assert_eq!(view.selected.len(), 2);
        assert!(view.selected.contains(&directory.path().join("item-2.txt")));
        assert!(view.selected.contains(&directory.path().join("item-3.txt")));
    });
    let header = surface
        .debug_bounds("desktop-drawer-header")
        .expect("header");
    let viewport = surface
        .debug_bounds("desktop-drawer-viewport")
        .expect("page viewport");
    assert!(header.bottom() <= viewport.top());
    assert!(viewport.bottom() <= px(320.0));
    assert!(viewport.size.height > px(0.0));
    let footer = surface
        .debug_bounds("desktop-drawer-footer")
        .expect("page footer");
    assert!(viewport.bottom() <= footer.top());
    for selector in [
        "desktop-drawer-item-0",
        "desktop-drawer-item-1",
        "desktop-drawer-item-2",
        "desktop-drawer-item-3",
        "desktop-drawer-item-4",
        "desktop-drawer-item-5",
    ] {
        let cell = surface.debug_bounds(selector).expect("first page cell");
        assert!(cell.top() >= viewport.top() && cell.bottom() <= viewport.bottom());
        assert!(cell.left() >= viewport.left() && cell.right() <= viewport.right());
    }
    assert!(surface.debug_bounds("desktop-drawer-item-6").is_none());
}

#[gpui_kit::test]
fn drawer_four_edges_use_parent_local_tab_geometry_and_collapse_removes_panel(
    cx: &mut TestAppContext,
) {
    let (view, owner, _directory, basket, _endpoint, surface) = mount(cx);
    for (edge, collapsed_size) in [
        (DesktopEdge::Left, size(px(32.0), px(120.0))),
        (DesktopEdge::Right, size(px(32.0), px(120.0))),
        (DesktopEdge::Top, size(px(140.0), px(32.0))),
        (DesktopEdge::Bottom, size(px(140.0), px(32.0))),
    ] {
        owner.update(surface, |app, cx| {
            app.settings
                .baskets
                .iter_mut()
                .find(|item| item.id == basket)
                .expect("basket")
                .edge = edge;
            cx.notify();
        });
        surface.simulate_resize(size(px(360.0), px(320.0)));
        view.update(surface, |view, cx| {
            view.set_presentation(true, point(px(0.0), px(0.0)), collapsed_size, cx)
        });
        surface.run_until_parked();
        surface.refresh().expect("expanded edge frame");
        let panel = surface
            .debug_bounds("desktop-drawer-panel")
            .expect("full expanded panel");
        assert!(panel.size.width >= px(356.0));
        assert!(panel.size.height >= px(316.0));
        assert!(
            surface.update(|window, _| {
                gpui_kit::base::test_support::find(window, &[], &"desktop-drawer-tab".into())
                    .is_none()
            }),
            "expanded drawer must not render a duplicate floating tab button"
        );
        view.update(surface, |view, cx| {
            view.set_presentation(false, point(px(0.0), px(0.0)), collapsed_size, cx)
        });
        surface.simulate_resize(collapsed_size);
        surface.run_until_parked();
        surface.refresh().expect("collapsed edge frame");
        assert!(surface.debug_bounds("desktop-drawer-panel").is_none());
        let tab = surface
            .debug_bounds("desktop-drawer-tab-region")
            .expect("collapsed tab");
        assert!(tab.size.width <= collapsed_size.width && tab.size.width > px(0.0));
        assert!(tab.size.height <= collapsed_size.height && tab.size.height > px(0.0));
    }
}

#[gpui_kit::test]
fn drawer_owner_notification_can_write_back_without_a_view_lease(cx: &mut TestAppContext) {
    let (view, owner, _directory, basket, _endpoint, surface) = mount(cx);
    owner.update(surface, |app, cx| {
        app.snapshots.get_mut(&basket).expect("snapshot").error = Some("目录暂时无法读取".into());
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("error frame");
    assert!(surface.debug_bounds("desktop-drawer-list-error").is_some());
    assert!(surface.debug_bounds("desktop-drawer-empty").is_none());
    view.update(surface, |view, cx| {
        view.defer_owner(cx, |app, cx| {
            app.error = Some("文件操作未完成".into());
            cx.notify();
        })
    });
    surface.run_until_parked();
    assert_eq!(
        surface.read(|cx| owner.read(cx).error().map(str::to_owned)),
        Some("文件操作未完成".into())
    );
}

#[gpui_kit::test]
fn drawer_pressed_threshold_suppresses_click_and_ctrl_preserves_drag_selection(
    cx: &mut TestAppContext,
) {
    let (view, _owner, _directory, _basket, _endpoint, surface) = mount(cx);
    let cell = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("cell")
        .center();
    let control = Modifiers {
        control: true,
        ..Default::default()
    };
    surface.simulate_click(cell, Modifiers::default());
    surface.simulate_mouse_down(cell, MouseButton::Left, control);
    assert_eq!(surface.read(|cx| view.read(cx).selected.len()), 1);
    surface.simulate_mouse_up(cell, MouseButton::Left, control);
    assert!(surface.read(|cx| view.read(cx).selected.is_empty()));
    surface.simulate_mouse_down(cell, MouseButton::Left, Modifiers::default());
    surface.simulate_mouse_move(
        cell + point(px(4.0), px(0.0)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    assert!(surface.read(|cx| view.read(cx).press.is_some()));
    assert!(!surface.read(|cx| view.read(cx).suppress_click));
    surface.simulate_mouse_move(
        cell + point(px(6.0), px(0.0)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    assert!(surface.read(|cx| view.read(cx).press.is_none()));
    assert!(surface.read(|cx| view.read(cx).suppress_click));
    surface.simulate_mouse_up(
        cell + point(px(6.0), px(0.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
    assert_eq!(surface.read(|cx| view.read(cx).selected.len()), 1);
    surface.simulate_mouse_down(cell, MouseButton::Left, Modifiers::default());
    surface.simulate_mouse_move(cell + point(px(8.0), px(0.0)), None, Modifiers::default());
    assert!(surface.read(|cx| view.read(cx).press.is_none()));
    assert!(!surface.read(|cx| view.read(cx).suppress_click));
    surface.simulate_mouse_up(
        cell + point(px(8.0), px(0.0)),
        MouseButton::Left,
        Modifiers::default(),
    );
}

fn assert_selected(
    surface: &mut VisualTestContext,
    view: &Entity<DrawerView>,
    directory: &std::path::Path,
    indices: &[usize],
) {
    surface.read(|cx| {
        let expected: HashSet<_> = indices
            .iter()
            .map(|index| directory.join(format!("item-{index}.txt")))
            .collect();
        assert_eq!(view.read(cx).selected, expected);
    });
}

fn assert_open_target(endpoint: &nxtools_ipc::PlatformServerEndpoint, path: &std::path::Path) {
    let mut targets = Vec::new();
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        if let nxtools_protocol::Message::PlatformCommand(
            nxtools_protocol::PlatformCommand::OpenShellTarget(command),
        ) = envelope.message
        {
            assert_eq!(command.action, ShellOpenAction::Open);
            targets.push(command.target);
        }
    }
    assert_eq!(targets, vec![path.to_string_lossy().into_owned()]);
}

#[gpui_kit::test]
fn drawer_focused_keyboard_navigates_real_cells_and_reveals_selected_item(cx: &mut TestAppContext) {
    let (view, _owner, directory, _basket, endpoint, surface) = mount(cx);
    endpoint.set_connected_for_contract_test(true);
    let first = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("first cell");
    let second = surface
        .debug_bounds("desktop-drawer-item-1")
        .expect("second cell");
    let fourth = surface
        .debug_bounds("desktop-drawer-item-3")
        .expect("next row");
    assert_eq!(first.top(), second.top());
    assert!(fourth.top() >= first.bottom());
    surface.simulate_click(first.center(), Modifiers::default());
    for (key, selected) in [("right", 1), ("down", 4), ("left", 3), ("up", 0)] {
        surface.simulate_keystrokes(key);
        assert_selected(surface, &view, directory.path(), &[selected]);
    }
    surface.simulate_keystrokes("shift-right");
    assert_selected(surface, &view, directory.path(), &[0, 1]);
    surface.simulate_keystrokes("end");
    surface.run_until_parked();
    surface.refresh().expect("keyboard reveal frame");
    assert_selected(surface, &view, directory.path(), &[11]);
    let viewport = surface
        .debug_bounds("desktop-drawer-viewport")
        .expect("viewport");
    let last = surface
        .debug_bounds("desktop-drawer-item-11")
        .expect("revealed final cell");
    assert!(last.top() >= viewport.top());
    assert!(last.bottom() <= viewport.bottom());
    assert!(last.left() >= viewport.left() && last.right() <= viewport.right());
    assert_eq!(surface.read(|cx| view.read(cx).page), 1);
    assert!(surface.debug_bounds("desktop-drawer-item-0").is_none());
    surface.simulate_keystrokes("home");
    surface.run_until_parked();
    surface.refresh().expect("keyboard return frame");
    assert_selected(surface, &view, directory.path(), &[0]);
    let first = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("revealed first cell");
    assert!(first.top() >= viewport.top() && first.bottom() <= viewport.bottom());
    assert_eq!(surface.read(|cx| view.read(cx).page), 0);
    assert!(surface.debug_bounds("desktop-drawer-item-11").is_none());
    surface.simulate_keystrokes("ctrl-a");
    assert_selected(
        surface,
        &view,
        directory.path(),
        &(0..12).collect::<Vec<_>>(),
    );
    surface.simulate_keystrokes("right");
    assert_selected(surface, &view, directory.path(), &[1]);
    surface.simulate_keystrokes("enter");
    surface.run_until_parked();
    assert_open_target(&endpoint, &directory.path().join("item-1.txt"));
}

#[gpui_kit::test]
fn drawer_keyboard_does_not_replace_official_button_enter(cx: &mut TestAppContext) {
    let (view, _owner, directory, _basket, endpoint, surface) = mount(cx);
    endpoint.set_connected_for_contract_test(true);
    let first = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("first cell");
    surface.simulate_click(first.center(), Modifiers::default());
    let directory_button_focused = |surface: &mut VisualTestContext| {
        surface.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .any(|node| {
                    node.path().last() == Some(&"desktop-drawer-directory".into())
                        && node.focused() == Some(true)
                })
        })
    };
    for _ in 0..8 {
        if directory_button_focused(surface) {
            break;
        }
        surface.simulate_keystrokes("tab");
        surface.run_until_parked();
        surface.refresh().expect("official button focus frame");
    }
    assert!(
        directory_button_focused(surface),
        "official directory Button receives Tab focus"
    );
    surface.simulate_keystrokes("end");
    surface.simulate_keystrokes("ctrl-a");
    assert_selected(surface, &view, directory.path(), &[0]);
    surface.simulate_keystrokes("enter");
    surface.simulate_event(gpui_kit::KeyUpEvent {
        keystroke: gpui_kit::Keystroke::parse("enter").expect("Enter"),
    });
    surface.run_until_parked();
    assert_open_target(&endpoint, directory.path());
}

#[gpui_kit::test]
fn drawer_external_offer_leave_cancel_and_rejected_drop_clear_hover_without_pointer_motion(
    cx: &mut TestAppContext,
) {
    let (view, _owner, directory, _basket, _endpoint, surface) = mount(cx);
    let position = surface
        .debug_bounds("desktop-drawer-tab-region")
        .expect("tab")
        .center();
    for submit in [false, true] {
        surface.simulate_event(gpui_kit::FileDropEvent::Entered {
            position,
            paths: ExternalPaths([directory.path().join("offer.txt")].into_iter().collect()),
        });
        surface.run_until_parked();
        assert!(surface.read(|cx| view.read(cx).drag_over));
        if submit {
            surface.simulate_event(gpui_kit::FileDropEvent::Submit { position });
        } else {
            surface.simulate_event(gpui_kit::FileDropEvent::Exited);
        }
        surface.run_until_parked();
        assert!(!surface.read(|cx| view.read(cx).drag_over));
        if !submit {
            assert!(!surface.read(|cx| view.read(cx).inside));
        }
        surface.simulate_event(gpui_kit::FileDropEvent::Ended);
        surface.run_until_parked();
        assert!(!surface.read(|cx| view.read(cx).drag_over));
    }
}

#[gpui_kit::test]
fn drawer_held_pointer_sends_one_native_move_offer_and_immediate_terminal_is_deferred_safe(
    cx: &mut TestAppContext,
) {
    let (view, owner, directory, _basket, endpoint, surface) = mount(cx);
    let source = directory.path().join("item-0.txt");
    std::fs::write(&source, b"owned gesture content").expect("owned source");
    surface.update(|window, cx| {
        crate::ui::material::runtime::set_test_window_handle(window.window_handle(), 9001, cx)
    });
    endpoint.set_connected_for_contract_test(true);
    let cell = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("real item hit target")
        .center();
    surface.simulate_mouse_down(cell, MouseButton::Left, Modifiers::default());
    surface.simulate_mouse_move(
        cell + point(px(6.), px(0.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    let mut offers = Vec::new();
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        if let nxtools_protocol::Message::PlatformCommand(
            nxtools_protocol::PlatformCommand::BeginFileDrag(command),
        ) = envelope.message
        {
            offers.push((envelope.id, command));
        }
    }
    assert_eq!(
        offers.len(),
        1,
        "one native enqueue in the held-pointer turn"
    );
    let (token, command) = offers.pop().expect("native offer");
    assert_eq!(command.paths, vec![source.to_string_lossy().into_owned()]);
    assert!(command.prefer_move);
    assert_eq!(command.source_window_handle, 9001);
    surface.run_until_parked();
    assert_eq!(
        surface.read(|cx| owner.read(cx).drag_token(std::slice::from_ref(&source))),
        Some(token)
    );
    owner.update(surface, |owner, cx| {
        owner.handle(
            nxtools_ipc::PlatformNotification::CommandResult {
                correlation_id: token,
                result: nxtools_protocol::PlatformCommandResult {
                    success: true,
                    error: None,
                    native_error_code: None,
                    data: None,
                },
            },
            cx,
        )
    });
    surface.run_until_parked();
    assert_eq!(
        surface.read(|cx| owner.read(cx).drag_token(std::slice::from_ref(&source))),
        None
    );
    assert!(surface.read(|cx| view.read(cx).suppress_click));
    assert_eq!(
        std::fs::read(source).expect("source retained"),
        b"owned gesture content"
    );
    surface.simulate_mouse_up(
        cell + point(px(6.), px(0.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        assert!(!matches!(
            envelope.message,
            nxtools_protocol::Message::PlatformCommand(
                nxtools_protocol::PlatformCommand::BeginFileDrag(_)
                    | nxtools_protocol::PlatformCommand::OpenShellTarget(_)
            )
        ));
    }
}

fn wheel(surface: &mut VisualTestContext, x: f32, y: f32) {
    let position = surface
        .debug_bounds("desktop-drawer-viewport")
        .expect("page viewport")
        .center();
    surface.simulate_event(gpui_kit::ScrollEvent {
        position,
        delta: gpui_kit::ScrollDelta::Lines(point(x, y)),
        ..Default::default()
    });
    surface.run_until_parked();
    surface.refresh().expect("wheel page frame");
}

#[gpui_kit::test]
fn drawer_real_wheel_pages_burst_clamp_partial_page_and_actual_bounds(cx: &mut TestAppContext) {
    let (view, owner, _directory, basket, _endpoint, surface) = mount(cx);
    owner.update(surface, |app, cx| {
        app.snapshots
            .get_mut(&basket)
            .expect("current basket snapshot")
            .entries
            .truncate(8);
        cx.notify();
    });
    surface.run_until_parked();
    wheel(surface, 0., -1.);
    assert_eq!(surface.read(|cx| view.read(cx).page), 1);
    assert!(surface.debug_bounds("desktop-drawer-item-0").is_none());
    let viewport = surface
        .debug_bounds("desktop-drawer-viewport")
        .expect("current page viewport");
    for selector in ["desktop-drawer-item-6", "desktop-drawer-item-7"] {
        let cell = surface.debug_bounds(selector).expect("partial last page");
        assert!(cell.top() >= viewport.top() && cell.bottom() <= viewport.bottom());
        assert!(cell.left() >= viewport.left() && cell.right() <= viewport.right());
    }
    wheel(surface, 0., 1.);
    assert_eq!(
        surface.read(|cx| view.read(cx).page),
        1,
        "one change per burst"
    );
    std::thread::sleep(std::time::Duration::from_millis(200));
    wheel(surface, 0., -1.);
    assert_eq!(surface.read(|cx| view.read(cx).page), 1, "last-page clamp");
    std::thread::sleep(std::time::Duration::from_millis(200));
    wheel(surface, 1., 0.);
    assert_eq!(
        surface.read(|cx| view.read(cx).page),
        0,
        "horizontal previous"
    );
    std::thread::sleep(std::time::Duration::from_millis(200));
    wheel(surface, 0., 1.);
    assert_eq!(surface.read(|cx| view.read(cx).page), 0, "first-page clamp");
    surface.simulate_resize(size(px(240.), px(210.)));
    surface.run_until_parked();
    surface.refresh().expect("constrained page frame");
    let layout = surface.read(|cx| view.read(cx).page_layout);
    assert!(layout.columns < 3 || layout.rows < 2);
    let viewport = surface
        .debug_bounds("desktop-drawer-viewport")
        .expect("constrained page viewport");
    let first = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("first constrained cell");
    assert!(first.right() <= viewport.right() && first.bottom() <= viewport.bottom());
    assert_eq!(
        surface.read(|cx| owner.read(cx).settings().baskets[0].layout.columns),
        3
    );
}

#[gpui_kit::test]
fn drawer_keyboard_crosses_pages_preserving_ctrl_and_shift_paths(cx: &mut TestAppContext) {
    let (view, _owner, directory, _basket, _endpoint, surface) = mount(cx);
    let first = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("first selectable cell")
        .center();
    surface.simulate_click(first, Modifiers::default());
    surface.simulate_keystrokes("pagedown");
    surface.run_until_parked();
    surface.refresh().expect("keyboard next-page frame");
    assert_eq!(surface.read(|cx| view.read(cx).page), 1);
    assert_selected(surface, &view, directory.path(), &[0]);
    let seventh = surface
        .debug_bounds("desktop-drawer-item-6")
        .expect("first cell on next page")
        .center();
    surface.simulate_click(
        seventh,
        Modifiers {
            control: true,
            ..Default::default()
        },
    );
    assert_selected(surface, &view, directory.path(), &[0, 6]);
    surface.simulate_keystrokes("shift-left");
    surface.run_until_parked();
    surface.refresh().expect("cross-page selection frame");
    assert_eq!(surface.read(|cx| view.read(cx).page), 0);
    assert_selected(surface, &view, directory.path(), &[5, 6]);
    surface.simulate_keystrokes("ctrl-right");
    assert_selected(surface, &view, directory.path(), &[5, 6]);
    assert_eq!(surface.read(|cx| view.read(cx).page), 1);
    surface.simulate_keystrokes("pageup");
    assert_eq!(surface.read(|cx| view.read(cx).page), 0);
}

#[gpui_kit::test]
fn drawer_page_motion_is_finite_reduced_and_cancelled_by_snapshot_or_collapse(
    cx: &mut TestAppContext,
) {
    let (view, owner, _directory, basket, _endpoint, surface) = mount(cx);
    wheel(surface, 0., -1.);
    assert!(surface.read(|cx| view.read(cx).page_transition.is_none()));
    assert!(surface.read(|cx| view.read(cx).page_timer.is_none()));
    surface.update(|_, cx| {
        cx.set_global(crate::ui::motion::UiMotionPreference::Known {
            reduced_motion: false,
        })
    });
    surface.run_until_parked();
    view.update(surface, |view, cx| view.change_page(0, cx));
    surface.refresh().expect("animated page frame");
    assert!(surface.read(|cx| view.read(cx).page_transition.is_some()));
    assert!(surface.debug_bounds("desktop-drawer-old-page").is_some());
    surface.run_until_parked();
    surface
        .executor()
        .advance_clock(std::time::Duration::from_millis(200));
    surface.run_until_parked();
    surface.refresh().expect("completed page frame");
    assert!(surface.read(|cx| view.read(cx).page_transition.is_none()));
    surface.refresh().expect("settled page frame");
    assert!(
        surface.debug_bounds("desktop-drawer-old-page").is_none(),
        "settled refresh cannot replay"
    );
    view.update(surface, |view, cx| view.change_page(1, cx));
    owner.update(surface, |app, cx| {
        app.snapshots
            .get_mut(&basket)
            .expect("current basket snapshot")
            .generation += 1;
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("new snapshot frame");
    assert!(surface.read(|cx| view.read(cx).page_transition.is_none()));
    view.update(surface, |view, cx| view.change_page(0, cx));
    surface.update(|_, cx| {
        cx.set_global(crate::ui::motion::UiMotionPreference::Known {
            reduced_motion: true,
        })
    });
    surface.run_until_parked();
    surface.refresh().expect("reduced-motion frame");
    assert!(surface.read(|cx| view.read(cx).page_transition.is_none()));
    assert!(surface.read(|cx| view.read(cx).page_timer.is_none()));
    surface.update(|_, cx| {
        cx.set_global(crate::ui::motion::UiMotionPreference::Known {
            reduced_motion: false,
        })
    });
    view.update(surface, |view, cx| {
        view.change_page(1, cx);
        view.set_presentation(false, point(px(0.), px(0.)), size(px(160.), px(32.)), cx);
    });
    assert!(surface.read(|cx| view.read(cx).page_transition.is_none()));
    assert!(surface.read(|cx| view.read(cx).page_timer.is_none()));
}

#[gpui_kit::test]
fn drawer_later_page_native_drag_freezes_full_multiselection_vector(cx: &mut TestAppContext) {
    let (view, _owner, directory, _basket, endpoint, surface) = mount(cx);
    for index in [0, 6] {
        std::fs::write(directory.path().join(format!("item-{index}.txt")), b"owned")
            .expect("owned drag fixture");
    }
    let first = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("first drag selection cell")
        .center();
    surface.simulate_click(first, Modifiers::default());
    wheel(surface, 0., -1.);
    surface.update(|window, cx| {
        crate::ui::material::runtime::set_test_window_handle(window.window_handle(), 9001, cx)
    });
    endpoint.set_connected_for_contract_test(true);
    let later = surface
        .debug_bounds("desktop-drawer-item-6")
        .expect("later-page drag cell")
        .center();
    surface.simulate_mouse_down(
        later,
        MouseButton::Left,
        Modifiers {
            control: true,
            ..Default::default()
        },
    );
    surface.simulate_mouse_move(
        later + point(px(6.), px(0.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    let mut offers = Vec::new();
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        if let nxtools_protocol::Message::PlatformCommand(
            nxtools_protocol::PlatformCommand::BeginFileDrag(command),
        ) = envelope.message
        {
            offers.push(command.paths);
        }
    }
    assert_eq!(
        offers,
        vec![vec![
            directory
                .path()
                .join("item-0.txt")
                .to_string_lossy()
                .into_owned(),
            directory
                .path()
                .join("item-6.txt")
                .to_string_lossy()
                .into_owned()
        ]]
    );
    assert_selected(surface, &view, directory.path(), &[0, 6]);
}

#[gpui_kit::test]
fn drawer_official_pagination_buttons_share_the_page_owner_without_changing_selection(
    cx: &mut TestAppContext,
) {
    let (view, _owner, directory, _basket, _endpoint, surface) = mount(cx);
    let first = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("first selection cell")
        .center();
    surface.simulate_click(first, Modifiers::default());
    for (button, expected) in [("next", 1), ("prev", 0)] {
        let bounds = surface.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|node| node.path().last() == Some(&button.into()))
                .expect("official Pagination navigation Button")
                .bounds()
        });
        let footer = surface
            .debug_bounds("desktop-drawer-footer")
            .expect("page control footer");
        assert!(bounds.top() >= footer.top() && bounds.bottom() <= footer.bottom());
        surface.simulate_click(bounds.center(), Modifiers::default());
        surface.run_until_parked();
        surface.refresh().expect("page-button frame");
        assert_eq!(surface.read(|cx| view.read(cx).page), expected);
        assert_selected(surface, &view, directory.path(), &[0]);
    }
}

#[gpui_kit::test]
fn drawer_outgoing_page_is_passive_and_settings_retirement_cancel_its_timer(
    cx: &mut TestAppContext,
) {
    let (view, owner, directory, basket, endpoint, surface) = mount(cx);
    let first = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("initial selected cell")
        .center();
    surface.simulate_click(first, Modifiers::default());
    surface.update(|_, cx| {
        cx.set_global(crate::ui::motion::UiMotionPreference::Known {
            reduced_motion: false,
        })
    });
    surface.run_until_parked();
    view.update(surface, |view, cx| view.change_page(1, cx));
    surface.refresh().expect("outgoing page frame");
    let old = surface
        .debug_bounds("desktop-drawer-old-item-1")
        .expect("outgoing cell");
    surface.simulate_mouse_down(old.center(), MouseButton::Left, Modifiers::default());
    surface.simulate_mouse_move(
        old.center() + point(px(6.), px(0.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    surface.simulate_mouse_up(old.center(), MouseButton::Left, Modifiers::default());
    assert_selected(surface, &view, directory.path(), &[0]);
    assert!(surface.read(|cx| view.read(cx).press.is_none()));
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        assert!(!matches!(
            envelope.message,
            nxtools_protocol::Message::PlatformCommand(
                nxtools_protocol::PlatformCommand::BeginFileDrag(_)
                    | nxtools_protocol::PlatformCommand::OpenShellTarget(_)
            )
        ));
    }
    owner.update(surface, |app, cx| {
        app.settings
            .baskets
            .iter_mut()
            .find(|item| item.id == basket)
            .expect("current basket settings")
            .layout
            .columns = 2;
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("changed layout frame");
    assert!(surface.read(|cx| view.read(cx).page_transition.is_none()));
    assert!(surface.read(|cx| view.read(cx).page_timer.is_none()));
    view.update(surface, |view, cx| view.change_page(0, cx));
    assert!(surface.read(|cx| view.read(cx).page_timer.is_some()));
    owner.update(surface, |app, cx| {
        app.settings.baskets.retain(|item| item.id != basket);
        cx.notify();
    });
    surface.run_until_parked();
    assert!(surface.read(|cx| view.read(cx).page_transition.is_none()));
    assert!(surface.read(|cx| view.read(cx).page_timer.is_none()));
}

#[gpui_kit::test]
fn drawer_shell_icon_demand_follows_visible_page_not_directory_prefix(cx: &mut TestAppContext) {
    let (_view, owner, directory, _basket, endpoint, surface) = mount(cx);
    endpoint.set_connected_for_contract_test(true);
    wheel(surface, 0., -1.);
    let drain_icons = || {
        let mut requests = Vec::new();
        while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
            if let nxtools_protocol::Message::PlatformCommand(
                nxtools_protocol::PlatformCommand::ExtractShellIcon(command),
            ) = envelope.message
            {
                requests.push((envelope.id, command.target));
            }
        }
        requests
    };
    let mut requests = drain_icons();
    assert_eq!(requests.len(), 4, "initial Shell icon extraction slots");
    let icon = directory.path().join("owned-icon.png");
    std::fs::write(&icon, crate::icons::ONE_PIXEL_PNG).expect("icon fixture");
    for correlation_id in [requests[0].0, requests[1].0] {
        owner.update(surface, |app, cx| {
            app.handle(
                nxtools_ipc::PlatformNotification::CommandResult {
                    correlation_id,
                    result: nxtools_protocol::PlatformCommandResult {
                        success: true,
                        error: None,
                        native_error_code: None,
                        data: Some(icon.to_string_lossy().into_owned()),
                    },
                },
                cx,
            );
        });
        surface.run_until_parked();
        surface.refresh().expect("refill visible icon demand");
        let refill = drain_icons();
        assert_eq!(refill.len(), 1, "one request per released slot");
        requests.extend(refill);
    }
    let targets: Vec<_> = requests.into_iter().map(|(_, target)| target).collect();
    assert_eq!(
        targets,
        (6..12)
            .map(|index| directory
                .path()
                .join(format!("item-{index}.txt"))
                .to_string_lossy()
                .into_owned())
            .collect::<Vec<_>>()
    );
}

#[gpui_kit::test]
fn drawer_default_360x320_empty_and_single_page_layout_has_no_dead_column_or_clipping(
    cx: &mut TestAppContext,
) {
    let (_view, owner, directory, basket, _endpoint, surface) = mount(cx);
    owner.update(surface, |app, cx| {
        app.snapshots
            .get_mut(&basket)
            .expect("snapshot")
            .entries
            .clear();
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("empty 360x320 frame");
    let header = surface
        .debug_bounds("desktop-drawer-header")
        .expect("single-row header");
    let viewport = surface
        .debug_bounds("desktop-drawer-viewport")
        .expect("empty viewport");
    let empty = surface
        .debug_bounds("desktop-drawer-empty")
        .expect("empty state inside viewport");
    assert!(
        header.size.height <= px(44.0),
        "header must stay one compact row: {header:?}"
    );
    assert!(
        header.size.width >= px(356.0),
        "panel must use full 360px width without a dead tab column: {header:?}"
    );
    assert!(empty.top() >= viewport.top() && empty.bottom() <= viewport.bottom());
    assert!(
        empty.size.height >= px(200.0),
        "empty dropzone must fill the viewport without 35% height clipping: {empty:?}"
    );
    assert!(
        surface.debug_bounds("desktop-drawer-footer").is_none(),
        "empty drawer must not show a redundant 1/1 pagination footer"
    );
    surface.update(|window, _| {
        for action in [
            "desktop-drawer-refresh",
            "desktop-drawer-directory",
            "desktop-drawer-settings",
            "desktop-drawer-pin",
            "desktop-drawer-collapse",
        ] {
            let bounds = gpui_kit::base::test_support::find(window, &[], &action.into())
                .unwrap_or_else(|| panic!("header action {action} exists"))
                .bounds();
            assert!(
                bounds.left() >= header.left()
                    && bounds.right() <= header.right()
                    && bounds.top() >= header.top()
                    && bounds.bottom() <= header.bottom(),
                "action {action} must fit inside the single-row header: {bounds:?} vs {header:?}"
            );
        }
    });
    owner.update(surface, |app, cx| {
        app.snapshots.get_mut(&basket).expect("snapshot").entries = (0..6)
            .map(|index| Entry {
                name: format!("app-{index}.lnk"),
                path: directory.path().join(format!("app-{index}.lnk")),
                is_directory: false,
            })
            .collect();
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("single-page 3x2 frame");
    assert!(surface.debug_bounds("desktop-drawer-footer").is_none());
    for selector in [
        "desktop-drawer-item-0",
        "desktop-drawer-item-1",
        "desktop-drawer-item-2",
        "desktop-drawer-item-3",
        "desktop-drawer-item-4",
        "desktop-drawer-item-5",
    ] {
        assert!(
            surface.debug_bounds(selector).is_some(),
            "all 6 items of the default 3x2 grid must fit at 360x320: missing {selector}"
        );
    }
    owner.update(surface, |app, cx| {
        app.snapshots
            .get_mut(&basket)
            .expect("snapshot")
            .entries
            .push(Entry {
                name: "app-6.lnk".into(),
                path: directory.path().join("app-6.lnk"),
                is_directory: false,
            });
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("multi-page frame");
    assert!(
        surface.debug_bounds("desktop-drawer-footer").is_some(),
        "pagination footer must appear once items exceed one page"
    );
}

#[gpui_kit::test]
fn drawer_slide_offsets_and_resize_handles_follow_docked_edge(cx: &mut TestAppContext) {
    let viewport = size(px(360.0), px(320.0));
    assert_eq!(
        drawer_slide_offset(DesktopEdge::Right, viewport, 1.0),
        (px(360.0), px(0.0))
    );
    assert_eq!(
        drawer_slide_offset(DesktopEdge::Left, viewport, 1.0),
        (px(-360.0), px(0.0))
    );
    assert_eq!(
        drawer_slide_offset(DesktopEdge::Top, viewport, 1.0),
        (px(0.0), px(-320.0))
    );
    assert_eq!(
        drawer_slide_offset(DesktopEdge::Bottom, viewport, 1.0),
        (px(0.0), px(320.0))
    );
    assert_eq!(
        drawer_slide_offset(DesktopEdge::Right, viewport, 0.0),
        (px(0.0), px(0.0))
    );

    let (_view, owner, _directory, basket, _endpoint, surface) = mount(cx);
    // Default mount is docked Right: Left/Top/Bottom/TopLeft/BottomLeft handles exist;
    // Right-edge handles do NOT exist so the screen-docked edge remains glued.
    for present in [
        "desktop-drawer-resize-left",
        "desktop-drawer-resize-top",
        "desktop-drawer-resize-bottom",
        "desktop-drawer-resize-top-left",
        "desktop-drawer-resize-bottom-left",
    ] {
        assert!(
            surface.debug_bounds(present).is_some(),
            "right-docked drawer must expose interior resize handle {present}"
        );
    }
    for absent in [
        "desktop-drawer-resize-right",
        "desktop-drawer-resize-top-right",
        "desktop-drawer-resize-bottom-right",
    ] {
        assert!(
            surface.debug_bounds(absent).is_none(),
            "right-docked drawer must not expose screen-edge handle {absent}"
        );
    }
    // Switching to Left edge flips the exposed handles.
    owner.update(surface, |app, cx| {
        app.settings
            .baskets
            .iter_mut()
            .find(|item| item.id == basket)
            .expect("basket")
            .edge = DesktopEdge::Left;
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("left-docked resize frame");
    assert!(
        surface
            .debug_bounds("desktop-drawer-resize-right")
            .is_some()
    );
    assert!(surface.debug_bounds("desktop-drawer-resize-left").is_none());
}

#[gpui_kit::test]
fn drawer_settings_button_opens_panel_and_wide_drawer_keeps_compact_tiles(cx: &mut TestAppContext) {
    let (view, owner, directory, basket, _endpoint, surface) = mount(cx);
    // Persist initial config and create a real file so Preferences edits merge and refresh cleanly.
    let initial_config = AppConfig {
        desktop_management: surface.read(|cx| owner.read(cx).settings().clone()),
        ..Default::default()
    };
    initial_config
        .save_to(&directory.path().join("config.json"))
        .expect("initial config");
    std::fs::write(directory.path().join("ProxyBridge.lnk"), b"").expect("shortcut file");
    // Wide drawer (640x300) must auto-flow columns and keep each tile compact instead of
    // stretching a single tile across the panel.
    surface.simulate_resize(size(px(640.0), px(300.0)));
    surface.run_until_parked();
    surface.refresh().expect("wide drawer frame");
    let wide_viewport = surface
        .debug_bounds("desktop-drawer-viewport")
        .expect("wide viewport");
    let wide_cell = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("first wide cell");
    assert!(
        wide_cell.size.width <= px(102.0) && wide_cell.size.height <= px(92.0),
        "wide drawer must not stretch tiles into giant slabs: {wide_cell:?}"
    );
    let cols = surface.read(|cx| view.read(cx).page_layout.columns);
    assert!(cols >= 5);
    let last_selector = match cols - 1 {
        4 => "desktop-drawer-item-4",
        5 => "desktop-drawer-item-5",
        6 => "desktop-drawer-item-6",
        7 => "desktop-drawer-item-7",
        other => panic!("unexpected wide column index {other}"),
    };
    let row_last = surface
        .debug_bounds(last_selector)
        .expect("last cell in first row");
    let left_gap = wide_cell.left() - wide_viewport.left();
    let right_gap = wide_viewport.right() - row_last.right();
    assert!(
        (left_gap - right_gap).abs() <= px(1.5),
        "drawer tile grid must be horizontally centered inside viewport: left={left_gap:?}, right={right_gap:?}"
    );

    // Shortcut suffix .lnk/.url is stripped in display labels while regular files stay intact.
    assert_eq!(
        display_entry_name(&Entry {
            name: "ProxyBridge.lnk".into(),
            path: directory.path().join("ProxyBridge.lnk"),
            is_directory: false,
        }),
        "ProxyBridge"
    );
    assert_eq!(
        display_entry_name(&Entry {
            name: "notes.txt".into(),
            path: directory.path().join("notes.txt"),
            is_directory: false,
        }),
        "notes.txt"
    );

    // Click the in-panel settings toggle button in the header.
    let settings_btn = surface.update(|window, _| {
        gpui_kit::base::test_support::find(window, &[], &"desktop-drawer-settings".into())
            .expect("header settings button")
            .bounds()
    });
    surface.simulate_click(settings_btn.center(), Modifiers::default());
    surface.run_until_parked();
    surface.refresh().expect("settings open frame");
    assert!(surface.read(|cx| view.read(cx).settings_open));
    assert!(
        surface
            .debug_bounds("desktop-drawer-settings-panel")
            .is_some(),
        "clicking settings toggle must open the in-panel settings view"
    );

    // Selecting Small tile size and stepping panel width/height inside the drawer's own
    // settings panel persists directly without requiring an external management dialog.
    let small_btn = surface.update(|window, _| {
        gpui_kit::base::test_support::find(window, &[], &"desktop-drawer-tile-small".into())
            .expect("small tile option")
            .bounds()
    });
    surface.simulate_click(small_btn.center(), Modifiers::default());
    surface.run_until_parked();
    assert_eq!(
        surface.read(|cx| owner.read(cx).settings().baskets[0].layout.tile_size),
        nxtools_core::DesktopTileSize::Small
    );
    surface.refresh().expect("settings after tile size");
    let width_inc = surface.update(|window, _| {
        gpui_kit::base::test_support::find(window, &[], &"desktop-drawer-pref-width-inc".into())
            .expect("panel width increment button")
            .bounds()
    });
    surface.simulate_click(width_inc.center(), Modifiers::default());
    surface.run_until_parked();
    assert_eq!(
        surface.read(|cx| owner.read(cx).settings().baskets[0].panel_width),
        400.0
    );

    // Closing settings returns to the item grid with smaller tiles, and the pinned footer stays visible.
    surface.refresh().expect("settings updated frame");
    let viewport = surface
        .debug_bounds("desktop-drawer-viewport")
        .expect("settings viewport");
    let done_btn = surface.update(|window, _| {
        gpui_kit::base::test_support::find(window, &[], &"desktop-drawer-pref-done".into())
            .expect("done button")
            .bounds()
    });
    assert!(
        done_btn.bottom() <= viewport.bottom(),
        "pinned Done button must stay visible inside drawer viewport: {done_btn:?} vs {viewport:?}"
    );
    surface.simulate_click(done_btn.center(), Modifiers::default());
    surface.run_until_parked();
    surface.refresh().expect("small tiles frame");
    assert!(!surface.read(|cx| view.read(cx).settings_open));
    let small_cell = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("small tile cell");
    assert!(
        small_cell.size.width < wide_cell.size.width,
        "Small tile size must reduce rendered cell width: {small_cell:?} vs {wide_cell:?}"
    );
    let _ = basket;
}

#[gpui_kit::test]
fn drawer_settings_clicks_never_flash_busy_status_or_shift_layout_and_coalesce_rapid_edits(
    cx: &mut TestAppContext,
) {
    let (view, owner, directory, _basket, _endpoint, surface) = mount(cx);
    let initial_config = AppConfig {
        desktop_management: surface.read(|cx| owner.read(cx).settings().clone()),
        ..Default::default()
    };
    initial_config
        .save_to(&directory.path().join("config.json"))
        .expect("initial config");

    // Open in-panel settings.
    let settings_btn = surface.update(|window, _| {
        gpui_kit::base::test_support::find(window, &[], &"desktop-drawer-settings".into())
            .expect("header settings button")
            .bounds()
    });
    surface.simulate_click(settings_btn.center(), Modifiers::default());
    surface.run_until_parked();
    surface.refresh().expect("settings open frame");

    let panel_before = surface
        .debug_bounds("desktop-drawer-settings-panel")
        .expect("settings panel before click");

    // Click tile-size toggle and immediately inspect the in-flight frame (before background
    // config save settles): the busy status banner must NOT appear, the settings panel must
    // NOT shift vertically, controls must NOT flash disabled, and the preference updates immediately.
    let small_btn = surface.update(|window, _| {
        gpui_kit::base::test_support::find(window, &[], &"desktop-drawer-tile-small".into())
            .expect("small tile toggle")
            .bounds()
    });
    surface.simulate_click(small_btn.center(), Modifiers::default());
    // Flush only the deferred UI dispatch (do not wait for background disk write to settle).
    surface.refresh().expect("in-flight preference frame");
    assert!(
        surface.debug_bounds("desktop-drawer-status").is_none(),
        "clicking a settings control must not insert the busy status banner and bounce text"
    );
    let panel_during = surface
        .debug_bounds("desktop-drawer-settings-panel")
        .expect("settings panel during save");
    assert_eq!(
        panel_during.top(),
        panel_before.top(),
        "settings panel top edge must stay rock-steady with zero vertical jump"
    );
    assert_eq!(
        surface.read(|cx| owner.read(cx).settings().baskets[0].layout.tile_size),
        nxtools_core::DesktopTileSize::Small,
        "preference change must reflect immediately without 1-frame lag"
    );
    assert!(
        surface.update(|window, _| {
            !gpui_kit::base::test_support::find(window, &[], &"desktop-drawer-tile-large".into())
                .expect("large tile toggle")
                .disabled()
                .unwrap_or(false)
        }),
        "settings toggles must not flash disabled during background config persistence"
    );

    // Rapid consecutive clicks on panel width '+' must coalesce cleanly without busy errors.
    let width_inc = surface.update(|window, _| {
        gpui_kit::base::test_support::find(window, &[], &"desktop-drawer-pref-width-inc".into())
            .expect("width increment button")
            .bounds()
    });
    surface.simulate_click(width_inc.center(), Modifiers::default());
    surface.simulate_click(width_inc.center(), Modifiers::default());
    surface.run_until_parked();
    surface.refresh().expect("settled rapid edits frame");
    assert_eq!(
        surface.read(|cx| owner.read(cx).settings().baskets[0].panel_width),
        440.0
    );
    assert!(
        surface.read(|cx| owner.read(cx).error().is_none()),
        "rapid settings clicks must coalesce cleanly without busy error"
    );
    let persisted = AppConfig::load_from(&directory.path().join("config.json"))
        .expect("persisted config after rapid edits");
    assert_eq!(
        persisted.desktop_management.baskets[0].layout.tile_size,
        nxtools_core::DesktopTileSize::Small
    );
    assert_eq!(persisted.desktop_management.baskets[0].panel_width, 440.0);
    let _ = view;
}

#[gpui_kit::test]
fn drawer_drag_over_and_move_do_not_show_status_banners_or_shift_viewport(cx: &mut TestAppContext) {
    let (view, owner, directory, _basket, _endpoint, surface) = mount(cx);
    let viewport_before = surface
        .debug_bounds("desktop-drawer-viewport")
        .expect("baseline viewport");
    let first_before = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("baseline first item");

    // Hovering an external file drop over the expanded basket must NOT insert a "移入 ..."
    // text banner or push the item viewport downward.
    surface.simulate_event(gpui_kit::FileDropEvent::Entered {
        position: viewport_before.center(),
        paths: ExternalPaths([directory.path().join("offer.txt")].into_iter().collect()),
    });
    surface.run_until_parked();
    surface.refresh().expect("drag-over expanded frame");
    assert!(surface.read(|cx| view.read(cx).drag_over));
    assert!(
        surface.debug_bounds("desktop-drawer-status").is_none(),
        "drag-over must not show an inline status text banner on the basket panel"
    );
    let viewport_drag = surface
        .debug_bounds("desktop-drawer-viewport")
        .expect("drag-over viewport");
    let first_drag = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("drag-over first item");
    assert_eq!(viewport_drag.top(), viewport_before.top());
    assert_eq!(first_drag.top(), first_before.top());

    surface.simulate_event(gpui_kit::FileDropEvent::Exited);
    surface.run_until_parked();
    surface.refresh().expect("drag-exit frame");
    assert!(!surface.read(|cx| view.read(cx).drag_over));

    // Active move operation must NOT insert a "正在移动文件…" / "正在处理…" text banner
    // or shift the item viewport downward.
    owner.update(surface, |app, cx| {
        app.pending_move = Some(nxtools_protocol::desktop_management::DesktopMoveCommand {
            version: 1,
            operation_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            generation: 1,
            source_window_handle: 0,
            source_process_id: std::process::id(),
            paths: vec![
                directory
                    .path()
                    .join("incoming.txt")
                    .to_string_lossy()
                    .into_owned(),
            ],
            destination_directory: directory.path().to_string_lossy().into_owned(),
        });
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("in-flight move frame");
    assert!(surface.read(|cx| owner.read(cx).file_operation_busy()));
    assert!(
        surface.debug_bounds("desktop-drawer-status").is_none(),
        "in-flight move must not show a moving text banner on the basket panel"
    );
    let viewport_moving = surface
        .debug_bounds("desktop-drawer-viewport")
        .expect("moving viewport");
    assert_eq!(viewport_moving.top(), viewport_before.top());

    // Actual operation errors must still appear inside the status container.
    owner.update(surface, |app, cx| {
        app.pending_move = None;
        app.error = Some("移动失败".into());
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("error frame");
    assert!(
        surface.debug_bounds("desktop-drawer-status").is_some(),
        "real operation errors must remain visible on the basket panel"
    );
}

#[gpui_kit::test]
fn drawer_category_filter_shows_only_when_multiple_types_exist_and_filters_entries(
    cx: &mut TestAppContext,
) {
    let (view, owner, directory, basket, _endpoint, surface) = mount(cx);

    // Only shortcuts -> category bar must stay hidden.
    owner.update(surface, |app, cx| {
        app.snapshots.insert(
            basket,
            super::super::application::Snapshot {
                generation: 2,
                entries: vec![
                    Entry {
                        name: "Chrome.lnk".into(),
                        path: directory.path().join("Chrome.lnk"),
                        is_directory: false,
                    },
                    Entry {
                        name: "Docs.url".into(),
                        path: directory.path().join("Docs.url"),
                        is_directory: false,
                    },
                ],
                ..Default::default()
            },
        );
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("shortcuts-only frame");
    assert!(
        surface
            .debug_bounds("desktop-drawer-category-bar")
            .is_none(),
        "single-category basket must not show category filter buttons"
    );

    // Shortcuts + files -> category bar appears with 全部 / 快捷方式 / 文件 (and no 文件夹).
    owner.update(surface, |app, cx| {
        app.snapshots.insert(
            basket,
            super::super::application::Snapshot {
                generation: 3,
                entries: vec![
                    Entry {
                        name: "Chrome.lnk".into(),
                        path: directory.path().join("Chrome.lnk"),
                        is_directory: false,
                    },
                    Entry {
                        name: "notes.txt".into(),
                        path: directory.path().join("notes.txt"),
                        is_directory: false,
                    },
                    Entry {
                        name: "report.pdf".into(),
                        path: directory.path().join("report.pdf"),
                        is_directory: false,
                    },
                ],
                ..Default::default()
            },
        );
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("mixed shortcut+file frame");
    assert!(
        surface
            .debug_bounds("desktop-drawer-category-bar")
            .is_some(),
        "mixed-category basket must show category filter bar"
    );
    let find_button = |surface: &mut VisualTestContext, label: &str| {
        surface.update(|window, _| {
            gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|node| {
                    node.label() == Some(label) && node.role() == Some(gpui_kit::Role::Button)
                })
                .map(|node| node.bounds())
        })
    };
    let shortcuts_btn = find_button(surface, "快捷方式").expect("快捷方式 filter button");
    let files_btn = find_button(surface, "文件").expect("文件 filter button");
    assert!(find_button(surface, "全部").is_some());
    assert!(
        find_button(surface, "文件夹").is_none(),
        "absent folder category must not be shown"
    );

    // Click 快捷方式 -> only Chrome.lnk remains visible.
    surface.simulate_click(shortcuts_btn.center(), Modifiers::default());
    surface.run_until_parked();
    surface.refresh().expect("filtered shortcuts");
    assert!(surface.debug_bounds("desktop-drawer-item-0").is_some());
    assert!(surface.debug_bounds("desktop-drawer-item-1").is_none());
    assert_eq!(
        view.read_with(surface, |view, _| view.active_category),
        Some(EntryCategory::Shortcut)
    );

    // Click 文件 -> only notes.txt + report.pdf remain visible.
    surface.simulate_click(files_btn.center(), Modifiers::default());
    surface.run_until_parked();
    surface.refresh().expect("filtered files");
    assert!(surface.debug_bounds("desktop-drawer-item-0").is_some());
    assert!(surface.debug_bounds("desktop-drawer-item-1").is_some());
    assert!(surface.debug_bounds("desktop-drawer-item-2").is_none());
    assert_eq!(
        view.read_with(surface, |view, _| view.active_category),
        Some(EntryCategory::File)
    );

    // Remove files so only shortcuts remain -> category bar hides and filter resets to None.
    owner.update(surface, |app, cx| {
        app.snapshots.insert(
            basket,
            super::super::application::Snapshot {
                generation: 4,
                entries: vec![Entry {
                    name: "Chrome.lnk".into(),
                    path: directory.path().join("Chrome.lnk"),
                    is_directory: false,
                }],
                ..Default::default()
            },
        );
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("back to single category");
    assert!(
        surface
            .debug_bounds("desktop-drawer-category-bar")
            .is_none()
    );
    assert_eq!(
        view.read_with(surface, |view, _| view.active_category),
        None
    );
    assert!(surface.debug_bounds("desktop-drawer-item-0").is_some());
}

#[gpui_kit::test]
fn drawer_search_bar_appears_when_multi_page_supports_pinyin_escape_and_enter_open(
    cx: &mut TestAppContext,
) {
    let (view, owner, directory, basket, endpoint, surface) = mount(cx);
    endpoint.set_connected_for_contract_test(true);

    // Default mount has 12 items (2 pages at 360x320) -> search bar must appear.
    assert!(
        surface.debug_bounds("desktop-drawer-search-bar").is_some(),
        "multi-page basket must show search bar"
    );

    // Shrink to 4 items (1 page) -> search bar hides automatically.
    owner.update(surface, |app, cx| {
        app.snapshots.insert(
            basket,
            super::super::application::Snapshot {
                generation: 2,
                entries: (0..4)
                    .map(|i| Entry {
                        name: format!("app-{i}.lnk"),
                        path: directory.path().join(format!("app-{i}.lnk")),
                        is_directory: false,
                    })
                    .collect(),
                ..Default::default()
            },
        );
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("single-page frame");
    assert!(
        surface.debug_bounds("desktop-drawer-search-bar").is_none(),
        "single-page basket must hide search bar"
    );

    // Populate 8 mixed items (>1 page) including Chinese names for pinyin search.
    let mut entries: Vec<Entry> = (0..6)
        .map(|i| Entry {
            name: format!("tool-{i}.lnk"),
            path: directory.path().join(format!("tool-{i}.lnk")),
            is_directory: false,
        })
        .collect();
    entries.push(Entry {
        name: "微信.lnk".into(),
        path: directory.path().join("微信.lnk"),
        is_directory: false,
    });
    entries.push(Entry {
        name: "项目笔记.txt".into(),
        path: directory.path().join("项目笔记.txt"),
        is_directory: false,
    });
    owner.update(surface, |app, cx| {
        app.snapshots.insert(
            basket,
            super::super::application::Snapshot {
                generation: 3,
                entries,
                ..Default::default()
            },
        );
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("multi-page mixed frame");
    assert!(surface.debug_bounds("desktop-drawer-search-bar").is_some());
    assert!(
        surface
            .debug_bounds("desktop-drawer-category-bar")
            .is_some()
    );

    // Type pinyin "wx" -> matches 微信.lnk even though result fits on 1 page; search bar stays visible.
    let search_input = view.read_with(surface, |view, _| view.search_input.clone());
    surface.update(|window, cx| {
        search_input.focus_handle(cx).focus(window, cx);
        search_input.update(cx, |state, cx| state.set_value("wx", window, cx));
    });
    surface.run_until_parked();
    surface.refresh().expect("pinyin search frame");
    assert!(
        surface.debug_bounds("desktop-drawer-search-bar").is_some(),
        "search bar must remain visible while query is active"
    );
    assert!(surface.debug_bounds("desktop-drawer-item-0").is_some());
    assert!(surface.debug_bounds("desktop-drawer-item-1").is_none());
    let matched = view.read_with(surface, |view, cx| view.entries(cx));
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].name, "微信.lnk");

    // Press Enter while focused in search -> launches matched entry via OpenShellTarget.
    while endpoint.try_receive_command_for_contract_test().is_ok() {}
    surface.simulate_keystrokes("enter");
    surface.run_until_parked();
    let mut opened_target = None;
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        if let nxtools_protocol::Message::PlatformCommand(
            nxtools_protocol::PlatformCommand::OpenShellTarget(cmd),
        ) = envelope.message
        {
            opened_target = Some(cmd.target);
        }
    }
    assert_eq!(
        opened_target.as_deref(),
        Some(directory.path().join("微信.lnk").to_string_lossy().as_ref()),
        "Enter in search input must dispatch OpenShellTarget for top matched item"
    );

    // Non-matching query shows search-empty state (not basket-empty) and Escape clears query first.
    surface.update(|window, cx| {
        search_input.focus_handle(cx).focus(window, cx);
        search_input.update(cx, |state, cx| state.set_value("zzzzzz", window, cx));
    });
    surface.run_until_parked();
    surface.refresh().expect("no-match frame");
    assert!(
        surface
            .debug_bounds("desktop-drawer-search-empty")
            .is_some()
    );
    assert!(surface.debug_bounds("desktop-drawer-empty").is_none());

    surface.simulate_keystrokes("escape");
    surface.run_until_parked();
    surface.refresh().expect("cleared search frame");
    assert!(view.read_with(surface, |view, _| view.search_query.is_empty()));
    assert!(surface.debug_bounds("desktop-drawer-item-0").is_some());
}

#[gpui_kit::test]
fn desktop_drawer_context_menu_open_elevated_rename_and_delete(cx: &mut TestAppContext) {
    let (view, owner, directory, basket, endpoint, surface) = mount(cx);
    endpoint.set_connected_for_contract_test(true);
    let lnk_path = directory.path().join("微信.lnk");
    let txt_path = directory.path().join("笔记.txt");
    let dir_path = directory.path().join("资料夹");
    std::fs::write(&lnk_path, b"lnk").expect("fixture lnk");
    std::fs::write(&txt_path, b"txt").expect("fixture txt");
    std::fs::create_dir(&dir_path).expect("fixture dir");
    owner.update(surface, |app, cx| {
        app.snapshots.insert(
            basket,
            super::super::application::Snapshot {
                generation: 2,
                entries: vec![
                    Entry {
                        name: "微信.lnk".into(),
                        path: lnk_path.clone(),
                        is_directory: false,
                    },
                    Entry {
                        name: "笔记.txt".into(),
                        path: txt_path.clone(),
                        is_directory: false,
                    },
                    Entry {
                        name: "资料夹".into(),
                        path: dir_path.clone(),
                        is_directory: true,
                    },
                ],
                ..Default::default()
            },
        );
        cx.notify();
    });
    surface.update(|window, cx| {
        crate::ui::material::runtime::set_test_window_handle(window.window_handle(), 71, cx);
    });
    surface.run_until_parked();
    surface.refresh().expect("drawer entries frame");

    // Helper predicate checks for elevated eligibility and shortcut stem preservation
    assert!(is_elevatable_entry(&Entry {
        name: "微信.lnk".into(),
        path: lnk_path.clone(),
        is_directory: false,
    }));
    assert!(!is_elevatable_entry(&Entry {
        name: "笔记.txt".into(),
        path: txt_path.clone(),
        is_directory: false,
    }));
    assert!(!is_elevatable_entry(&Entry {
        name: "资料夹".into(),
        path: dir_path.clone(),
        is_directory: true,
    }));
    assert_eq!(
        split_editable_entry_name(&Entry {
            name: "微信.lnk".into(),
            path: lnk_path.clone(),
            is_directory: false,
        }),
        ("微信".into(), Some(".lnk".into()))
    );

    // 1. Right-click first item (.lnk) -> context menu renders all actions; click "管理员权限打开".
    let item0 = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("lnk cell");
    surface.simulate_mouse_down(item0.center(), MouseButton::Right, Modifiers::default());
    surface.run_until_parked();
    surface.refresh().expect("context menu frame");
    assert!(surface.debug_bounds("desktop-drawer-menu-open").is_some());
    let elevated_bounds = surface
        .debug_bounds("desktop-drawer-menu-run-elevated")
        .expect("run elevated menu item");
    assert!(surface.debug_bounds("desktop-drawer-menu-rename").is_some());
    assert!(surface.debug_bounds("desktop-drawer-menu-delete").is_some());

    while endpoint.try_receive_command_for_contract_test().is_ok() {}
    surface.simulate_click(elevated_bounds.center(), Modifiers::default());
    surface.run_until_parked();
    let mut saw_elevated = false;
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        if let nxtools_protocol::Message::PlatformCommand(
            nxtools_protocol::PlatformCommand::OpenShellTarget(cmd),
        ) = envelope.message
            && cmd.action == ShellOpenAction::RunElevated
            && cmd.target == lnk_path.to_string_lossy()
        {
            saw_elevated = true;
        }
    }
    assert!(
        saw_elevated,
        "clicking 管理员权限打开 must dispatch OpenShellTarget(RunElevated)"
    );

    // 2. Right-click .lnk -> click 重命名 -> inline rename bar preserves .lnk extension on submit.
    let item0 = surface
        .debug_bounds("desktop-drawer-item-0")
        .expect("lnk cell");
    surface.simulate_mouse_down(item0.center(), MouseButton::Right, Modifiers::default());
    surface.run_until_parked();
    surface.refresh().expect("rename menu frame");
    let rename_bounds = surface
        .debug_bounds("desktop-drawer-menu-rename")
        .expect("rename menu item");
    surface.simulate_click(rename_bounds.center(), Modifiers::default());
    surface.run_until_parked();
    surface.refresh().expect("rename bar frame");
    assert!(surface.debug_bounds("desktop-drawer-rename-bar").is_some());

    let rename_input = view.read_with(surface, |view, _| view.rename_input.clone());
    assert_eq!(
        rename_input.read_with(surface, |state, _| state.value().to_string()),
        "微信"
    );
    surface.update(|window, cx| {
        rename_input.update(cx, |state, cx| state.set_value("微信桌面", window, cx));
    });
    while endpoint.try_receive_command_for_contract_test().is_ok() {}
    let confirm_bounds = surface
        .debug_bounds("desktop-drawer-rename-confirm")
        .expect("rename confirm button");
    surface.simulate_click(confirm_bounds.center(), Modifiers::default());
    surface.run_until_parked();
    let mut rename_cmd = None;
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        if let nxtools_protocol::Message::PlatformCommand(
            nxtools_protocol::PlatformCommand::DesktopManagement(
                nxtools_protocol::desktop_management::DesktopManagementCommand::RenameItem(cmd),
            ),
        ) = envelope.message
        {
            rename_cmd = Some(cmd);
        }
    }
    let rename_cmd = rename_cmd.expect("RenameItem command must be dispatched");
    assert_eq!(rename_cmd.new_name, "微信桌面.lnk");
    assert_eq!(rename_cmd.path, lnk_path.to_string_lossy());

    // Simulate rename completion reply so busy flag clears cleanly before delete test
    let renamed_path = directory.path().join("微信桌面.lnk");
    std::fs::rename(&lnk_path, &renamed_path).expect("simulate disk rename");
    let reply = nxtools_protocol::desktop_management::DesktopRenameItemReply {
        version: 1,
        operation_id: rename_cmd.operation_id,
        outcome: nxtools_protocol::desktop_management::DesktopItemActionOutcome::Completed,
        new_path: Some(renamed_path.to_string_lossy().into_owned()),
        native_error_code: None,
    };
    owner.update(surface, |app, cx| {
        app.handle(
            nxtools_ipc::PlatformNotification::CommandResult {
                correlation_id: rename_cmd.operation_id,
                result: nxtools_protocol::PlatformCommandResult {
                    success: true,
                    error: None,
                    native_error_code: None,
                    data: Some(serde_json::to_string(&reply).expect("encode rename reply")),
                },
            },
            cx,
        );
    });
    surface.run_until_parked();
    surface.refresh().expect("post-rename refreshed frame");

    // 3. Right-click 笔记.txt -> click 删除 -> dispatches DeleteItems(recycle=true).
    let txt_index = view
        .read_with(surface, |view, cx| view.entries(cx))
        .iter()
        .position(|entry| entry.name == "笔记.txt")
        .expect("txt entry still present after rename refresh");
    let txt_selector = match txt_index {
        0 => "desktop-drawer-item-0",
        1 => "desktop-drawer-item-1",
        2 => "desktop-drawer-item-2",
        other => panic!("unexpected txt entry index {other}"),
    };
    let item1 = surface.debug_bounds(txt_selector).expect("txt cell");
    surface.simulate_mouse_down(item1.center(), MouseButton::Right, Modifiers::default());
    surface.run_until_parked();
    surface.refresh().expect("delete menu frame");
    let delete_bounds = surface
        .debug_bounds("desktop-drawer-menu-delete")
        .expect("delete menu item");
    while endpoint.try_receive_command_for_contract_test().is_ok() {}
    surface.simulate_click(delete_bounds.center(), Modifiers::default());
    surface.run_until_parked();
    let mut delete_cmd = None;
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        if let nxtools_protocol::Message::PlatformCommand(
            nxtools_protocol::PlatformCommand::DesktopManagement(
                nxtools_protocol::desktop_management::DesktopManagementCommand::DeleteItems(cmd),
            ),
        ) = envelope.message
        {
            delete_cmd = Some(cmd);
        }
    }
    let delete_cmd = delete_cmd.expect("DeleteItems command must be dispatched");
    assert!(delete_cmd.recycle);
    assert_eq!(
        delete_cmd.paths,
        vec![txt_path.to_string_lossy().into_owned()]
    );
}
