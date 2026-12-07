use super::*;
use gpui_kit::{AppContext, Entity, TestAppContext};
use nxtools_core::{DesktopBasket, DesktopEdge};
use nxtools_protocol::desktop_management::{
    DesktopMoveItemOutcome, DesktopMoveItemResult, DesktopMoveOutcome, DesktopMoveReply,
};
use nxtools_protocol::{Message, PlatformCommand, PlatformCommandResult};

pub(super) fn fixture(
    cx: &mut TestAppContext,
) -> (
    Entity<DesktopManagementApplication>,
    nxtools_ipc::PlatformServerEndpoint,
    tempfile::TempDir,
    Uuid,
) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().expect("owned fixture");
    let basket = directory.path().join("Documents/NxTools/Baskets/a1b2c3d4");
    std::fs::create_dir_all(&basket).expect("basket");
    let id = Uuid::new_v4();
    let mut config = AppConfig::default();
    config.desktop_management.enabled = true;
    config.desktop_management.baskets.push(DesktopBasket {
        id,
        name: "工作".into(),
        directory: basket,
        display_device_name: "DISPLAY-LEFT".into(),
        edge: DesktopEdge::Right,
        anchor: 0.45,
        panel_width: 360.0,
        panel_height: 320.0,
        layout: Default::default(),
        order: Vec::new(),
        auto_collapse_on_outside_click: true,
        auto_collapse_on_open: true,
        panel_opacity: 94,
        item_origins: Default::default(),
    });
    let config_path = directory.path().join("config.json");
    config.save_to(&config_path).expect("fixture config");
    let (bridge, endpoint) = nxtools_ipc::platform_bridge(32);
    endpoint.set_connected_for_contract_test(true);
    let owner = cx.new(|_| {
        DesktopManagementApplication::new(Rc::new(bridge), config, config_path, Vec::new())
    });
    (owner, endpoint, directory, id)
}

#[gpui_kit::test]
fn desktop_management_edit_commit_failure_retains_enabled_and_content(cx: &mut TestAppContext) {
    let (owner, _endpoint, directory, basket) = fixture(cx);
    let path = owner.read_with(cx, |owner, _| {
        owner.settings.baskets[0].directory.join("keep.txt")
    });
    std::fs::write(&path, "keep").expect("content");
    let correlation = Uuid::new_v4();
    owner.update(cx, |owner, cx| {
        owner.edit(
            Edit::Settings(DesktopManagementSettings {
                enabled: false,
                ..owner.settings.clone()
            }),
            correlation,
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.last_edit),
        Some((correlation, true))
    );
    assert!(!owner.read_with(cx, |owner, _| owner.settings.enabled));
    assert_eq!(
        std::fs::read(&path).expect("retained disabled content"),
        b"keep"
    );
    std::fs::write(directory.path().join("config.json"), "corrupt").expect("corrupt config");
    let failed = Uuid::new_v4();
    owner.update(cx, |owner, cx| {
        owner.edit(
            Edit::Rename {
                basket,
                name: "不应发布".into(),
            },
            failed,
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.last_edit),
        Some((failed, false))
    );
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.settings.baskets[0].name.clone()),
        "工作"
    );
    assert_eq!(
        std::fs::read(&path).expect("retained failed content"),
        b"keep"
    );
}

#[gpui_kit::test]
fn desktop_management_move_waits_for_current_actual_terminal_and_refreshes(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, directory, basket) = fixture(cx);
    let source = directory.path().join("fixture.lnk");
    std::fs::write(&source, "opaque shortcut").expect("source");
    let target = owner.read_with(cx, |owner, _| {
        owner.settings.baskets[0].directory.join("fixture.lnk")
    });
    owner.update(cx, |owner, cx| {
        owner.collect(basket, vec![source.clone()], 77, cx)
    });
    cx.run_until_parked();
    let envelope = endpoint
        .try_receive_command_for_contract_test()
        .expect("one move");
    let Message::PlatformCommand(PlatformCommand::DesktopManagement(
        nxtools_protocol::desktop_management::DesktopManagementCommand::Move(command),
    )) = envelope.message
    else {
        panic!("typed move")
    };
    assert!(source.is_file() && !target.exists());
    assert!(owner.read_with(cx, |owner, _| owner.pending_move.is_some()));
    assert!(endpoint.try_receive_command_for_contract_test().is_err());
    let mut reply = DesktopMoveReply {
        version: 1,
        operation_id: command.operation_id,
        session_id: command.session_id,
        generation: command.generation + 1,
        outcome: DesktopMoveOutcome::Moved,
        items: vec![DesktopMoveItemResult {
            source: source.to_string_lossy().into_owned(),
            destination: Some(target.to_string_lossy().into_owned()),
            outcome: DesktopMoveItemOutcome::Moved,
            native_error_code: None,
        }],
        native_error_code: None,
    };
    let deliver = |reply: &DesktopMoveReply, cx: &mut TestAppContext| {
        owner.update(cx, |owner, cx| {
            owner.handle(
                PlatformNotification::CommandResult {
                    correlation_id: envelope.id,
                    result: PlatformCommandResult {
                        success: true,
                        error: None,
                        native_error_code: None,
                        data: Some(serde_json::to_string(reply).expect("native receipt")),
                    },
                },
                cx,
            )
        })
    };
    deliver(&reply, cx);
    assert!(owner.read_with(cx, |owner, _| owner.pending_move.is_some()));
    std::fs::rename(&source, &target).expect("owned fixture native commit");
    reply.generation = command.generation;
    deliver(&reply, cx);
    cx.run_until_parked();
    assert!(owner.read_with(cx, |owner, _| owner.pending_move.is_none()));
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.snapshots[&basket].entries.len()),
        1
    );
    deliver(&reply, cx);
    cx.run_until_parked();
    assert!(endpoint.try_receive_command_for_contract_test().is_err());
    assert_eq!(
        std::fs::read(&target).expect("target retained"),
        b"opaque shortcut"
    );
}

#[gpui_kit::test]
fn desktop_management_listing_stale_generation_cannot_revive_unregistered_basket(
    cx: &mut TestAppContext,
) {
    let (owner, _endpoint, _directory, basket) = fixture(cx);
    let content = owner.read_with(cx, |owner, _| {
        owner.settings.baskets[0].directory.join("folder")
    });
    std::fs::create_dir(&content).expect("folder");
    std::fs::write(content.join("nested.txt"), "preserve").expect("nested");
    owner.update(cx, |owner, cx| owner.refresh(basket, cx));
    owner.update(cx, |owner, cx| {
        owner.edit(Edit::Unregister(basket), Uuid::new_v4(), cx)
    });
    cx.run_until_parked();
    assert!(owner.read_with(cx, |owner, _| owner.settings.baskets.is_empty()));
    assert!(!owner.read_with(cx, |owner, _| owner.snapshots.contains_key(&basket)));
    assert_eq!(
        std::fs::read(content.join("nested.txt")).expect("unregistered content retained"),
        b"preserve"
    );
}

fn terminal(id: Uuid) -> PlatformNotification {
    PlatformNotification::CommandResult {
        correlation_id: id,
        result: PlatformCommandResult {
            success: true,
            error: None,
            native_error_code: None,
            data: Some("{\"effect\":2}".into()),
        },
    }
}

#[gpui_kit::test]
fn desktop_management_one_native_gesture_reorders_after_exit_without_deleting(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, _directory, basket) = fixture(cx);
    let root = owner.read_with(cx, |owner, _| owner.settings.baskets[0].directory.clone());
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(root.join(name), name).expect("owned content");
    }
    owner.update(cx, |owner, cx| owner.refresh(basket, cx));
    cx.run_until_parked();
    let paths = vec![root.join("c.txt")];
    owner.update(cx, |owner, cx| {
        owner.begin_drag(basket, paths.clone(), 77, cx)
    });
    let envelope = endpoint
        .try_receive_command_for_contract_test()
        .expect("one native gesture");
    let Message::PlatformCommand(PlatformCommand::BeginFileDrag(command)) = envelope.message else {
        panic!("native drag")
    };
    assert!(command.prefer_move);
    let token = owner
        .read_with(cx, |owner, _| owner.drag_token(&paths))
        .expect("current gesture");
    owner.update(cx, |owner, cx| owner.handle(terminal(envelope.id), cx));
    owner.update(cx, |owner, cx| {
        owner.drop_paths(
            basket,
            paths.clone(),
            Some("a.txt".into()),
            Some(token),
            77,
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.settings.baskets[0].order.clone()),
        ["c.txt", "a.txt", "b.txt"]
    );
    owner.update(cx, |owner, cx| {
        owner.drop_paths(basket, paths.clone(), None, Some(token), 77, cx)
    });
    owner.update(cx, |owner, cx| owner.handle(terminal(envelope.id), cx));
    cx.run_until_parked();
    assert!(endpoint.try_receive_command_for_contract_test().is_err());
    for name in ["a.txt", "b.txt", "c.txt"] {
        assert!(root.join(name).is_file());
    }
    assert!(
        owner
            .read_with(cx, |owner, _| owner.drag_token(&paths))
            .is_none()
    );
}

#[gpui_kit::test]
fn desktop_management_cross_basket_drop_submits_once_and_external_effect_never_deletes(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, directory, basket) = fixture(cx);
    let source = owner.read_with(cx, |owner, _| {
        owner.settings.baskets[0].directory.join("folder")
    });
    std::fs::create_dir(&source).expect("folder");
    std::fs::write(source.join("keep.txt"), "keep").expect("child");
    let target_dir = directory.path().join("second");
    std::fs::create_dir(&target_dir).expect("second basket");
    let target = Uuid::new_v4();
    owner.update(cx, |owner, _| {
        let mut second = owner.settings.baskets[0].clone();
        second.id = target;
        second.directory = target_dir;
        owner.settings.baskets.push(second);
    });
    let paths = vec![source.clone()];
    owner.update(cx, |owner, cx| {
        owner.begin_drag(basket, paths.clone(), 77, cx)
    });
    let drag = endpoint
        .try_receive_command_for_contract_test()
        .expect("drag");
    let token = owner
        .read_with(cx, |owner, _| owner.drag_token(&paths))
        .expect("token");
    owner.update(cx, |owner, cx| {
        owner.drop_paths(target, paths.clone(), None, Some(token), 78, cx)
    });
    owner.update(cx, |owner, cx| {
        owner.drop_paths(target, paths.clone(), None, Some(token), 78, cx)
    });
    cx.run_until_parked();
    let movement = endpoint
        .try_receive_command_for_contract_test()
        .expect("one move");
    assert!(matches!(
        movement.message,
        Message::PlatformCommand(PlatformCommand::DesktopManagement(
            DesktopManagementCommand::Move(_)
        ))
    ));
    assert!(endpoint.try_receive_command_for_contract_test().is_err());
    owner.update(cx, |owner, cx| owner.handle(terminal(drag.id), cx));
    cx.run_until_parked();
    assert_eq!(
        std::fs::read(source.join("keep.txt")).expect("no source-side delete"),
        b"keep"
    );
    assert!(owner.read_with(cx, |owner, _| owner.pending_move.is_some()));
}

#[gpui_kit::test]
fn desktop_management_preflight_cancel_and_failed_create_preserve_content(cx: &mut TestAppContext) {
    let (owner, endpoint, directory, basket) = fixture(cx);
    let source = directory.path().join("file.txt");
    std::fs::write(&source, "keep").expect("source");
    owner.update(cx, |owner, cx| {
        owner.collect(basket, vec![source.clone()], 77, cx);
        owner.cancel_move(cx);
    });
    cx.run_until_parked();
    assert!(endpoint.try_receive_command_for_contract_test().is_err());
    assert!(owner.read_with(cx, |owner, _| owner.pending_move.is_none()));
    assert_eq!(
        std::fs::read(&source).expect("cancel retains source"),
        b"keep"
    );
    std::fs::write(directory.path().join("config.json"), "corrupt").expect("broken config");
    let root = directory.path().join("independent");
    let id = Uuid::new_v4();
    owner.update(cx, |owner, cx| {
        owner.edit(
            Edit::Create {
                name: "new".into(),
                root: root.clone(),
                display_device_name: "LEFT".into(),
            },
            id,
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.last_edit),
        Some((id, false))
    );
    assert!(!root.join("new").exists());
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.settings.baskets.len()),
        1
    );
}

#[gpui_kit::test]
fn desktop_management_partial_restore_reads_actual_children_and_keeps_basket(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, directory, basket) = fixture(cx);
    let root = owner.read_with(cx, |owner, _| owner.settings.baskets[0].directory.clone());
    let desktop = directory.path().join("relocated-desktop");
    std::fs::create_dir(&desktop).expect("owned desktop");
    for name in ["file.txt", "shortcut.lnk"] {
        std::fs::write(root.join(name), name).expect("content");
    }
    owner.update(cx, |owner, _| {
        owner.environment = Some(DesktopEnvironment {
            documents_directory: None,
            desktop_directory: desktop.to_string_lossy().into_owned(),
            public_desktop_directory: None,
            cursor_device_name: "LEFT".into(),
            displays: Vec::new(),
        })
    });
    owner.update(cx, |owner, cx| owner.restore(basket, 77, cx));
    cx.run_until_parked();
    let envelope = endpoint
        .try_receive_command_for_contract_test()
        .expect("fresh restore");
    let Message::PlatformCommand(PlatformCommand::DesktopManagement(
        DesktopManagementCommand::Move(command),
    )) = envelope.message
    else {
        panic!("move")
    };
    assert_eq!(command.paths.len(), 2);
    assert_eq!(PathBuf::from(&command.destination_directory), desktop);
    std::fs::rename(root.join("file.txt"), desktop.join("file.txt"))
        .expect("one actual fixture commit");
    let reply = DesktopMoveReply {
        version: 1,
        operation_id: command.operation_id,
        session_id: command.session_id,
        generation: command.generation,
        outcome: DesktopMoveOutcome::Partial,
        items: command
            .paths
            .iter()
            .map(|source| DesktopMoveItemResult {
                source: source.clone(),
                destination: None,
                outcome: if source.ends_with("file.txt") {
                    DesktopMoveItemOutcome::Moved
                } else {
                    DesktopMoveItemOutcome::Skipped
                },
                native_error_code: None,
            })
            .collect(),
        native_error_code: None,
    };
    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::CommandResult {
                correlation_id: envelope.id,
                result: PlatformCommandResult {
                    success: true,
                    error: None,
                    native_error_code: None,
                    data: Some(serde_json::to_string(&reply).expect("reply")),
                },
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert!(owner.read_with(cx, |owner, _| {
        owner.settings.baskets.iter().any(|item| item.id == basket)
    }));
    assert!(root.join("shortcut.lnk").is_file() && desktop.join("file.txt").is_file());
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.snapshots[&basket].entries.len()),
        1
    );
    assert!(owner.read_with(cx, |owner, _| owner.error.is_some()));
}

#[gpui_kit::test]
fn desktop_management_cancel_ack_does_not_release_native_move_or_replay_after_disconnect(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, directory, basket) = fixture(cx);
    let source = directory.path().join("keep.txt");
    std::fs::write(&source, "keep").expect("source");
    owner.update(cx, |owner, cx| {
        owner.collect(basket, vec![source.clone()], 77, cx)
    });
    cx.run_until_parked();
    let movement = endpoint
        .try_receive_command_for_contract_test()
        .expect("move");
    let Message::PlatformCommand(PlatformCommand::DesktopManagement(
        DesktopManagementCommand::Move(command),
    )) = movement.message
    else {
        panic!("move command")
    };
    owner.update(cx, |owner, cx| owner.cancel_move(cx));
    let cancel = endpoint
        .try_receive_command_for_contract_test()
        .expect("cancel");
    assert!(
        matches!(cancel.message, Message::PlatformCommand(PlatformCommand::DesktopManagement(DesktopManagementCommand::Cancel(identity))) if identity.operation_id == command.operation_id && identity.session_id == command.session_id && identity.generation == command.generation)
    );
    owner.update(cx, |owner, cx| owner.handle(terminal(cancel.id), cx));
    assert!(owner.read_with(cx, |owner, _| owner.pending_move.is_some()));
    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::Disconnected {
                generation: 1,
                pending_command_ids: vec![movement.id],
            },
            cx,
        )
    });
    owner.update(cx, |owner, cx| {
        owner.handle(PlatformNotification::Connected, cx)
    });
    cx.run_until_parked();
    assert!(owner.read_with(cx, |owner, _| owner.pending_move.is_none()));
    let query = endpoint
        .try_receive_command_for_contract_test()
        .expect("environment query");
    assert!(matches!(
        query.message,
        Message::PlatformCommand(PlatformCommand::DesktopManagement(
            DesktopManagementCommand::QueryEnvironment
        ))
    ));
    assert!(endpoint.try_receive_command_for_contract_test().is_err());
    assert_eq!(std::fs::read(source).expect("retained source"), b"keep");
}

#[gpui_kit::test]
fn desktop_management_owned_directory_picker_publishes_raw_path_without_creation(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, directory, _basket) = fixture(cx);
    let root = directory.path().join("not-created-by-picker");
    let id = Uuid::new_v4();
    owner.update(cx, |owner, cx| {
        owner.pick_directory(id, 77, directory.path().to_path_buf(), cx)
    });
    let envelope = endpoint
        .try_receive_command_for_contract_test()
        .expect("owned picker");
    let Message::PlatformCommand(PlatformCommand::PickDirectory(command)) = envelope.message else {
        panic!("existing picker")
    };
    assert_eq!(command.source_window_handle, 77);
    assert_eq!(command.source_process_id, std::process::id());
    assert_eq!(envelope.id, id);
    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::CommandResult {
                correlation_id: id,
                result: PlatformCommandResult {
                    success: true,
                    error: None,
                    native_error_code: None,
                    data: Some(root.to_string_lossy().into_owned()),
                },
            },
            cx,
        )
    });
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.directory_selection.clone()),
        Some((id, Some(root.clone())))
    );
    assert!(!root.exists());
    assert!(!owner.read_with(cx, |owner, _| owner.busy()));
}

#[gpui_kit::test]
fn desktop_management_create_remove_empty_and_unregister_keep_real_directories(
    cx: &mut TestAppContext,
) {
    let (owner, _endpoint, directory, original) = fixture(cx);
    let root = directory.path().join("independent-collection");
    owner.update(cx, |owner, cx| {
        owner.edit(
            Edit::Create {
                name: "资料".into(),
                root: root.clone(),
                display_device_name: "LEFT".into(),
            },
            Uuid::new_v4(),
            cx,
        )
    });
    cx.run_until_parked();
    let created = owner.read_with(cx, |owner, _| {
        owner
            .settings
            .baskets
            .iter()
            .find(|basket| basket.id != original)
            .expect("created basket")
            .clone()
    });
    assert!(created.directory.is_dir());
    assert!(
        !created.directory.to_string_lossy().starts_with(r"\\?\"),
        "created basket directory must not persist a verbatim Windows prefix"
    );
    assert!(
        created
            .directory
            .starts_with(storage::strip_windows_verbatim_prefix(
                &root.canonicalize().expect("independent root")
            ))
    );
    assert_eq!(created.name, "资料");
    std::fs::write(created.directory.join("keep.lnk"), "opaque shortcut").expect("user content");
    let failed = Uuid::new_v4();
    owner.update(cx, |owner, cx| {
        owner.edit(Edit::RemoveEmpty(created.id), failed, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.last_edit),
        Some((failed, false))
    );
    assert!(owner.read_with(cx, |owner, _| {
        owner
            .settings
            .baskets
            .iter()
            .any(|basket| basket.id == created.id)
    }));
    owner.update(cx, |owner, cx| {
        owner.edit(Edit::Unregister(created.id), Uuid::new_v4(), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        std::fs::read(created.directory.join("keep.lnk")).expect("unregistered directory retained"),
        b"opaque shortcut"
    );
    owner.update(cx, |owner, cx| {
        owner.edit(
            Edit::Create {
                name: "资料".into(),
                root,
                display_device_name: "RIGHT".into(),
            },
            Uuid::new_v4(),
            cx,
        )
    });
    cx.run_until_parked();
    let empty = owner.read_with(cx, |owner, _| {
        owner
            .settings
            .baskets
            .iter()
            .find(|basket| basket.id != original)
            .expect("second basket")
            .clone()
    });
    assert_ne!(empty.directory, created.directory);
    owner.update(cx, |owner, cx| {
        owner.edit(Edit::RemoveEmpty(empty.id), Uuid::new_v4(), cx)
    });
    cx.run_until_parked();
    assert!(!empty.directory.exists());
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.settings.baskets.len()),
        1
    );
    assert!(created.directory.join("keep.lnk").is_file());
}

#[gpui_kit::test]
fn desktop_management_open_and_icon_use_original_shell_owners(cx: &mut TestAppContext) {
    let (owner, endpoint, directory, basket) = fixture(cx);
    let root = owner.read_with(cx, |owner, _| owner.settings.baskets[0].directory.clone());
    for name in ["shortcut.lnk", "plain.txt", "folder"] {
        let path = root.join(name);
        if name == "folder" {
            std::fs::create_dir(&path).expect("folder");
        } else {
            std::fs::write(&path, b"owned content").expect("file");
        }
        owner.update(cx, |owner, cx| {
            owner.open(path.clone(), nxtools_protocol::ShellOpenAction::Open, cx)
        });
        let envelope = endpoint
            .try_receive_command_for_contract_test()
            .expect("Shell open");
        let Message::PlatformCommand(PlatformCommand::OpenShellTarget(command)) = envelope.message
        else {
            panic!("original Shell owner");
        };
        assert_eq!(command.target, path.to_string_lossy());
        owner.update(cx, |owner, cx| {
            owner.handle(
                PlatformNotification::CommandResult {
                    correlation_id: envelope.id,
                    result: PlatformCommandResult {
                        success: true,
                        error: None,
                        native_error_code: None,
                        data: None,
                    },
                },
                cx,
            )
        });
    }
    owner.update(cx, |owner, cx| owner.refresh(basket, cx));
    cx.run_until_parked();
    let target = root.join("shortcut.lnk");
    owner.update(cx, |owner, cx| {
        owner.request_drawer_icons(basket, vec![target.clone()], cx)
    });
    let envelope = endpoint
        .try_receive_command_for_contract_test()
        .expect("original icon request");
    let Message::PlatformCommand(PlatformCommand::ExtractShellIcon(command)) = envelope.message
    else {
        panic!("original icon owner");
    };
    assert_eq!(command.target, target.to_string_lossy());
    let icon = directory.path().join("owned-icon.png");
    std::fs::write(&icon, crate::icons::ONE_PIXEL_PNG).expect("icon");
    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::CommandResult {
                correlation_id: envelope.id,
                result: PlatformCommandResult {
                    success: true,
                    error: None,
                    native_error_code: None,
                    data: Some(icon.to_string_lossy().into_owned()),
                },
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.drawer_icon(&target).cloned()),
        Some(icon)
    );
    assert_eq!(
        std::fs::read(target).expect("unchanged shortcut"),
        b"owned content"
    );
}

#[gpui_kit::test]
fn desktop_management_drawer_icons_retry_transient_sta_busy_without_blacklisting(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, directory, basket) = fixture(cx);
    let root = owner.read_with(cx, |owner, _| owner.settings.baskets[0].directory.clone());
    let target = root.join("busy-folder");
    std::fs::create_dir_all(&target).expect("folder fixture");
    owner.update(cx, |owner, cx| owner.refresh(basket, cx));
    cx.run_until_parked();

    owner.update(cx, |owner, cx| {
        owner.request_drawer_icons(basket, vec![target.clone()], cx)
    });
    let first = endpoint
        .try_receive_command_for_contract_test()
        .expect("first icon attempt");
    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::CommandResult {
                correlation_id: first.id,
                result: PlatformCommandResult {
                    success: false,
                    error: Some("shell_icon_sta_unavailable".into()),
                    native_error_code: None,
                    data: None,
                },
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert!(
        owner.read_with(cx, |owner, _| owner.drawer_icon_missing(&target)),
        "transient shell_icon_sta_unavailable must remain retryable instead of permanently failing"
    );

    // Retry immediately succeeds and caches the real PNG icon.
    owner.update(cx, |owner, cx| {
        owner.request_drawer_icons(basket, vec![target.clone()], cx)
    });
    let second = endpoint
        .try_receive_command_for_contract_test()
        .expect("retried icon attempt");
    let icon = directory.path().join("retried-folder.png");
    std::fs::write(&icon, crate::icons::ONE_PIXEL_PNG).expect("icon");
    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::CommandResult {
                correlation_id: second.id,
                result: PlatformCommandResult {
                    success: true,
                    error: None,
                    native_error_code: None,
                    data: Some(icon.to_string_lossy().into_owned()),
                },
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(
        owner.read_with(cx, |owner, _| owner.drawer_icon(&target).cloned()),
        Some(icon)
    );
}

#[gpui_kit::test]
fn desktop_management_verbatim_basket_normalizes_move_paths_and_routes_errors_to_notifications(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, directory, basket) = fixture(cx);
    let center = cx.new(|_| crate::notifications::NotificationCenter::default());
    cx.update(|cx| crate::notifications::register(&center, cx));
    let actual_dir = owner.read_with(cx, |owner, _| owner.settings.baskets[0].directory.clone());
    let verbatim_dir = actual_dir.canonicalize().expect("canonical verbatim dir");
    owner.update(cx, |owner, _| {
        owner.settings.baskets[0].directory = verbatim_dir;
    });
    let source = directory.path().join("app.lnk");
    std::fs::write(&source, "opaque shortcut").expect("source shortcut");
    let verbatim_source = source.canonicalize().expect("canonical verbatim source");
    owner.update(cx, |owner, cx| {
        owner.collect(basket, vec![verbatim_source], 77, cx)
    });
    cx.run_until_parked();
    let envelope = endpoint
        .try_receive_command_for_contract_test()
        .expect("normalized move command");
    let Message::PlatformCommand(PlatformCommand::DesktopManagement(
        DesktopManagementCommand::Move(command),
    )) = envelope.message
    else {
        panic!("expected desktop move command")
    };
    assert!(
        !command.destination_directory.starts_with(r"\\?\")
            && command.paths.iter().all(|path| !path.starts_with(r"\\?\")),
        "Shell move command must never carry verbatim \\\\?\\ prefixes"
    );
    let reply = DesktopMoveReply {
        version: 1,
        operation_id: command.operation_id,
        session_id: command.session_id,
        generation: command.generation,
        outcome: DesktopMoveOutcome::Failed,
        items: vec![DesktopMoveItemResult {
            source: command.paths[0].clone(),
            destination: None,
            outcome: DesktopMoveItemOutcome::Failed,
            native_error_code: Some(-2147024891),
        }],
        native_error_code: Some(-2147024891),
    };
    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::CommandResult {
                correlation_id: envelope.id,
                result: PlatformCommandResult {
                    success: true,
                    error: None,
                    native_error_code: Some(-2147024891),
                    data: Some(serde_json::to_string(&reply).expect("failed reply")),
                },
            },
            cx,
        )
    });
    cx.run_until_parked();
    let notes = center.read_with(cx, |center, _| center.items().to_vec());
    assert_eq!(
        notes.len(),
        1,
        "move failure must publish to NotificationCenter"
    );
    assert_eq!(notes[0].title, "桌面管理");
    assert_eq!(
        notes[0].level,
        crate::notifications::NotificationLevel::Error
    );
    assert!(
        notes[0].message.contains("权限"),
        "access-denied move failure should give actionable guidance: {}",
        notes[0].message
    );
}

#[gpui_kit::test]
fn desktop_management_records_item_origins_preserves_across_transfer_and_restores_to_original_folders_with_desktop_fallback(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, directory, basket1) = fixture(cx);
    let config_path = directory.path().join("config.json");
    let basket1_dir = owner.read_with(cx, |owner, _| owner.settings.baskets[0].directory.clone());
    let work_dir = directory.path().join("Work");
    let gone_dir = directory.path().join("Gone");
    let desktop_dir = directory.path().join("Desktop");
    let root_dir = directory.path().join("Documents/NxTools/Baskets");
    std::fs::create_dir_all(&work_dir).expect("work dir");
    std::fs::create_dir_all(&gone_dir).expect("gone dir");
    std::fs::create_dir_all(&desktop_dir).expect("desktop dir");

    // Create Basket 2 for cross-basket transfer origin inheritance check.
    owner.update(cx, |owner, cx| {
        owner.environment = Some(DesktopEnvironment {
            documents_directory: None,
            desktop_directory: desktop_dir.to_string_lossy().into_owned(),
            public_desktop_directory: None,
            cursor_device_name: "DISPLAY-LEFT".into(),
            displays: Vec::new(),
        });
        owner.edit(
            Edit::Create {
                name: "第二筐".into(),
                root: root_dir,
                display_device_name: "DISPLAY-LEFT".into(),
            },
            Uuid::new_v4(),
            cx,
        );
    });
    cx.run_until_parked();
    let basket2 = owner.read_with(cx, |owner, _| owner.settings.baskets[1].id);
    let basket2_dir = owner.read_with(cx, |owner, _| owner.settings.baskets[1].directory.clone());

    let deliver_moved = |endpoint: &nxtools_ipc::PlatformServerEndpoint,
                         owner: &Entity<DesktopManagementApplication>,
                         cx: &mut TestAppContext|
     -> DesktopMoveCommand {
        let envelope = endpoint
            .try_receive_command_for_contract_test()
            .expect("dispatched move");
        let Message::PlatformCommand(PlatformCommand::DesktopManagement(
            DesktopManagementCommand::Move(command),
        )) = envelope.message
        else {
            panic!("expected move command");
        };
        let dest = PathBuf::from(&command.destination_directory);
        let items: Vec<_> = command
            .paths
            .iter()
            .map(|source| {
                let src = PathBuf::from(source);
                let dst = dest.join(src.file_name().expect("file name"));
                std::fs::rename(&src, &dst).expect("simulate Shell move");
                DesktopMoveItemResult {
                    source: source.clone(),
                    destination: Some(dst.to_string_lossy().into_owned()),
                    outcome: DesktopMoveItemOutcome::Moved,
                    native_error_code: None,
                }
            })
            .collect();
        let reply = DesktopMoveReply {
            version: 1,
            operation_id: command.operation_id,
            session_id: command.session_id,
            generation: command.generation,
            outcome: DesktopMoveOutcome::Moved,
            items,
            native_error_code: None,
        };
        owner.update(cx, |owner, cx| {
            owner.handle(
                PlatformNotification::CommandResult {
                    correlation_id: envelope.id,
                    result: PlatformCommandResult {
                        success: true,
                        error: None,
                        native_error_code: None,
                        data: Some(serde_json::to_string(&reply).expect("reply")),
                    },
                },
                cx,
            )
        });
        cx.run_until_parked();
        command
    };

    // 1. Move files from Work and Gone into Basket 1.
    let report = work_dir.join("report.pdf");
    let carried = work_dir.join("carried.txt");
    let temp_item = gone_dir.join("temp.txt");
    std::fs::write(&report, b"report").expect("report");
    std::fs::write(&carried, b"carried").expect("carried");
    std::fs::write(&temp_item, b"temp").expect("temp");
    owner.update(cx, |owner, cx| {
        owner.collect(basket1, vec![report, carried, temp_item], 77, cx)
    });
    cx.run_until_parked();
    deliver_moved(&endpoint, &owner, cx);

    let persisted = AppConfig::load_from(&config_path).expect("persisted origins");
    let b1 = persisted
        .desktop_management
        .baskets
        .iter()
        .find(|b| b.id == basket1)
        .expect("basket1");
    assert_eq!(b1.item_origins.get("report.pdf"), Some(&work_dir));
    assert_eq!(b1.item_origins.get("carried.txt"), Some(&work_dir));
    assert_eq!(b1.item_origins.get("temp.txt"), Some(&gone_dir));

    // 2. Transfer carried.txt from Basket 1 -> Basket 2: original Work origin must carry over!
    owner.update(cx, |owner, cx| {
        owner.collect(basket2, vec![basket1_dir.join("carried.txt")], 77, cx)
    });
    cx.run_until_parked();
    deliver_moved(&endpoint, &owner, cx);
    let persisted = AppConfig::load_from(&config_path).expect("after transfer");
    let b1 = persisted
        .desktop_management
        .baskets
        .iter()
        .find(|b| b.id == basket1)
        .expect("basket1");
    let b2 = persisted
        .desktop_management
        .baskets
        .iter()
        .find(|b| b.id == basket2)
        .expect("basket2");
    assert!(!b1.item_origins.contains_key("carried.txt"));
    assert_eq!(
        b2.item_origins.get("carried.txt"),
        Some(&work_dir),
        "transferring between baskets must preserve the original external folder"
    );
    assert!(basket2_dir.join("carried.txt").is_file());

    // 3. Delete Gone dir and place an unrecorded legacy file in Basket 1, then restore Basket 1.
    std::fs::remove_dir(&gone_dir).expect("delete original Gone dir");
    std::fs::write(basket1_dir.join("legacy.lnk"), b"legacy").expect("legacy");
    owner.update(cx, |owner, cx| owner.restore(basket1, 77, cx));
    cx.run_until_parked();

    // Batch 1 restores report.pdf directly back to Work.
    let batch1 = deliver_moved(&endpoint, &owner, cx);
    assert_eq!(PathBuf::from(&batch1.destination_directory), work_dir);
    assert_eq!(batch1.paths.len(), 1);
    assert!(batch1.paths[0].ends_with("report.pdf"));
    assert!(work_dir.join("report.pdf").is_file());

    // Batch 2 falls back to Desktop for temp.txt (missing Gone dir) and legacy.lnk (no origin).
    let batch2 = deliver_moved(&endpoint, &owner, cx);
    assert_eq!(PathBuf::from(&batch2.destination_directory), desktop_dir);
    assert_eq!(batch2.paths.len(), 2);
    assert!(desktop_dir.join("temp.txt").is_file());
    assert!(desktop_dir.join("legacy.lnk").is_file());

    // After all batches succeed, Basket 1's empty folder is removed and unregistered.
    assert!(!basket1_dir.exists());
    assert!(owner.read_with(cx, |owner, _| {
        !owner.settings.baskets.iter().any(|b| b.id == basket1) && !owner.busy()
    }));
}

#[gpui_kit::test]
fn desktop_management_multi_batch_restore_stops_and_keeps_basket_when_first_batch_skips(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, directory, basket) = fixture(cx);
    let basket_dir = owner.read_with(cx, |owner, _| owner.settings.baskets[0].directory.clone());
    let work_dir = directory.path().join("Work");
    let desktop_dir = directory.path().join("Desktop");
    std::fs::create_dir_all(&work_dir).expect("work");
    std::fs::create_dir_all(&desktop_dir).expect("desktop");
    std::fs::write(basket_dir.join("a.txt"), b"a").expect("a");
    std::fs::write(basket_dir.join("b.txt"), b"b").expect("b");
    owner.update(cx, |owner, _| {
        owner.settings.baskets[0]
            .item_origins
            .insert("a.txt".into(), work_dir.clone());
        owner.environment = Some(DesktopEnvironment {
            documents_directory: None,
            desktop_directory: desktop_dir.to_string_lossy().into_owned(),
            public_desktop_directory: None,
            cursor_device_name: "DISPLAY-LEFT".into(),
            displays: Vec::new(),
        });
    });
    owner.update(cx, |owner, cx| owner.restore(basket, 77, cx));
    cx.run_until_parked();
    let envelope = endpoint
        .try_receive_command_for_contract_test()
        .expect("batch 1");
    let Message::PlatformCommand(PlatformCommand::DesktopManagement(
        DesktopManagementCommand::Move(command),
    )) = envelope.message
    else {
        panic!("move");
    };
    assert_eq!(PathBuf::from(&command.destination_directory), work_dir);
    let reply = DesktopMoveReply {
        version: 1,
        operation_id: command.operation_id,
        session_id: command.session_id,
        generation: command.generation,
        outcome: DesktopMoveOutcome::Skipped,
        items: vec![DesktopMoveItemResult {
            source: command.paths[0].clone(),
            destination: None,
            outcome: DesktopMoveItemOutcome::Skipped,
            native_error_code: None,
        }],
        native_error_code: None,
    };
    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::CommandResult {
                correlation_id: envelope.id,
                result: PlatformCommandResult {
                    success: true,
                    error: None,
                    native_error_code: None,
                    data: Some(serde_json::to_string(&reply).expect("reply")),
                },
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert!(
        endpoint.try_receive_command_for_contract_test().is_err(),
        "batch 2 must NOT run when batch 1 skipped"
    );
    assert!(owner.read_with(cx, |owner, _| {
        owner.settings.baskets.iter().any(|b| b.id == basket) && !owner.busy()
    }));
    assert!(basket_dir.join("a.txt").is_file() && basket_dir.join("b.txt").is_file());
}

#[gpui_kit::test]
fn shortcut_sync_dispatches_inspect_sync_and_respects_suppression_and_toggle(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, dir, basket) = fixture(cx);
    let desktop_dir = dir.path().join("Desktop");
    std::fs::create_dir(&desktop_dir).expect("desktop dir");
    let basket_dir = owner.read_with(cx, |owner, _| owner.settings.baskets[0].directory.clone());
    let desktop_lnk = desktop_dir.join("WeChat.lnk");
    let basket_lnk = basket_dir.join("WeChat.lnk");
    std::fs::write(&desktop_lnk, "v2").expect("desktop shortcut");
    std::fs::write(&basket_lnk, "v1").expect("basket shortcut");

    owner.update(cx, |owner, _| {
        owner.settings.baskets[0]
            .item_origins
            .insert("WeChat.lnk".into(), desktop_dir.clone());
        owner.environment = Some(DesktopEnvironment {
            documents_directory: None,
            desktop_directory: desktop_dir.to_string_lossy().into_owned(),
            public_desktop_directory: None,
            cursor_device_name: "DISPLAY-LEFT".into(),
            displays: Vec::new(),
        });
    });

    // Event triggers scan -> InspectShortcuts.
    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::Event(PlatformEvent::DesktopShortcutsChanged(
                nxtools_protocol::desktop_management::DesktopShortcutsChanged {
                    correlation_id: Uuid::new_v4(),
                },
            )),
            cx,
        );
    });
    cx.run_until_parked();
    let inspect_env = endpoint
        .try_receive_command_for_contract_test()
        .expect("InspectShortcuts command");
    let Message::PlatformCommand(PlatformCommand::DesktopManagement(
        DesktopManagementCommand::InspectShortcuts(inspect_cmd),
    )) = inspect_env.message
    else {
        panic!("expected InspectShortcuts");
    };
    assert_eq!(inspect_cmd.paths.len(), 2);

    // Reply with upgraded target -> Rust dispatches SyncDuplicateShortcut with update_basket_copy = true.
    let inspect_reply = nxtools_protocol::desktop_management::DesktopInspectShortcutsReply {
        items: vec![
            nxtools_protocol::desktop_management::DesktopShortcutMetadata {
                path: desktop_lnk.to_string_lossy().into_owned(),
                target_path: Some(r"C:\Apps\WeChat\4.0.2\WeChat.exe".into()),
                arguments: None,
                app_user_model_id: None,
                url: None,
                target_exists: Some(true),
            },
            nxtools_protocol::desktop_management::DesktopShortcutMetadata {
                path: basket_lnk.to_string_lossy().into_owned(),
                target_path: Some(r"C:\Apps\WeChat\4.0.1\WeChat.exe".into()),
                arguments: None,
                app_user_model_id: None,
                url: None,
                target_exists: Some(false),
            },
        ],
    };
    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::CommandResult {
                correlation_id: inspect_env.id,
                result: PlatformCommandResult {
                    success: true,
                    error: None,
                    native_error_code: None,
                    data: Some(serde_json::to_string(&inspect_reply).expect("inspect reply")),
                },
            },
            cx,
        );
    });
    cx.run_until_parked();

    let sync_env = endpoint
        .try_receive_command_for_contract_test()
        .expect("SyncDuplicateShortcut command");
    let Message::PlatformCommand(PlatformCommand::DesktopManagement(
        DesktopManagementCommand::SyncDuplicateShortcut(sync_cmd),
    )) = sync_env.message
    else {
        panic!("expected SyncDuplicateShortcut");
    };
    assert!(sync_cmd.update_basket_copy);
    assert_eq!(PathBuf::from(&sync_cmd.desktop_path), desktop_lnk);
    assert_eq!(PathBuf::from(&sync_cmd.basket_path), basket_lnk);

    // Complete SyncDuplicateShortcut.
    let sync_reply = nxtools_protocol::desktop_management::DesktopSyncDuplicateShortcutReply {
        version: 1,
        operation_id: sync_cmd.operation_id,
        outcome: nxtools_protocol::desktop_management::DesktopShortcutSyncOutcome::Synced,
        basket_updated: true,
        native_error_code: None,
    };
    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::CommandResult {
                correlation_id: sync_env.id,
                result: PlatformCommandResult {
                    success: true,
                    error: None,
                    native_error_code: None,
                    data: Some(serde_json::to_string(&sync_reply).expect("sync reply")),
                },
            },
            cx,
        );
    });
    cx.run_until_parked();
    assert!(!owner.read_with(cx, |owner, _| owner.shortcut_sync_busy()));

    // Suppressing a restored/dragged-out filename prevents automatic sync.
    owner.update(cx, |owner, cx| {
        owner.suppress_desktop_shortcuts(std::slice::from_ref(&desktop_lnk));
        owner.handle(
            PlatformNotification::Event(PlatformEvent::DesktopShortcutsChanged(
                nxtools_protocol::desktop_management::DesktopShortcutsChanged {
                    correlation_id: Uuid::new_v4(),
                },
            )),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(
        endpoint.try_receive_command_for_contract_test().is_err(),
        "suppressed filename must not trigger automatic InspectShortcuts"
    );

    // Disabling auto_sync_desktop_shortcuts prevents automatic scans on event.
    let corr = Uuid::new_v4();
    owner.update(cx, |owner, cx| {
        owner.edit(Edit::SetAutoSyncShortcuts(false), corr, cx);
    });
    cx.run_until_parked();
    assert!(!owner.read_with(cx, |owner, _| owner.settings.auto_sync_desktop_shortcuts));
    let other_desktop = desktop_dir.join("Other.lnk");
    let other_basket = basket_dir.join("Other.lnk");
    std::fs::write(&other_desktop, "a").expect("other desktop");
    std::fs::write(&other_basket, "b").expect("other basket");
    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::Event(PlatformEvent::DesktopShortcutsChanged(
                nxtools_protocol::desktop_management::DesktopShortcutsChanged {
                    correlation_id: Uuid::new_v4(),
                },
            )),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(
        endpoint.try_receive_command_for_contract_test().is_err(),
        "disabling auto_sync_desktop_shortcuts must ignore DesktopShortcutsChanged events"
    );
    let _ = basket;
}

#[gpui_kit::test]
fn shortcut_sync_skips_batch_when_inspect_shortcuts_fails(cx: &mut TestAppContext) {
    let (owner, endpoint, dir, _basket) = fixture(cx);
    let desktop_dir = dir.path().join("Desktop");
    std::fs::create_dir(&desktop_dir).expect("desktop dir");
    let basket_dir = owner.read_with(cx, |owner, _| owner.settings.baskets[0].directory.clone());
    let desktop_lnk = desktop_dir.join("Tool.lnk");
    let basket_lnk = basket_dir.join("Tool.lnk");
    std::fs::write(&desktop_lnk, "desktop").expect("desktop shortcut");
    std::fs::write(&basket_lnk, "basket").expect("basket shortcut");

    owner.update(cx, |owner, _| {
        owner.settings.baskets[0]
            .item_origins
            .insert("Tool.lnk".into(), desktop_dir.clone());
        owner.environment = Some(DesktopEnvironment {
            documents_directory: None,
            desktop_directory: desktop_dir.to_string_lossy().into_owned(),
            public_desktop_directory: None,
            cursor_device_name: "DISPLAY-LEFT".into(),
            displays: Vec::new(),
        });
    });

    owner.update(cx, |owner, cx| owner.trigger_shortcut_sync(true, cx));
    cx.run_until_parked();
    let inspect_env = endpoint
        .try_receive_command_for_contract_test()
        .expect("InspectShortcuts command");

    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::CommandResult {
                correlation_id: inspect_env.id,
                result: PlatformCommandResult {
                    success: false,
                    error: Some("COM inspect failed".into()),
                    native_error_code: Some(-2147467259),
                    data: None,
                },
            },
            cx,
        );
    });
    cx.run_until_parked();

    assert!(
        endpoint.try_receive_command_for_contract_test().is_err(),
        "failed InspectShortcuts must never dispatch SyncDuplicateShortcut"
    );
    assert!(!owner.read_with(cx, |owner, _| owner.shortcut_sync_busy()));
}

#[gpui_kit::test]
fn concurrent_record_origins_and_item_renamed_queue_and_flush_after_active_edit(
    cx: &mut TestAppContext,
) {
    let (owner, _endpoint, directory, basket) = fixture(cx);
    let config_path = directory.path().join("config.json");
    let work_dir = directory.path().join("Work");
    std::fs::create_dir_all(&work_dir).expect("work dir");

    // Start an ordinary edit so `owner.editing` is occupied, then trigger both
    // RecordOrigins and ItemRenamed while that save is still in flight.
    owner.update(cx, |owner, cx| {
        owner.edit(
            Edit::Rename {
                basket,
                name: "新筐名".into(),
            },
            Uuid::new_v4(),
            cx,
        );
        assert!(owner.editing.is_some());
        owner.edit(
            Edit::RecordOrigins(vec![operations::OriginUpdate {
                basket,
                add: vec![("report.pdf".into(), work_dir.clone())],
                remove: Vec::new(),
            }]),
            Uuid::new_v4(),
            cx,
        );
        owner.edit(
            Edit::ItemRenamed {
                basket,
                old_name: "report.pdf".into(),
                new_name: "report-final.pdf".into(),
            },
            Uuid::new_v4(),
            cx,
        );
        assert_eq!(owner.pending_metadata_edits.len(), 2);
    });

    cx.run_until_parked();
    cx.run_until_parked();

    owner.read_with(cx, |owner, _| {
        assert!(owner.pending_metadata_edits.is_empty());
        assert!(!owner.busy());
        let item = &owner.settings.baskets[0];
        assert_eq!(item.name, "新筐名");
        assert!(!item.item_origins.contains_key("report.pdf"));
        assert_eq!(
            item.item_origins.get("report-final.pdf"),
            Some(&work_dir),
            "queued RecordOrigins + ItemRenamed must persist in causal order after active edit"
        );
    });

    let persisted = AppConfig::load_from(&config_path).expect("reload persisted config");
    let item = persisted
        .desktop_management
        .baskets
        .iter()
        .find(|item| item.id == basket)
        .expect("basket in persisted config");
    assert_eq!(item.name, "新筐名");
    assert_eq!(item.item_origins.get("report-final.pdf"), Some(&work_dir));
}

#[gpui_kit::test]
fn metadata_flush_preserves_user_last_edit_and_early_return_branches_still_flush(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, directory, basket) = fixture(cx);
    let config_path = directory.path().join("config.json");
    let work_dir = directory.path().join("Work");
    let desktop_dir = directory.path().join("Desktop");
    std::fs::create_dir_all(&work_dir).expect("work dir");
    std::fs::create_dir_all(&desktop_dir).expect("desktop dir");

    // 1. Metadata batch flush after a user edit must NOT clear or overwrite last_edit.
    let user_correlation = Uuid::new_v4();
    owner.update(cx, |owner, cx| {
        owner.edit(
            Edit::Rename {
                basket,
                name: "用户重命名".into(),
            },
            user_correlation,
            cx,
        );
        owner.edit(
            Edit::RecordOrigins(vec![operations::OriginUpdate {
                basket,
                add: vec![("first.txt".into(), work_dir.clone())],
                remove: Vec::new(),
            }]),
            Uuid::new_v4(),
            cx,
        );
    });
    cx.run_until_parked();
    cx.run_until_parked();
    owner.read_with(cx, |owner, _| {
        assert_eq!(
            owner.last_edit(),
            Some((user_correlation, true)),
            "background metadata flush must preserve the user edit's last_edit receipt"
        );
        assert_eq!(
            owner.settings.baskets[0].item_origins.get("first.txt"),
            Some(&work_dir)
        );
    });

    // 2. PendingItemAction::Delete transport-failure early return must flush queued metadata.
    let target_file = owner.read_with(cx, |owner, _| {
        owner.settings.baskets[0].directory.join("victim.txt")
    });
    std::fs::write(&target_file, b"x").expect("seed delete target");
    owner.update(cx, |owner, cx| {
        assert!(owner.delete_items_from_drawer(basket, vec![target_file.clone()], 77, cx));
        assert!(owner.item_action_receipt.is_some());
        owner.edit(
            Edit::RecordOrigins(vec![operations::OriginUpdate {
                basket,
                add: vec![("after-delete-fail.txt".into(), work_dir.clone())],
                remove: Vec::new(),
            }]),
            Uuid::new_v4(),
            cx,
        );
        assert_eq!(owner.pending_metadata_edits.len(), 1);
    });
    let delete_env = endpoint
        .try_receive_command_for_contract_test()
        .expect("DeleteItems command");
    owner.update(cx, |owner, cx| {
        owner.handle(
            PlatformNotification::CommandResult {
                correlation_id: delete_env.id,
                result: PlatformCommandResult {
                    success: false,
                    error: Some("pipe transport error".into()),
                    native_error_code: Some(232),
                    data: None,
                },
            },
            cx,
        );
    });
    cx.run_until_parked();
    cx.run_until_parked();
    owner.read_with(cx, |owner, _| {
        assert!(owner.pending_metadata_edits.is_empty());
        assert_eq!(
            owner.settings.baskets[0]
                .item_origins
                .get("after-delete-fail.txt"),
            Some(&work_dir),
            "delete transport failure early return must flush queued metadata edits"
        );
    });

    // 3. restore() early return when target basket was removed must flush queued metadata.
    let surviving_id = Uuid::new_v4();
    let surviving_dir = directory.path().join("surviving");
    std::fs::create_dir_all(&surviving_dir).expect("surviving dir");
    owner.update(cx, |owner, cx| {
        let mut surviving = owner.settings.baskets[0].clone();
        surviving.id = surviving_id;
        surviving.name = "留存筐".into();
        surviving.directory = surviving_dir;
        surviving.item_origins.clear();
        owner.settings.baskets.push(surviving);
        let updated = AppConfig {
            desktop_management: owner.settings.clone(),
            ..Default::default()
        };
        updated
            .save_to(&config_path)
            .expect("persist second basket");
        owner.environment = Some(DesktopEnvironment {
            documents_directory: None,
            desktop_directory: desktop_dir.to_string_lossy().into_owned(),
            public_desktop_directory: None,
            cursor_device_name: "DISPLAY-LEFT".into(),
            displays: Vec::new(),
        });
        owner.restore(basket, 77, cx);
        assert!(owner.restore_scan.is_some());
        owner.settings.baskets.retain(|item| item.id != basket);
        owner.edit(
            Edit::RecordOrigins(vec![operations::OriginUpdate {
                basket: surviving_id,
                add: vec![("after-restore-missing.txt".into(), work_dir.clone())],
                remove: Vec::new(),
            }]),
            Uuid::new_v4(),
            cx,
        );
        assert_eq!(owner.pending_metadata_edits.len(), 1);
    });
    cx.run_until_parked();
    cx.run_until_parked();
    owner.read_with(cx, |owner, _| {
        assert!(owner.pending_metadata_edits.is_empty());
        let surviving = owner
            .settings
            .baskets
            .iter()
            .find(|item| item.id == surviving_id)
            .expect("surviving basket");
        assert_eq!(
            surviving.item_origins.get("after-restore-missing.txt"),
            Some(&work_dir),
            "restore missing-basket early return must flush queued metadata edits"
        );
    });
}

#[gpui_kit::test]
fn shortcut_sync_intersects_same_name_candidates_before_dispatching_inspect(
    cx: &mut TestAppContext,
) {
    let (owner, endpoint, dir, _basket) = fixture(cx);
    let center = cx.new(|_| crate::notifications::NotificationCenter::default());
    cx.update(|cx| crate::notifications::register(&center, cx));
    let desktop_dir = dir.path().join("Desktop");
    std::fs::create_dir(&desktop_dir).expect("desktop dir");
    let basket_dir = owner.read_with(cx, |owner, _| owner.settings.baskets[0].directory.clone());

    // Disjoint names: manual scan must not dispatch InspectShortcuts and still show clean toast.
    std::fs::write(desktop_dir.join("DesktopOnly.lnk"), "d").expect("desktop only");
    std::fs::write(basket_dir.join("BasketOnly.lnk"), "b").expect("basket only");
    owner.update(cx, |owner, _| {
        owner.environment = Some(DesktopEnvironment {
            documents_directory: None,
            desktop_directory: desktop_dir.to_string_lossy().into_owned(),
            public_desktop_directory: None,
            cursor_device_name: "DISPLAY-LEFT".into(),
            displays: Vec::new(),
        });
    });

    owner.update(cx, |owner, cx| owner.trigger_shortcut_sync(true, cx));
    cx.run_until_parked();
    assert!(
        endpoint.try_receive_command_for_contract_test().is_err(),
        "disjoint filenames must skip InspectShortcuts completely"
    );
    assert!(
        center
            .read_with(cx, |center, _| center.items().to_vec())
            .iter()
            .any(|note| note.id.as_ref() == "desktop-shortcut-sync-clean"),
        "manual scan with empty intersection must retain clean notification"
    );

    // Add one shared filename alongside unrelated files: only the 2 shared paths go to InspectShortcuts.
    let shared_desktop = desktop_dir.join("SharedApp.lnk");
    let shared_basket = basket_dir.join("sharedapp.lnk");
    std::fs::write(&shared_desktop, "d2").expect("shared desktop");
    std::fs::write(&shared_basket, "b2").expect("shared basket");

    owner.update(cx, |owner, cx| owner.trigger_shortcut_sync(true, cx));
    cx.run_until_parked();
    let inspect_env = endpoint
        .try_receive_command_for_contract_test()
        .expect("InspectShortcuts dispatched for shared-name pair");
    let Message::PlatformCommand(PlatformCommand::DesktopManagement(
        DesktopManagementCommand::InspectShortcuts(cmd),
    )) = inspect_env.message
    else {
        panic!("expected InspectShortcuts");
    };
    assert_eq!(cmd.paths.len(), 2);
    assert!(
        cmd.paths
            .iter()
            .any(|path| path.eq_ignore_ascii_case(&shared_desktop.to_string_lossy()))
    );
    assert!(
        cmd.paths
            .iter()
            .any(|path| path.eq_ignore_ascii_case(&shared_basket.to_string_lossy()))
    );
}
