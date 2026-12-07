use super::*;
use gpui_kit::{App, TestAppContext};
use nxtools_ipc::PlatformServerEndpoint;
use nxtools_protocol::desktop_management::{DesktopClientBoundsReply, DesktopDisplay};
use nxtools_protocol::window_material::{
    AppliedWindowMaterial, EffectiveWindowMaterial, MaterialFallbackReason,
    SystemMaterialCapabilitiesChanged,
};
use nxtools_protocol::{Envelope, Message};

fn environment() -> DesktopEnvironment {
    let primary = DesktopRect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    let left = DesktopRect {
        left: -2560,
        top: -300,
        right: 0,
        bottom: 1140,
    };
    DesktopEnvironment {
        documents_directory: Some(r"C:\Documents".into()),
        desktop_directory: r"C:\Desktop".into(),
        public_desktop_directory: None,
        cursor_device_name: "DISPLAY-LEFT".into(),
        displays: vec![
            DesktopDisplay {
                device_name: "PRIMARY".into(),
                is_primary: true,
                dpi: 96,
                bounds: primary,
                work_area: DesktopRect {
                    bottom: 1040,
                    ..primary
                },
            },
            DesktopDisplay {
                device_name: "DISPLAY-LEFT".into(),
                is_primary: false,
                dpi: 144,
                bounds: left,
                work_area: DesktopRect {
                    bottom: 1080,
                    ..left
                },
            },
        ],
    }
}
fn material_facts(cx: &mut App) {
    let mut state = crate::ui::material::UiMaterialCapabilities::default();
    state.connected();
    assert!(state.apply(SystemMaterialCapabilitiesChanged {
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
        rounded_corners: true
    }));
    cx.set_global(state);
}
fn fixture(
    cx: &mut TestAppContext,
) -> (
    Entity<DesktopManagementApplication>,
    PlatformServerEndpoint,
    tempfile::TempDir,
    Uuid,
) {
    let (owner, endpoint, dir, id) = super::super::tests::fixture(cx);
    cx.update(material_facts);
    owner.update(cx, |owner, cx| {
        owner.environment = Some(environment());
        owner.sync_drawers(cx);
    });
    cx.run_until_parked();
    (owner, endpoint, dir, id)
}
fn next(endpoint: &PlatformServerEndpoint) -> Envelope {
    endpoint
        .try_receive_command_for_contract_test()
        .expect("current drawer command")
}
fn deliver(
    owner: &Entity<DesktopManagementApplication>,
    id: Uuid,
    result: PlatformCommandResult,
    cx: &mut TestAppContext,
) {
    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::CommandResult {
                correlation_id: id,
                result,
            },
            cx,
        )
    });
    cx.run_until_parked();
}
fn success(data: Option<String>) -> PlatformCommandResult {
    PlatformCommandResult {
        success: true,
        error: None,
        native_error_code: None,
        data,
    }
}
fn bounds_stage_for(
    owner: &Entity<DesktopManagementApplication>,
    endpoint: &PlatformServerEndpoint,
    expected_no_activate: bool,
    expected_topmost: bool,
    cx: &mut TestAppContext,
) -> (
    Uuid,
    nxtools_protocol::desktop_management::DesktopClientBoundsCommand,
) {
    let policy = next(endpoint);
    assert!(matches!(
        policy.message,
        Message::PlatformCommand(PlatformCommand::SetWindowNoActivate(
            SetWindowNoActivateCommand { enabled, .. }
        )) if enabled == expected_no_activate
    ));
    deliver(owner, policy.id, success(None), cx);
    let topmost = next(endpoint);
    assert!(matches!(
        topmost.message,
        Message::PlatformCommand(PlatformCommand::SetWindowTopmost(SetWindowTopmostCommand {
            enabled,
            ..
        })) if enabled == expected_topmost
    ));
    deliver(owner, topmost.id, success(None), cx);
    let bounds = next(endpoint);
    let Message::PlatformCommand(PlatformCommand::DesktopManagement(
        DesktopManagementCommand::ApplyClientBounds(command),
    )) = bounds.message
    else {
        panic!("exact native client command")
    };
    assert_eq!(command.topmost, expected_topmost);
    (bounds.id, command)
}
fn bounds_stage(
    owner: &Entity<DesktopManagementApplication>,
    endpoint: &PlatformServerEndpoint,
    cx: &mut TestAppContext,
) -> (
    Uuid,
    nxtools_protocol::desktop_management::DesktopClientBoundsCommand,
) {
    bounds_stage_for(owner, endpoint, true, false, cx)
}
fn bounds_reply(
    command: nxtools_protocol::desktop_management::DesktopClientBoundsCommand,
) -> DesktopClientBoundsReply {
    DesktopClientBoundsReply {
        version: 1,
        operation_id: command.operation_id,
        session_id: command.session_id,
        generation: command.generation,
        source_window_handle: command.source_window_handle,
        actual_bounds: command.bounds,
        outer_bounds: command.bounds,
        dpi: 144,
        visible: false,
    }
}
fn complete_show(
    owner: &Entity<DesktopManagementApplication>,
    endpoint: &PlatformServerEndpoint,
    basket: Uuid,
    cx: &mut TestAppContext,
) {
    let (phase, expanded, explicit) = owner.read_with(cx, |owner, _| {
        let surface = &owner.surfaces[&basket];
        (surface.phase, surface.expanded, surface.explicit)
    });
    let (id, command) = if phase == Phase::Bounds {
        let bounds = next(endpoint);
        let Message::PlatformCommand(PlatformCommand::DesktopManagement(
            DesktopManagementCommand::ApplyClientBounds(command),
        )) = bounds.message
        else {
            panic!("fast-path visible drawer must send ApplyClientBounds directly")
        };
        assert_eq!(command.topmost, expanded);
        (bounds.id, command)
    } else {
        bounds_stage_for(owner, endpoint, !explicit, expanded, cx)
    };
    let window = owner.read_with(cx, |owner, _| owner.surfaces[&basket].window);
    let (dpi, visible) = owner.read_with(cx, |owner, _| {
        let surface = &owner.surfaces[&basket];
        (surface.placement.dpi, surface.visible)
    });
    // This is the actual backend resize/scale seam, not a fabricated view bound.
    cx.simulate_window_scale_factor_change(window, dpi as f32 / 96.);
    let scale = cx.update(|cx| {
        window
            .update(cx, |_, window, _| window.scale_factor())
            .expect("window")
    });
    cx.simulate_window_resize(
        window,
        size(
            px((command.bounds.right - command.bounds.left) as f32 / scale),
            px((command.bounds.bottom - command.bounds.top) as f32 / scale),
        ),
    );
    deliver(
        owner,
        id,
        success(Some(
            serde_json::to_string(&DesktopClientBoundsReply {
                dpi,
                visible,
                ..bounds_reply(command)
            })
            .expect("client receipt"),
        )),
        cx,
    );
    if visible {
        assert_eq!(
            owner.read_with(cx, |owner, _| owner.surfaces[&basket].phase),
            Phase::Ready,
            "already-visible drawer must settle immediately after bounds confirmation"
        );
        return;
    }
    if owner.read_with(cx, |owner, _| owner.surfaces[&basket].phase) == Phase::Material {
        let material = next(endpoint);
        let Message::PlatformCommand(PlatformCommand::ApplyWindowMaterial(command)) =
            material.message
        else {
            panic!("original material owner")
        };
        assert_eq!(
            command.surface,
            nxtools_protocol::window_material::MaterialSurface::Transparent
        );
        let applied = AppliedWindowMaterial {
            session_id: command.session_id,
            facts_revision: command.facts_revision,
            window_handle: command.window_handle,
            generation: command.generation,
            style: command.style,
            surface: command.surface,
            dark: command.dark,
            effective: EffectiveWindowMaterial::Transparent,
            fallback_reason: MaterialFallbackReason::None,
            native_error_code: 0,
        };
        let notification = PlatformNotification::CommandResult {
            correlation_id: material.id,
            result: success(Some(
                serde_json::to_string(&applied).expect("material receipt"),
            )),
        };
        if let PlatformNotification::CommandResult { result, .. } = &notification {
            endpoint
                .route_command_result_for_contract_test(material.id, result.clone())
                .expect("material terminal");
        }
        cx.update(|cx| {
            crate::ui::material::runtime::handle_notification(&notification, cx);
        });
        cx.run_until_parked();
    }
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].phase),
        Phase::Show,
        "a hidden drawer must draw and request reveal without a platform frame event"
    );
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].visible),
        visible
    );
    let expanded = owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded);
    cx.update(|cx| {
        window
            .update(cx, |_, window, _| {
                let target_id = if expanded {
                    "desktop-drawer-collapse"
                } else {
                    "desktop-drawer-tab"
                };
                let control =
                    gpui_kit::base::test_support::find(window, &[], &target_id.into())
                        .expect("official drawer control exists in the rendered hidden scene")
                        .bounds();
                let viewport = window.viewport_size();
                assert!(control.size.width > px(0.) && control.size.height > px(0.));
                assert!(control.left() >= px(0.) && control.top() >= px(0.));
                assert!(control.right() <= viewport.width && control.bottom() <= viewport.height,
                    "the rendered drawer control must fit its actual client: control={control:?}, viewport={viewport:?}");
            })
            .expect("rendered drawer window");
    });
    let show = next(endpoint);
    assert!(matches!(
        show.message,
        Message::PlatformCommand(PlatformCommand::SetWindowVisibility(
            SetWindowVisibilityCommand { visible: true, .. }
        ))
    ));
    deliver(owner, show.id, success(None), cx);
    assert!(owner.read_with(cx, |owner, _| owner.surfaces[&basket].visible));
}

#[gpui_kit::test]
fn desktop_management_drawer_requires_exact_client_then_material_and_current_frame(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _dir, id) = fixture(cx);
    assert!(!owner.read_with(cx, |owner, _| owner.surfaces[&id].visible));
    complete_show(&owner, &endpoint, id, cx);
    let window = owner.read_with(cx, |owner, _| owner.surfaces[&id].window);
    owner.update(cx, |owner, cx| {
        owner.set_drawer_expanded(id, true, false, cx)
    });
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&id].window),
        window
    );
    let tab = owner.read_with(cx, |owner, _| owner.surfaces[&id].placement.tab_rect);
    assert_eq!(
        tab.right, 0,
        "negative-coordinate neighboring seam is the real edge"
    );
    assert_eq!(
        tab.right - tab.left,
        48,
        "144 DPI scales tab thickness once"
    );
    assert_eq!(
        tab.bottom - tab.top,
        114,
        "144 DPI scales vertical tab length once"
    );
}

#[gpui_kit::test]
fn desktop_management_drawer_mismatched_native_client_never_reveals(cx: &mut TestAppContext) {
    let (owner, endpoint, _dir, id) = fixture(cx);
    let (receipt, command) = bounds_stage(&owner, &endpoint, cx);
    let mut reply = bounds_reply(command);
    reply.actual_bounds.left += 1;
    deliver(
        &owner,
        receipt,
        success(Some(
            serde_json::to_string(&reply).expect("mismatched receipt"),
        )),
        cx,
    );
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&id].phase),
        Phase::Failed
    );
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        assert!(!matches!(
            envelope.message,
            Message::PlatformCommand(PlatformCommand::SetWindowVisibility(
                SetWindowVisibilityCommand { visible: true, .. }
            ))
        ));
    }
}

#[gpui_kit::test]
fn desktop_management_drawer_disable_retires_old_receipts_and_hover_timer(cx: &mut TestAppContext) {
    let (owner, endpoint, _dir, id) = fixture(cx);
    let policy = next(&endpoint);
    let window = owner.read_with(cx, |owner, _| owner.surfaces[&id].window);
    owner.update(cx, |owner, cx| {
        owner.drawer_hover(id, true, true, cx);
        owner.settings.enabled = false;
        owner.sync_drawers(cx);
    });
    cx.executor().advance_clock(Duration::from_secs(1));
    deliver(&owner, policy.id, success(None), cx);
    assert!(
        owner.read_with(cx, |owner, _| owner.surfaces.is_empty()),
        "disabling desktop management must destroy and clear all basket surfaces"
    );
    assert!(
        !cx.update(|cx| cx.windows().contains(&window)),
        "disabling desktop management must remove basket GPUI windows"
    );
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        assert!(matches!(
            envelope.message,
            Message::PlatformCommand(PlatformCommand::SetWindowVisibility(
                SetWindowVisibilityCommand { visible: false, .. }
            ))
        ));
    }

    owner.update(cx, |owner, cx| {
        owner.settings.enabled = true;
        owner.sync_drawers(cx);
    });
    cx.run_until_parked();
    let recreated = owner.read_with(cx, |owner, _| owner.surfaces[&id].window);
    assert_ne!(recreated, window);
    assert!(cx.update(|cx| cx.windows().contains(&recreated)));
}

#[gpui_kit::test]
fn desktop_management_drawer_topology_fallback_reconnect_never_rebinds_metadata(
    cx: &mut TestAppContext,
) {
    let (owner, _endpoint, dir, id) = fixture(cx);
    let saved = std::fs::read(dir.path().join("config.json")).expect("saved config");
    let window = owner.read_with(cx, |owner, _| owner.surfaces[&id].window);
    owner.update(cx, |owner, cx| {
        owner
            .environment
            .as_mut()
            .expect("facts")
            .displays
            .retain(|display| display.is_primary);
        owner.sync_drawers(cx);
    });
    assert!(owner.read_with(cx, |owner, _| owner.surfaces[&id].placement.used_fallback));
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.settings.baskets[0]
            .display_device_name
            .clone()),
        "DISPLAY-LEFT"
    );
    owner.update(cx, |owner, cx| {
        owner.environment = Some(environment());
        owner.sync_drawers(cx);
    });
    assert!(!owner.read_with(cx, |owner, _| owner.surfaces[&id].placement.used_fallback));
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&id].window),
        window
    );
    assert_eq!(
        std::fs::read(dir.path().join("config.json")).expect("retained config"),
        saved
    );
}

#[gpui_kit::test]
fn desktop_management_drawer_changed_tab_saves_once_cancelled_tab_does_not_save(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, dir, id) = fixture(cx);
    complete_show(&owner, &endpoint, id, cx);
    let hwnd = owner.read_with(cx, |owner, _| owner.surfaces[&id].hwnd);
    let prepared = owner.read_with(cx, |owner, _| {
        owner.prepare_tab_drag(id, hwnd).expect("ready tab")
    });
    let token = prepared.token;
    owner.update(cx, |owner, cx| owner.adopt_tab_drag(prepared, cx));
    let command = owner.read_with(cx, |owner, _| {
        owner.tab_drag.as_ref().expect("native gesture").command
    });
    let terminal = DesktopTabMoveReply {
        version: 1,
        operation_id: token,
        session_id: command.session_id,
        generation: command.generation,
        outcome: DesktopTabMoveOutcome::Changed,
        initial_bounds: None,
        final_bounds: Some(DesktopRect {
            left: 1808,
            top: 400,
            right: 1920,
            bottom: 432,
        }),
        native_error_code: None,
    };
    let result = success(Some(
        serde_json::to_string(&terminal).expect("tab terminal"),
    ));
    deliver(&owner, token, result.clone(), cx);
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.settings.baskets[0]
            .display_device_name
            .clone()),
        "PRIMARY"
    );
    let saved = std::fs::read(dir.path().join("config.json")).expect("saved binding");
    deliver(&owner, token, result, cx);
    assert_eq!(
        std::fs::read(dir.path().join("config.json")).expect("duplicate no save"),
        saved
    );
    owner.update(cx, |owner, _| {
        owner.surfaces.get_mut(&id).expect("surface").phase = Phase::Ready;
    });
    let prepared = owner.read_with(cx, |owner, _| {
        owner.prepare_tab_drag(id, hwnd).expect("retained tab")
    });
    let token = prepared.token;
    owner.update(cx, |owner, cx| owner.adopt_tab_drag(prepared, cx));
    let command = owner.read_with(cx, |owner, _| {
        owner.tab_drag.as_ref().expect("gesture").command
    });
    let terminal = DesktopTabMoveReply {
        version: 1,
        operation_id: token,
        session_id: command.session_id,
        generation: command.generation,
        outcome: DesktopTabMoveOutcome::Cancelled,
        initial_bounds: None,
        final_bounds: Some(DesktopRect {
            left: -2500,
            top: 400,
            right: -2388,
            bottom: 432,
        }),
        native_error_code: None,
    };
    deliver(
        &owner,
        token,
        success(Some(
            serde_json::to_string(&terminal).expect("cancel terminal"),
        )),
        cx,
    );
    assert_eq!(
        std::fs::read(dir.path().join("config.json")).expect("cancel no save"),
        saved
    );
}

#[gpui_kit::test]
fn desktop_management_drawer_multiple_windows_serialize_bounds_even_after_retirement(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _dir, first) = fixture(cx);
    let (first_receipt, first_command) = bounds_stage(&owner, &endpoint, cx);
    let second = Uuid::new_v4();
    owner.update(cx, |owner, cx| {
        let mut basket = owner.settings.baskets[0].clone();
        basket.id = second;
        basket.name = "Second".into();
        basket.anchor = 0.8;
        owner.settings.baskets.push(basket);
        owner.sync_drawers(cx);
    });
    cx.run_until_parked();
    let policy = next(&endpoint);
    deliver(&owner, policy.id, success(None), cx);
    let topmost = next(&endpoint);
    deliver(&owner, topmost.id, success(None), cx);
    assert!(
        endpoint.try_receive_command_for_contract_test().is_err(),
        "second bounds waits for actual native return"
    );
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.drawer_bounds_active),
        Some(first_receipt)
    );
    owner.update(cx, |owner, cx| {
        owner.settings.baskets.retain(|basket| basket.id != first);
        owner.sync_drawers(cx);
    });
    assert!(
        endpoint.try_receive_command_for_contract_test().is_err(),
        "unregister does not release native slot"
    );
    deliver(
        &owner,
        first_receipt,
        success(Some(
            serde_json::to_string(&bounds_reply(first_command)).expect("retired client receipt"),
        )),
        cx,
    );
    let bounds = next(&endpoint);
    let Message::PlatformCommand(PlatformCommand::DesktopManagement(
        DesktopManagementCommand::ApplyClientBounds(command),
    )) = bounds.message
    else {
        panic!("second exact bounds")
    };
    assert_eq!(
        command.source_window_handle,
        owner.read_with(cx, |owner, _| owner.surfaces[&second].hwnd)
    );
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.drawer_bounds_active),
        Some(bounds.id)
    );
    assert!(!owner.read_with(cx, |owner, _| owner.surfaces.contains_key(&first)));
    assert!(endpoint.try_receive_command_for_contract_test().is_err());
}

#[gpui_kit::test]
fn desktop_management_drawer_rejects_wrong_dpi_or_premature_visible_readback(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _dir, basket) = fixture(cx);
    let (receipt, command) = bounds_stage(&owner, &endpoint, cx);
    let mut reply = bounds_reply(command);
    reply.dpi = 96;
    deliver(
        &owner,
        receipt,
        success(Some(
            serde_json::to_string(&reply).expect("wrong DPI receipt"),
        )),
        cx,
    );
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].phase),
        Phase::Failed
    );
    assert!(!owner.read_with(cx, |owner, _| owner.surfaces[&basket].visible));
    assert!(!client_bounds_match(
        &success(Some(
            serde_json::to_string(&DesktopClientBoundsReply {
                visible: true,
                ..bounds_reply(command)
            })
            .expect("premature visibility receipt")
        )),
        command.operation_id,
        command.session_id,
        command.generation,
        command.source_window_handle,
        command.bounds,
        command.topmost,
        (144, false),
    ));
}

#[gpui_kit::test]
fn desktop_management_drawer_motion_is_finite_cancellable_and_reduced_motion_immediate(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _dir, basket) = fixture(cx);
    complete_show(&owner, &endpoint, basket, cx);
    owner.update(cx, |owner, cx| {
        owner.set_drawer_expanded(basket, true, false, cx)
    });
    complete_show(&owner, &endpoint, basket, cx);
    cx.update(|cx| {
        cx.set_global(crate::ui::motion::UiMotionPreference::Known {
            reduced_motion: false,
        })
    });
    owner.update(cx, |owner, cx| owner.toggle_drawer_pin(basket, cx));
    let window = owner.read_with(cx, |owner, _| owner.surfaces[&basket].window);
    let mut pointer = gpui_kit::VisualTestContext::from_window(window, cx);
    pointer.simulate_mouse_move(point(px(-20.), px(-20.)), None, Default::default());
    pointer.run_until_parked();
    owner.update(cx, |owner, cx| {
        owner.set_drawer_expanded(basket, false, true, cx)
    });
    assert!(owner.read_with(cx, |owner, _| owner.surfaces[&basket].closing));
    assert!(
        endpoint.try_receive_command_for_contract_test().is_err(),
        "exit content does not move native geometry per frame"
    );
    pointer.simulate_mouse_move(point(px(10.), px(10.)), None, Default::default());
    pointer.run_until_parked();
    assert!(owner.read_with(cx, |owner, _| owner.surfaces[&basket].hovered));
    assert!(!owner.read_with(cx, |owner, _| owner.surfaces[&basket].closing));
    cx.executor().advance_clock(Duration::from_millis(160));
    cx.run_until_parked();
    assert!(owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded));
    assert!(!owner.read_with(cx, |owner, _| owner.surfaces[&basket].closing));
    assert!(
        endpoint.try_receive_command_for_contract_test().is_err(),
        "return cancels obsolete collapse"
    );
    owner.update(cx, |owner, cx| {
        owner.set_drawer_expanded(basket, false, true, cx)
    });
    cx.run_until_parked();
    cx.executor()
        .advance_clock(Duration::from_millis(DRAWER_EXIT_DURATION_MS));
    cx.run_until_parked();
    assert!(!owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded));
    assert!(owner.read_with(cx, |owner, _| owner.surfaces[&basket].motion.is_none()));
    complete_show(&owner, &endpoint, basket, cx);
    owner.update(cx, |owner, cx| {
        owner.set_drawer_expanded(basket, true, false, cx)
    });
    complete_show(&owner, &endpoint, basket, cx);
    cx.update(|cx| {
        cx.set_global(crate::ui::motion::UiMotionPreference::Known {
            reduced_motion: true,
        })
    });
    owner.update(cx, |owner, cx| {
        owner.set_drawer_expanded(basket, false, true, cx)
    });
    assert!(!owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded));
    assert!(!owner.read_with(cx, |owner, _| owner.surfaces[&basket].closing));
    assert!(owner.read_with(cx, |owner, _| owner.surfaces[&basket].motion.is_none()));
    assert!(matches!(
        next(&endpoint).message,
        Message::PlatformCommand(PlatformCommand::DesktopManagement(
            DesktopManagementCommand::ApplyClientBounds(_)
        ))
    ));
}

#[gpui_kit::test]
fn desktop_management_drawer_cancelled_tab_recomputes_current_displays_without_save(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, directory, basket) = fixture(cx);
    complete_show(&owner, &endpoint, basket, cx);
    let saved = std::fs::read(directory.path().join("config.json")).expect("original binding");
    let prepared = owner.read_with(cx, |owner, _| {
        owner
            .prepare_tab_drag(basket, owner.surfaces[&basket].hwnd)
            .expect("ready gesture")
    });
    let command = prepared.drag.command;
    owner.update(cx, |owner, cx| {
        owner.adopt_tab_drag(prepared, cx);
        owner
            .environment
            .as_mut()
            .expect("facts")
            .displays
            .retain(|display| display.is_primary);
        owner.sync_drawers(cx);
        assert!(
            !owner.surfaces[&basket].placement.used_fallback,
            "native gesture retains its own geometry until actual return"
        );
    });
    let terminal = DesktopTabMoveReply {
        version: 1,
        operation_id: command.operation_id,
        session_id: command.session_id,
        generation: command.generation,
        outcome: DesktopTabMoveOutcome::Cancelled,
        initial_bounds: None,
        final_bounds: None,
        native_error_code: None,
    };
    deliver(
        &owner,
        command.operation_id,
        success(Some(
            serde_json::to_string(&terminal).expect("cancelled gesture"),
        )),
        cx,
    );
    assert!(owner.read_with(cx, |owner, _| {
        owner.surfaces[&basket].placement.used_fallback
    }));
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].placement.dpi),
        96
    );
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.settings.baskets[0]
            .display_device_name
            .clone()),
        "DISPLAY-LEFT"
    );
    assert_eq!(
        std::fs::read(directory.path().join("config.json")).expect("retained binding"),
        saved
    );
}

#[gpui_kit::test]
fn desktop_management_drawer_repeated_explicit_open_keeps_origin_and_returns_focus(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _directory, basket) = fixture(cx);
    complete_show(&owner, &endpoint, basket, cx);
    let origin = cx.add_window(|_, _| gpui_kit::Empty);
    let focus = origin
        .update(cx, |_, window, cx| {
            let focus = cx.focus_handle();
            window.activate_window();
            focus.focus(window, cx);
            focus
        })
        .expect("origin window");
    owner.update(cx, |owner, cx| {
        owner.set_drawer_expanded(basket, true, true, cx)
    });
    let expected: AnyWindowHandle = origin.into();
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket]
            .origin
            .as_ref()
            .map(|(window, _)| *window)),
        Some(expected)
    );
    let drawer = owner.read_with(cx, |owner, _| owner.surfaces[&basket].window);
    drawer
        .update(cx, |_, window, _| window.activate_window())
        .expect("drawer focus");
    owner.update(cx, |owner, cx| {
        owner.set_drawer_expanded(basket, true, true, cx)
    });
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket]
            .origin
            .as_ref()
            .map(|(window, _)| *window)),
        Some(expected)
    );
    owner.update(cx, |owner, cx| {
        owner.set_drawer_expanded(basket, false, true, cx)
    });
    assert!(
        origin
            .update(cx, |_, window, _| focus.is_focused(window))
            .expect("restored focus")
    );
}

#[gpui_kit::test]
fn desktop_management_create_from_disabled_publishes_named_edge_tab(cx: &mut TestAppContext) {
    let (owner, endpoint, directory, _) = super::super::tests::fixture(cx);
    let config_path = directory.path().join("config.json");
    AppConfig::default()
        .save_to(&config_path)
        .expect("disabled initial config");
    let root = directory.path().join("collection");
    std::fs::create_dir(&root).expect("independent collection root");
    cx.update(material_facts);
    owner.update(cx, |owner, _| {
        owner.settings = DesktopManagementSettings::default();
        owner.environment = Some(environment());
    });
    let operation = Uuid::new_v4();
    owner.update(cx, |owner, cx| {
        owner.edit(
            Edit::Create {
                name: "新建收纳筐".into(),
                root,
                display_device_name: String::new(),
            },
            operation,
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.last_edit),
        Some((operation, true))
    );
    let basket = owner.read_with(cx, |owner, _| owner.settings.baskets[0].id);
    assert!(
        owner.read_with(cx, |owner, _| owner.surfaces.contains_key(&basket)),
        "successful creation must publish a desktop edge tab, not only a management row"
    );
    assert!(
        AppConfig::load_from(&config_path)
            .expect("committed create")
            .desktop_management
            .enabled
    );
    complete_show(&owner, &endpoint, basket, cx);
    assert!(!owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded));
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.settings.baskets[0].name.clone()),
        "新建收纳筐"
    );
}

#[gpui_kit::test]
fn desktop_management_failed_create_does_not_enable_or_leave_empty_content(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, directory, _) = super::super::tests::fixture(cx);
    let root = directory.path().join("failed-create");
    std::fs::create_dir(&root).expect("independent root");
    std::fs::write(directory.path().join("config.json"), "corrupt").expect("commit failure");
    owner.update(cx, |owner, _| {
        owner.settings = DesktopManagementSettings::default();
        owner.environment = Some(environment());
    });
    let operation = Uuid::new_v4();
    owner.update(cx, |owner, cx| {
        owner.edit(
            Edit::Create {
                name: "未保存的收纳筐".into(),
                root: root.clone(),
                display_device_name: String::new(),
            },
            operation,
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.last_edit),
        Some((operation, false))
    );
    assert!(!owner.read_with(cx, |owner, _| owner.settings.enabled));
    assert!(
        owner.read_with(cx, |owner, _| owner.settings.baskets.is_empty()
            && owner.surfaces.is_empty())
    );
    assert!(
        std::fs::read_dir(root)
            .expect("empty-only cleanup")
            .next()
            .is_none()
    );
    assert!(endpoint.try_receive_command_for_contract_test().is_err());
}

#[gpui_kit::test]
fn desktop_management_explicit_show_retries_failed_expanded_surface(cx: &mut TestAppContext) {
    let (owner, endpoint, _directory, basket) = fixture(cx);
    owner.update(cx, |owner, cx| {
        owner.set_drawer_expanded(basket, true, true, cx)
    });
    cx.run_until_parked();
    let receipt = owner.read_with(cx, |owner, _| {
        owner.surfaces[&basket].pending.expect("current prepare").0
    });
    while endpoint.try_receive_command_for_contract_test().is_ok() {}
    deliver(
        &owner,
        receipt,
        PlatformCommandResult {
            success: false,
            error: Some("fixture_native_failure".into()),
            native_error_code: Some(5),
            data: None,
        },
        cx,
    );
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].phase),
        Phase::Failed
    );
    while endpoint.try_receive_command_for_contract_test().is_ok() {}
    owner.update(cx, |owner, cx| {
        owner.set_drawer_expanded(basket, true, true, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].phase),
        Phase::Policy
    );
    assert!(matches!(
        next(&endpoint).message,
        Message::PlatformCommand(PlatformCommand::SetWindowNoActivate(
            SetWindowNoActivateCommand { enabled: false, .. }
        ))
    ));
}

#[gpui_kit::test]
fn desktop_management_hidden_frame_retirement_never_reveals(cx: &mut TestAppContext) {
    let (owner, endpoint, _directory, basket) = fixture(cx);
    owner.update(cx, |owner, cx| {
        let epoch = owner.surfaces[&basket].epoch;
        owner.frame_drawer(basket, epoch, cx);
        owner.settings.enabled = false;
        owner.hide_drawers(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].phase),
        Phase::Hidden
    );
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        assert!(!matches!(
            envelope.message,
            Message::PlatformCommand(PlatformCommand::SetWindowVisibility(
                SetWindowVisibilityCommand { visible: true, .. }
            ))
        ));
    }
}

#[gpui_kit::test]
fn desktop_management_hidden_frame_mismatched_viewport_never_reveals(cx: &mut TestAppContext) {
    let (owner, endpoint, _directory, basket) = fixture(cx);
    complete_show(&owner, &endpoint, basket, cx);
    let window = owner.read_with(cx, |owner, _| owner.surfaces[&basket].window);
    cx.simulate_window_resize(window, size(px(17.), px(11.)));
    owner.update(cx, |owner, cx| {
        let epoch = owner.surfaces[&basket].epoch;
        owner.frame_drawer(basket, epoch, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].phase),
        Phase::Failed
    );
    assert!(owner.read_with(cx, |owner, _| owner.error().is_some()));
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        assert!(!matches!(
            envelope.message,
            Message::PlatformCommand(PlatformCommand::SetWindowVisibility(
                SetWindowVisibilityCommand { visible: true, .. }
            ))
        ));
    }
}

#[gpui_kit::test]
fn desktop_management_drawer_click_opens_sticky_without_activation_and_plain_hover_never_opens(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _dir, basket) = fixture(cx);
    complete_show(&owner, &endpoint, basket, cx);
    // Plain hover on a collapsed tab must never expand the drawer.
    owner.update(cx, |owner, cx| owner.drawer_hover(basket, true, false, cx));
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert!(
        !owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded),
        "plain hover must not auto-expand the drawer"
    );
    assert!(
        endpoint.try_receive_command_for_contract_test().is_err(),
        "plain hover on collapsed tab must not send native window commands"
    );
    // Clicking the tab opens sticky while keeping WS_EX_NOACTIVATE (explicit == false)
    // and uses the 1-IPC fast bounds path.
    owner.update(cx, |owner, cx| owner.open_drawer_by_click(basket, cx));
    cx.run_until_parked();
    assert!(owner.read_with(cx, |owner, _| {
        let surface = &owner.surfaces[&basket];
        surface.expanded && surface.sticky && !surface.explicit
    }));
    complete_show(&owner, &endpoint, basket, cx);
    // Moving the pointer out to grab desktop files must NOT auto-collapse a clicked drawer.
    owner.update(cx, |owner, cx| owner.drawer_hover(basket, false, false, cx));
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded),
        "clicked drawer must remain open when pointer leaves"
    );
    // Explicit collapse clears sticky and collapses.
    owner.update(cx, |owner, cx| {
        owner.set_drawer_expanded(basket, false, false, cx)
    });
    cx.run_until_parked();
    complete_show(&owner, &endpoint, basket, cx);
    assert!(!owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded));
    // External file drag-over on a collapsed tab still expands so users can drop onto it.
    owner.update(cx, |owner, cx| owner.drawer_hover(basket, true, true, cx));
    cx.executor().advance_clock(Duration::from_millis(250));
    cx.run_until_parked();
    assert!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded),
        "drag-over on collapsed tab must still expand for file drops"
    );
}

#[gpui_kit::test]
fn desktop_management_drawer_resize_saves_clamped_dip_without_replaying_entrance(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _dir, basket) = fixture(cx);
    complete_show(&owner, &endpoint, basket, cx);
    owner.update(cx, |owner, cx| owner.open_drawer_by_click(basket, cx));
    cx.run_until_parked();
    complete_show(&owner, &endpoint, basket, cx);
    let (hwnd, initial_rect, content_epoch_before) = owner.read_with(cx, |owner, _| {
        let surface = &owner.surfaces[&basket];
        (surface.hwnd, surface.rect(), surface.content_epoch)
    });
    // Docked Right -> dragging right edge is forbidden; dragging left+bottom is allowed.
    assert!(
        owner
            .read_with(cx, |owner, _| {
                owner.prepare_drawer_resize(basket, RESIZE_EDGE_RIGHT, hwnd)
            })
            .is_none()
    );
    let prepared = owner
        .read_with(cx, |owner, _| {
            owner.prepare_drawer_resize(basket, RESIZE_EDGE_LEFT | RESIZE_EDGE_BOTTOM, hwnd)
        })
        .expect("interior resize edges prepared");
    assert_eq!(
        prepared.drag.command.resize_edges,
        RESIZE_EDGE_LEFT | RESIZE_EDGE_BOTTOM
    );
    let token = prepared.token;
    let command = prepared.drag.command;
    owner.update(cx, |owner, cx| owner.adopt_tab_drag(prepared, cx));
    // 144 DPI = 1.5x scale -> 720x600 device px = 480x400 DIP.
    let final_rect = DesktopRect {
        left: initial_rect.right - 720,
        top: initial_rect.top,
        right: initial_rect.right,
        bottom: initial_rect.top + 600,
    };
    let reply = DesktopTabMoveReply {
        version: 1,
        operation_id: token,
        session_id: command.session_id,
        generation: command.generation,
        outcome: DesktopTabMoveOutcome::Changed,
        initial_bounds: Some(initial_rect),
        final_bounds: Some(final_rect),
        native_error_code: None,
    };
    deliver(
        &owner,
        token,
        success(Some(serde_json::to_string(&reply).expect("resize reply"))),
        cx,
    );
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.settings.baskets[0].panel_width),
        480.0
    );
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.settings.baskets[0].panel_height),
        400.0
    );
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].content_epoch),
        content_epoch_before,
        "resizing an already-expanded drawer must not replay the slide-out entrance animation"
    );
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.drawer_content_motion(basket)),
        None,
        "bounds update on an already-expanded drawer must not hide panel off-screen or re-trigger slide motion"
    );
}

#[gpui_kit::test]
fn desktop_management_drawer_outside_click_collapses_unpinned_and_respects_pin_and_setting(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _dir, basket) = fixture(cx);
    complete_show(&owner, &endpoint, basket, cx);
    owner.update(cx, |owner, cx| owner.open_drawer_by_click(basket, cx));
    cx.run_until_parked();
    complete_show(&owner, &endpoint, basket, cx);
    let hwnd = owner.read_with(cx, |owner, _| owner.surfaces[&basket].hwnd);
    // Bypass the 120ms same-click grace period in tests.
    owner.update(cx, |owner, _| {
        owner.surfaces.get_mut(&basket).expect("surface").opened_at =
            Some(Instant::now() - Duration::from_secs(1));
    });
    let click = |root_hwnd: i64| {
        PlatformNotification::Event(PlatformEvent::GlobalPointerPressed(
            nxtools_protocol::PointerPressContext {
                window_handle: root_hwnd,
                root_window_handle: root_hwnd,
                process_id: 99999,
                sampled_at_unix_ms: 1000,
                event_sequence: 1,
            },
        ))
    };
    // Click inside this drawer must NOT collapse it.
    owner.update(cx, |owner, cx| owner.handle(click(hwnd), cx));
    cx.run_until_parked();
    assert!(owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded));

    // When pinned, clicking outside must keep the drawer open.
    owner.update(cx, |owner, cx| owner.toggle_drawer_pin(basket, cx));
    owner.update(cx, |owner, cx| owner.handle(click(424242), cx));
    cx.run_until_parked();
    assert!(owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded));
    owner.update(cx, |owner, cx| owner.toggle_drawer_pin(basket, cx));

    // When auto_collapse_on_outside_click is disabled, clicking outside keeps it open.
    owner.update(cx, |owner, _| {
        owner.settings.baskets[0].auto_collapse_on_outside_click = false;
    });
    owner.update(cx, |owner, cx| owner.handle(click(424242), cx));
    cx.run_until_parked();
    assert!(owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded));

    // Re-enable setting: clicking outside collapses the unpinned drawer.
    owner.update(cx, |owner, _| {
        owner.settings.baskets[0].auto_collapse_on_outside_click = true;
    });
    owner.update(cx, |owner, cx| owner.handle(click(424242), cx));
    cx.run_until_parked();
    assert!(
        !owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded),
        "outside click must collapse unpinned drawer when enabled"
    );
}

#[gpui_kit::test]
fn desktop_management_drawer_open_completion_auto_collapses_unpinned(cx: &mut TestAppContext) {
    let (owner, endpoint, directory, basket) = fixture(cx);
    complete_show(&owner, &endpoint, basket, cx);
    owner.update(cx, |owner, cx| owner.open_drawer_by_click(basket, cx));
    cx.run_until_parked();
    complete_show(&owner, &endpoint, basket, cx);
    let item = directory.path().join("app.lnk");
    std::fs::write(&item, b"shortcut").expect("shortcut");
    owner.update(cx, |owner, cx| {
        owner.open_from_drawer(
            basket,
            item.clone(),
            nxtools_protocol::ShellOpenAction::Open,
            cx,
        )
    });
    let envelope = next(&endpoint);
    assert!(matches!(
        envelope.message,
        Message::PlatformCommand(PlatformCommand::OpenShellTarget(_))
    ));
    // While ShellOpenTarget is still in flight, the drawer remains open.
    assert!(owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded));
    // Once ShellOpenTarget succeeds, the unpinned drawer auto-collapses.
    deliver(&owner, envelope.id, success(None), cx);
    assert!(
        !owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded),
        "completed item open from unpinned drawer must auto-collapse"
    );
    complete_show(&owner, &endpoint, basket, cx);

    // When auto_collapse_on_open is disabled, successful open keeps the drawer expanded.
    owner.update(cx, |owner, cx| {
        owner.settings.baskets[0].auto_collapse_on_open = false;
        owner.open_drawer_by_click(basket, cx);
    });
    cx.run_until_parked();
    complete_show(&owner, &endpoint, basket, cx);
    owner.update(cx, |owner, cx| {
        owner.open_from_drawer(basket, item, nxtools_protocol::ShellOpenAction::Open, cx)
    });
    let envelope = next(&endpoint);
    deliver(&owner, envelope.id, success(None), cx);
    assert!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].expanded),
        "disabling auto_collapse_on_open must keep the drawer open after launching"
    );
}

#[gpui_kit::test]
fn desktop_management_search_activation_clears_noactivate_and_focuses_search_input(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _dir, basket) = fixture(cx);
    complete_show(&owner, &endpoint, basket, cx);
    owner.update(cx, |owner, cx| owner.open_drawer_by_click(basket, cx));
    cx.run_until_parked();
    complete_show(&owner, &endpoint, basket, cx);
    assert!(owner.read_with(cx, |owner, _| {
        let s = &owner.surfaces[&basket];
        s.expanded && s.sticky && !s.explicit && s.no_activate_applied == Some(true)
    }));

    // Activating the drawer for search clears WS_EX_NOACTIVATE so Win32 keyboard/IME reaches Input.
    owner.update(cx, |owner, cx| {
        owner.activate_drawer_for_search(basket, true, cx)
    });
    cx.run_until_parked();
    let policy = next(&endpoint);
    match policy.message {
        Message::PlatformCommand(PlatformCommand::SetWindowNoActivate(cmd)) => {
            assert!(
                !cmd.enabled,
                "search activation must clear WS_EX_NOACTIVATE"
            );
        }
        other => panic!("expected SetWindowNoActivate(false), got {other:?}"),
    }
    deliver(&owner, policy.id, success(None), cx);
    let topmost = next(&endpoint);
    assert!(matches!(
        topmost.message,
        Message::PlatformCommand(PlatformCommand::SetWindowTopmost(SetWindowTopmostCommand {
            enabled: true,
            ..
        }))
    ));
    deliver(&owner, topmost.id, success(None), cx);
    complete_show(&owner, &endpoint, basket, cx);
    // Drain ActivateWindow dispatched by focus_drawer.
    while endpoint.try_receive_command_for_contract_test().is_ok() {}
    assert!(owner.read_with(cx, |owner, _| {
        let s = &owner.surfaces[&basket];
        s.expanded
            && s.sticky
            && s.explicit
            && s.no_activate_applied == Some(false)
            && s.topmost_applied == Some(true)
            && s.origin.is_none()
    }));

    // Collapsing restores passive non-activating bottom policy.
    owner.update(cx, |owner, cx| owner.dismiss_drawer(basket, cx));
    cx.run_until_parked();
    let collapse_policy = next(&endpoint);
    match collapse_policy.message {
        Message::PlatformCommand(PlatformCommand::SetWindowNoActivate(cmd)) => {
            assert!(cmd.enabled, "collapse must re-enable WS_EX_NOACTIVATE");
        }
        other => panic!("expected SetWindowNoActivate(true), got {other:?}"),
    }
    deliver(&owner, collapse_policy.id, success(None), cx);
    let collapse_topmost = next(&endpoint);
    assert!(matches!(
        collapse_topmost.message,
        Message::PlatformCommand(PlatformCommand::SetWindowTopmost(SetWindowTopmostCommand {
            enabled: false,
            ..
        }))
    ));
}

#[gpui_kit::test]
fn desktop_management_drawer_expanded_is_topmost_and_collapsed_returns_to_bottom(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _dir, basket) = fixture(cx);
    // Initial collapsed tab applies bottom layer (topmost == false).
    complete_show(&owner, &endpoint, basket, cx);
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].topmost_applied),
        Some(false)
    );

    // Expanding by clicking the tab dispatches ApplyClientBounds(topmost: true) on the fast path.
    owner.update(cx, |owner, cx| owner.open_drawer_by_click(basket, cx));
    cx.run_until_parked();
    let expand_bounds = next(&endpoint);
    let Message::PlatformCommand(PlatformCommand::DesktopManagement(
        DesktopManagementCommand::ApplyClientBounds(expand_cmd),
    )) = expand_bounds.message
    else {
        panic!("expanding visible drawer must send ApplyClientBounds");
    };
    assert!(
        expand_cmd.topmost,
        "expanded drawer panel must request topmost Z-order"
    );
    let window = owner.read_with(cx, |owner, _| owner.surfaces[&basket].window);
    let dpi = owner.read_with(cx, |owner, _| owner.surfaces[&basket].placement.dpi);
    let scale = dpi as f32 / 96.;
    cx.simulate_window_resize(
        window,
        size(
            px((expand_cmd.bounds.right - expand_cmd.bounds.left) as f32 / scale),
            px((expand_cmd.bounds.bottom - expand_cmd.bounds.top) as f32 / scale),
        ),
    );
    deliver(
        &owner,
        expand_bounds.id,
        success(Some(
            serde_json::to_string(&DesktopClientBoundsReply {
                dpi,
                visible: true,
                ..bounds_reply(expand_cmd)
            })
            .expect("expanded bounds receipt"),
        )),
        cx,
    );
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].topmost_applied),
        Some(true)
    );

    // Collapsing back sends ApplyClientBounds(topmost: false) to sink the tab to HWND_BOTTOM.
    owner.update(cx, |owner, cx| {
        owner.set_drawer_expanded(basket, false, false, cx)
    });
    cx.run_until_parked();
    let collapse_bounds = next(&endpoint);
    let Message::PlatformCommand(PlatformCommand::DesktopManagement(
        DesktopManagementCommand::ApplyClientBounds(collapse_cmd),
    )) = collapse_bounds.message
    else {
        panic!("collapsing visible drawer must send ApplyClientBounds");
    };
    assert!(
        !collapse_cmd.topmost,
        "collapsed desktop tab must return to non-topmost bottom Z-order"
    );
    deliver(
        &owner,
        collapse_bounds.id,
        success(Some(
            serde_json::to_string(&DesktopClientBoundsReply {
                dpi,
                visible: true,
                ..bounds_reply(collapse_cmd)
            })
            .expect("collapsed bounds receipt"),
        )),
        cx,
    );
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.surfaces[&basket].topmost_applied),
        Some(false)
    );
}

#[gpui_kit::test]
fn desktop_management_rename_activation_focuses_rename_without_gpui_window_activate(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _dir, basket) = fixture(cx);
    complete_show(&owner, &endpoint, basket, cx);
    owner.update(cx, |owner, cx| owner.open_drawer_by_click(basket, cx));
    cx.run_until_parked();
    complete_show(&owner, &endpoint, basket, cx);

    let window = owner.read_with(cx, |owner, _| owner.surfaces[&basket].window);
    assert!(
        !window
            .update(cx, |_, window, _| window.is_window_active())
            .expect("drawer window"),
        "passive expanded drawer must start inactive"
    );

    owner.update(cx, |owner, cx| {
        owner.activate_drawer_for_rename(basket, true, cx);
        // Echoed focus notification while preparation is in flight must not double-activate.
        owner.activate_drawer_for_rename(basket, false, cx);
    });
    cx.run_until_parked();

    let policy = next(&endpoint);
    assert!(matches!(
        policy.message,
        Message::PlatformCommand(PlatformCommand::SetWindowNoActivate(
            SetWindowNoActivateCommand { enabled: false, .. }
        ))
    ));
    deliver(&owner, policy.id, success(None), cx);
    let topmost = next(&endpoint);
    assert!(matches!(
        topmost.message,
        Message::PlatformCommand(PlatformCommand::SetWindowTopmost(SetWindowTopmostCommand {
            enabled: true,
            ..
        }))
    ));
    deliver(&owner, topmost.id, success(None), cx);
    complete_show(&owner, &endpoint, basket, cx);

    let mut activate_count = 0usize;
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        if matches!(
            envelope.message,
            Message::PlatformCommand(PlatformCommand::ActivateWindow(_))
        ) {
            activate_count += 1;
        }
    }
    assert_eq!(
        activate_count, 1,
        "rename activation must dispatch exactly one native ActivateWindow command"
    );

    // Passive focus echo after Ready must not dispatch another native ActivateWindow.
    owner.update(cx, |owner, cx| {
        owner.activate_drawer_for_rename(basket, false, cx);
    });
    cx.run_until_parked();
    assert!(
        endpoint.try_receive_command_for_contract_test().is_err(),
        "focus echo on an already-explicit ready drawer must not re-send ActivateWindow"
    );

    let view = owner.read_with(cx, |owner, _| owner.surfaces[&basket].view.clone());
    assert!(
        window
            .update(cx, |_, window, cx| {
                view.read(cx).rename_focus_handle(cx).is_focused(window)
            })
            .expect("drawer focus"),
        "focus_drawer must focus the rename input"
    );
    assert!(
        !window
            .update(cx, |_, window, _| window.is_window_active())
            .expect("drawer window"),
        "focus_drawer must never call GPUI window.activate_window() on a hidden-created drawer (replays initial_placement)"
    );
}
