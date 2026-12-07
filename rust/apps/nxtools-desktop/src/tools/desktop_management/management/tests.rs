use super::*;
use gpui_kit::{AppContext, TestAppContext, VisualTestContext, size};
use nxtools_core::{AppConfig, DesktopManagementSettings};
use std::{cell::RefCell, rc::Rc, time::Duration};

fn mount(
    cx: &mut TestAppContext,
) -> (
    Entity<DesktopManagementManager>,
    Entity<DesktopManagementApplication>,
    tempfile::TempDir,
    Uuid,
    &mut VisualTestContext,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().expect("owned manager fixture");
    let basket_path = directory.path().join("basket");
    std::fs::create_dir(&basket_path).expect("basket");
    let basket = Uuid::new_v4();
    let config = AppConfig {
        desktop_management: DesktopManagementSettings {
            enabled: true,
            auto_sync_desktop_shortcuts: true,
            baskets: vec![DesktopBasket {
                id: basket,
                name: "原名".into(),
                directory: basket_path,
                display_device_name: "LEFT".into(),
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
    let path = directory.path().join("config.json");
    config.save_to(&path).expect("config");
    let (bridge, _endpoint) = nxtools_ipc::platform_bridge(32);
    let owner =
        cx.new(|_| DesktopManagementApplication::new(Rc::new(bridge), config, path, Vec::new()));
    let slot = Rc::new(RefCell::new(None));
    let manager_slot = slot.clone();
    let application = owner.clone();
    let (_, surface) = cx.add_window_view(move |window, cx| {
        let manager = cx.new(|cx| DesktopManagementManager::new(application, cx));
        *manager_slot.borrow_mut() = Some(manager.clone());
        gpui_kit::base::Root::new(manager, window, cx)
    });
    let manager = slot.borrow().clone().expect("production manager");
    surface.simulate_resize(size(px(460.0), px(320.0)));
    (manager, owner, directory, basket, surface)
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
fn desktop_management_manager_failed_save_retains_draft_then_success_closes(
    cx: &mut TestAppContext,
) {
    let (manager, owner, directory, basket, surface) = mount(cx);
    surface.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.decide(Decision::Rename(basket), window, cx)
        })
    });
    settle(surface);
    assert!(surface.update(|window, cx| window.has_active_dialog(cx)));
    let input = surface.read(|cx| {
        manager
            .read(cx)
            .draft
            .as_ref()
            .expect("draft")
            .name
            .clone()
            .expect("name input")
    });
    surface.update(|window, cx| input.update(cx, |input, cx| input.set_value("新名", window, cx)));
    std::fs::write(directory.path().join("config.json"), "corrupt").expect("failed config");
    confirm(surface);
    assert!(surface.update(|window, cx| window.has_active_dialog(cx)));
    surface.read(|cx| {
        assert_eq!(input.read(cx).value().as_str(), "新名");
        assert!(manager.read(cx).pending.is_none());
        assert!(
            manager
                .read(cx)
                .error
                .as_deref()
                .is_some_and(|error| error.contains("配置保存失败"))
        );
        assert_eq!(owner.read(cx).settings().baskets[0].name, "原名");
    });
    let error_region = surface
        .debug_bounds("desktop-management-dialog-error-region")
        .expect("current official Alert region");
    surface.update(|window, _| {
        assert!(error_region.size.width > px(0.0) && error_region.size.height > px(0.0));
        assert!(
            error_region.top() >= px(0.0) && error_region.bottom() <= window.viewport_size().height,
            "save error stays reachable in the constrained dialog: {error_region:?}"
        );
    });
    let config = AppConfig {
        desktop_management: surface.read(|cx| owner.read(cx).settings().clone()),
        ..Default::default()
    };
    config
        .save_to(&directory.path().join("config.json"))
        .expect("repair fixture config");
    confirm(surface);
    assert!(!surface.update(|window, cx| window.has_active_dialog(cx)));
    assert!(surface.read(|cx| manager.read(cx).draft.is_none()));
    assert_eq!(
        surface.read(|cx| owner.read(cx).settings().baskets[0].name.clone()),
        "新名"
    );
}

#[gpui_kit::test]
fn desktop_management_manager_cancel_keeps_metadata_content_and_origin_focus(
    cx: &mut TestAppContext,
) {
    let (manager, owner, directory, basket, surface) = mount(cx);
    let path = surface.read(|cx| {
        owner.read(cx).settings().baskets[0]
            .directory
            .join("keep.txt")
    });
    std::fs::write(&path, "keep").expect("owned content");
    let original_config =
        std::fs::read(directory.path().join("config.json")).expect("config bytes");
    let origin = surface.update(|window, cx| {
        let origin = cx.focus_handle();
        origin.focus(window, cx);
        origin
    });
    surface.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.decide(Decision::Rename(basket), window, cx)
        })
    });
    settle(surface);
    surface.update(|window, cx| {
        let input = manager
            .read(cx)
            .draft
            .as_ref()
            .expect("draft")
            .name
            .clone()
            .expect("input");
        input.update(cx, |input, cx| input.set_value("不保存", window, cx));
    });
    surface.simulate_keystrokes("escape");
    settle(surface);
    assert!(!surface.update(|window, cx| window.has_active_dialog(cx)));
    assert!(surface.read(|cx| manager.read(cx).draft.is_none()));
    assert!(surface.update(|window, _| origin.is_focused(window)));
    assert_eq!(
        std::fs::read(directory.path().join("config.json")).expect("unchanged config"),
        original_config
    );
    assert_eq!(std::fs::read(path).expect("content retained"), b"keep");
}

#[gpui_kit::test]
fn desktop_management_manager_has_no_expand_button_and_disabling_keeps_content(
    cx: &mut TestAppContext,
) {
    let (manager, owner, directory, basket, surface) = mount(cx);
    let path = directory.path().join("config.json");
    let content = directory.path().join("basket/keep.txt");
    std::fs::write(&content, b"retained content").expect("owned content");
    let expand_id: gpui_kit::ElementId =
        SharedString::from(format!("desktop-management-{basket}-expand")).into();
    assert!(
        surface.update(|window, _| {
            gpui_kit::base::test_support::find(window, &[], &expand_id).is_none()
        }),
        "management window must not render an Expand button on basket rows"
    );
    let mut disabled = surface.read(|cx| owner.read(cx).settings().clone());
    disabled.enabled = false;
    owner.update(surface, |owner, cx| {
        owner.edit(Edit::Settings(disabled), Uuid::new_v4(), cx)
    });
    settle(surface);
    assert!(!surface.read(|cx| owner.read(cx).settings().enabled));
    assert!(
        surface.update(|window, _| {
            gpui_kit::base::test_support::find(window, &[], &expand_id).is_none()
        }),
        "management window must not render a Show Tab/Expand row button when disabled either"
    );
    let mut reenabled = surface.read(|cx| owner.read(cx).settings().clone());
    reenabled.enabled = true;
    owner.update(surface, |owner, cx| {
        owner.edit(Edit::Settings(reenabled), Uuid::new_v4(), cx)
    });
    settle(surface);
    assert!(surface.read(|cx| owner.read(cx).settings().enabled));
    assert!(
        AppConfig::load_from(&path)
            .expect("reenabled persisted")
            .desktop_management
            .enabled
    );
    assert_eq!(
        std::fs::read(&content).expect("content retained"),
        b"retained content"
    );
    let _ = manager;
}

#[gpui_kit::test]
fn desktop_management_manager_rename_and_open_uses_shell_open_and_short_guid_directory(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().expect("owned manager fixture");
    let config_path = directory.path().join("config.json");
    let config = AppConfig::default();
    config.save_to(&config_path).expect("config");
    let (bridge, endpoint) = nxtools_ipc::platform_bridge(32);
    endpoint.set_connected_for_contract_test(true);
    let owner = cx.new(|_| {
        DesktopManagementApplication::new(Rc::new(bridge), config, config_path, Vec::new())
    });
    let root = super::super::storage::default_content_root(&directory.path().join("Documents"));
    assert_eq!(
        root,
        directory
            .path()
            .join("Documents")
            .join("NxTools")
            .join("Baskets")
    );
    assert!(
        root.to_string_lossy()
            .strip_prefix(&directory.path().to_string_lossy().into_owned())
            .is_some_and(|suffix| suffix.is_ascii()),
        "default storage root suffix must be pure ASCII English: {root:?}"
    );
    let env = DesktopEnvironment {
        documents_directory: Some(
            directory
                .path()
                .join("Documents")
                .to_string_lossy()
                .into_owned(),
        ),
        desktop_directory: directory
            .path()
            .join("Desktop")
            .to_string_lossy()
            .into_owned(),
        public_desktop_directory: None,
        cursor_device_name: r"\\.\DISPLAY1".into(),
        displays: vec![nxtools_protocol::desktop_management::DesktopDisplay {
            device_name: r"\\.\DISPLAY1".into(),
            is_primary: true,
            dpi: 96,
            bounds: nxtools_protocol::desktop_management::DesktopRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            work_area: nxtools_protocol::desktop_management::DesktopRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            },
        }],
    };
    assert_eq!(format_display_label(r"\\.\DISPLAY1", Some(&env)), "主屏");
    assert_eq!(format_display_label(r"\\.\DISPLAY2", None), "显示器 2");

    let slot = Rc::new(RefCell::new(None));
    let manager_slot = slot.clone();
    let application = owner.clone();
    let (_, surface) = cx.add_window_view(move |window, cx| {
        let manager = cx.new(|cx| DesktopManagementManager::new(application, cx));
        *manager_slot.borrow_mut() = Some(manager.clone());
        gpui_kit::base::Root::new(manager, window, cx)
    });
    let _manager = slot.borrow().clone().expect("production manager");
    surface.simulate_resize(size(px(560.0), px(460.0)));
    owner.update(surface, |app, cx| {
        app.environment = Some(env);
        app.edit(
            Edit::Create {
                name: "软件 / 工具".into(),
                root: root.clone(),
                display_device_name: r"\\.\DISPLAY1".into(),
            },
            Uuid::new_v4(),
            cx,
        );
    });
    settle(surface);

    let created = surface.read(|cx| owner.read(cx).settings().baskets[0].clone());
    assert_eq!(created.name, "软件 / 工具");
    let folder_name = created
        .directory
        .file_name()
        .expect("guid folder")
        .to_string_lossy()
        .into_owned();
    assert_eq!(folder_name.len(), 8);
    assert!(
        folder_name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
        "created folder must be a short unique hex GUID, not display name: {folder_name}"
    );
    assert_ne!(folder_name, created.name);

    // Rename display name only; directory stays at its immutable short GUID.
    owner.update(surface, |app, cx| {
        app.edit(
            Edit::Rename {
                basket: created.id,
                name: "常用软件".into(),
            },
            Uuid::new_v4(),
            cx,
        );
    });
    settle(surface);
    let renamed = surface.read(|cx| owner.read(cx).settings().baskets[0].clone());
    assert_eq!(renamed.name, "常用软件");
    assert_eq!(renamed.directory, created.directory);

    // Drain any prior IPC commands, then click the row's Open Directory button.
    while endpoint.try_receive_command_for_contract_test().is_ok() {}
    let open_id: gpui_kit::ElementId =
        SharedString::from(format!("desktop-management-{}-open", created.id)).into();
    let more_id: gpui_kit::ElementId =
        SharedString::from(format!("desktop-management-{}-more", created.id)).into();
    let (open_bounds, more_bounds) = surface.update(|window, _| {
        let open = gpui_kit::base::test_support::find(window, &[], &open_id)
            .expect("open directory button")
            .bounds();
        let more = gpui_kit::base::test_support::find(window, &[], &more_id)
            .expect("overflow more menu button")
            .bounds();
        (open, more)
    });
    assert!(
        open_bounds.right() <= more_bounds.left(),
        "compact single-row basket actions must stay side by side: {open_bounds:?} vs {more_bounds:?}"
    );
    surface.simulate_click(open_bounds.center(), Default::default());
    settle(surface);
    let mut open_cmd = None;
    while let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
        if let nxtools_protocol::Message::PlatformCommand(
            nxtools_protocol::PlatformCommand::OpenShellTarget(cmd),
        ) = envelope.message
        {
            open_cmd = Some(cmd);
        }
    }
    let open_cmd = open_cmd.expect("OpenShellTarget dispatched");
    assert_eq!(open_cmd.action, ShellOpenAction::Open);
    assert_eq!(
        open_cmd.target,
        super::super::storage::shell_path_string(&created.directory)
    );
}

#[gpui_kit::test]
fn create_basket_draft_exposes_editable_root_and_directory_picker_when_documents_exists(
    cx: &mut TestAppContext,
) {
    let (manager, owner, directory, _basket, surface) = mount(cx);
    let onedrive_documents = directory.path().join("OneDrive").join("Documents");
    let expected_default_root = super::super::storage::default_content_root(&onedrive_documents);
    let custom_root = directory.path().join("LocalBaskets");
    let desktop_dir = directory.path().join("Desktop");
    std::fs::create_dir_all(&onedrive_documents).expect("documents dir");
    std::fs::create_dir_all(&desktop_dir).expect("desktop dir");

    owner.update(surface, |app, _| {
        app.environment = Some(DesktopEnvironment {
            documents_directory: Some(onedrive_documents.to_string_lossy().into_owned()),
            desktop_directory: desktop_dir.to_string_lossy().into_owned(),
            public_desktop_directory: None,
            cursor_device_name: r"\\.\DISPLAY1".into(),
            displays: Vec::new(),
        });
    });

    surface.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.decide(Decision::Create, window, cx);
        });
    });
    settle(surface);

    assert!(surface.update(|window, cx| window.has_active_dialog(cx)));
    let (name_input, root_input) = surface.read(|cx| {
        let draft = manager.read(cx).draft.as_ref().expect("create draft");
        (
            draft.name.clone().expect("name input"),
            draft
                .root
                .clone()
                .expect("root input must be exposed even when documents_directory exists"),
        )
    });
    let prefilled = surface.read(|cx| root_input.read(cx).value().to_string());
    assert_eq!(
        prefilled,
        super::super::storage::shell_path_string(&expected_default_root)
    );
    assert!(is_onedrive_path(std::path::Path::new(&prefilled)));
    assert!(!is_onedrive_path(&custom_root));

    let choose_root_id: gpui_kit::ElementId = "desktop-management-choose-root".into();
    surface.update(|window, _| {
        assert!(
            gpui_kit::base::test_support::find(window, &[], &choose_root_id).is_some(),
            "directory picker button must be visible in create dialog"
        );
    });
    let onedrive_hint = surface
        .debug_bounds("desktop-management-onedrive-hint")
        .expect("OneDrive path should surface concise non-blocking hint");
    assert!(
        onedrive_hint.size.width > px(0.0) && onedrive_hint.size.height > px(0.0),
        "OneDrive hint must render with non-zero bounds: {onedrive_hint:?}"
    );

    // User edits the root path away from OneDrive and submits: basket is created under custom_root.
    surface.update(|window, cx| {
        name_input.update(cx, |input, cx| input.set_value("本地工具", window, cx));
        root_input.update(cx, |input, cx| {
            input.set_value(
                super::super::storage::shell_path_string(&custom_root),
                window,
                cx,
            )
        });
    });
    confirm(surface);

    let created = surface.read(|cx| {
        owner
            .read(cx)
            .settings()
            .baskets
            .iter()
            .find(|basket| basket.name == "本地工具")
            .cloned()
            .expect("created basket in custom root")
    });
    assert!(
        created.directory.starts_with(&custom_root),
        "created basket must use user-edited root {:?}, got {:?}",
        custom_root,
        created.directory
    );
}

#[gpui_kit::test]
fn manager_dialog_closes_cleanly_when_queued_record_origins_flushes_after_user_edit(
    cx: &mut TestAppContext,
) {
    let (manager, owner, directory, basket, surface) = mount(cx);
    let work_dir = directory.path().join("Work");
    std::fs::create_dir_all(&work_dir).expect("work dir");

    surface.update(|window, cx| {
        manager.update(cx, |manager, cx| {
            manager.decide(Decision::Rename(basket), window, cx);
        });
    });
    settle(surface);

    let input = surface.read(|cx| {
        manager
            .read(cx)
            .draft
            .as_ref()
            .expect("rename draft")
            .name
            .clone()
            .expect("name input")
    });
    surface.update(|window, cx| {
        input.update(cx, |input, cx| input.set_value("同步完成", window, cx));
    });

    // Submit user edit, then queue RecordOrigins while the user edit is in flight.
    surface.update(|window, cx| {
        window.dispatch_action(Box::new(Confirm { secondary: false }), cx);
    });
    // Advance one turn so manager.edit()'s cx.defer starts owner.edit() while still in flight.
    surface.update(|_, cx| {
        owner.update(cx, |app, cx| {
            app.edit(
                Edit::RecordOrigins(vec![super::super::application::operations::OriginUpdate {
                    basket,
                    add: vec![("queued.pdf".into(), work_dir.clone())],
                    remove: Vec::new(),
                }]),
                Uuid::new_v4(),
                cx,
            );
        });
    });
    settle(surface);
    settle(surface);

    assert!(
        !surface.update(|window, cx| window.has_active_dialog(cx)),
        "dialog must close after user edit even when queued metadata flushes immediately afterward"
    );
    surface.read(|cx| {
        assert!(manager.read(cx).pending.is_none());
        assert!(manager.read(cx).draft.is_none());
        let saved = &owner.read(cx).settings().baskets[0];
        assert_eq!(saved.name, "同步完成");
        assert_eq!(saved.item_origins.get("queued.pdf"), Some(&work_dir));
    });
}
