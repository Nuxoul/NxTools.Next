use super::ExtensionManagerView;
use crate::extensions::ExtensionApplication;
use gpui_kit::{AppContext as _, TestAppContext, WeakEntity};
use nxtools_core::AppConfig;
use std::{cell::RefCell, rc::Rc};

#[gpui_kit::test]
fn workflow_window_creation_keeps_the_catalog_in_its_own_window(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let application = cx.new(|_| {
        ExtensionApplication::new(
            AppConfig::default(),
            Default::default(),
            None,
            WeakEntity::new_invalid(),
        )
    });
    let captured = Rc::new(RefCell::new(None));
    let retained = captured.clone();
    let (_, main) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| ExtensionManagerView::new(application, window, cx));
        *retained.borrow_mut() = Some(view.clone());
        gpui_kit::base::Root::new(view, window, cx)
    });
    let manager = captured.borrow_mut().take().expect("catalog owner");
    main.update(|window, cx| {
        manager.update(cx, |manager, cx| manager.open_workflow(None, window, cx))
    });
    settle(main);
    assert_eq!(
        main.read(|cx| cx.windows().len()),
        2,
        "creating a workflow must open the standalone editor window immediately without a blocking role wizard"
    );
    main.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        main.debug_bounds("workflow-action-trim").is_none(),
        "the catalog must not be replaced by an embedded editor"
    );
}

fn open_editor(
    cx: &mut TestAppContext,
) -> (
    gpui_kit::AnyWindowHandle,
    gpui_kit::Entity<super::workflow_editor::WorkflowEditor>,
    gpui_kit::VisualTestContext,
) {
    open_editor_for(cx, None)
}

fn open_editor_for(
    cx: &mut TestAppContext,
    package: Option<nxtools_extensions::InstalledPackage>,
) -> (
    gpui_kit::AnyWindowHandle,
    gpui_kit::Entity<super::workflow_editor::WorkflowEditor>,
    gpui_kit::VisualTestContext,
) {
    cx.update(gpui_kit::init);
    let application = cx.new(|_| {
        ExtensionApplication::new(
            AppConfig::default(),
            Default::default(),
            None,
            WeakEntity::new_invalid(),
        )
    });
    let handle = cx.update(|cx| {
        super::workflow_window::open(application, package, cx).expect("editor window")
    });
    let editor = cx.update(|cx| super::workflow_window::editor(handle, cx).expect("window editor"));
    let mut window = gpui_kit::VisualTestContext::from_window(handle, cx);
    window.simulate_resize(gpui_kit::size(gpui_kit::px(1040.), gpui_kit::px(640.)));
    settle(&mut window);
    (handle, editor, window)
}

fn settle(window: &mut gpui_kit::VisualTestContext) {
    window.run_until_parked();
    window
        .executor()
        .advance_clock(std::time::Duration::from_millis(250));
    window.update(|window, cx| window.draw(cx).clear(cx));
}

fn click(window: &mut gpui_kit::VisualTestContext, selector: &'static str) {
    settle(window);
    let target = window.debug_bounds(selector).expect(selector);
    window.simulate_click(target.center(), gpui_kit::Modifiers::default());
    settle(window);
}

#[gpui_kit::test]
fn workflow_window_reuses_its_draft_and_native_close_requires_discard(cx: &mut TestAppContext) {
    let package = workflow_package("example.window-a", "run");
    let (handle, editor, mut window) = open_editor_for(cx, Some(package.clone()));
    click(&mut window, "workflow-action-trim");
    assert!(window.debug_bounds("workflow-step-0").is_some());
    let application = cx.new(|_| {
        ExtensionApplication::new(
            AppConfig::default(),
            Default::default(),
            None,
            WeakEntity::new_invalid(),
        )
    });
    let reused = cx
        .update(|cx| super::workflow_window::open(application, Some(package), cx).expect("reuse"));
    assert_eq!(handle, reused);
    let same = cx.update(|cx| super::workflow_window::editor(reused, cx).expect("same editor"));
    assert_eq!(editor.entity_id(), same.entity_id());
    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
    window.update(|window, cx| {
        assert!(!super::workflow_window::native_close_requested(
            editor.downgrade(),
            window,
            cx
        ))
    });
    settle(&mut window);
    assert!(window.debug_bounds("workflow-continue").is_some());
    click(&mut window, "workflow-continue");
    assert!(window.debug_bounds("workflow-step-0").is_some());
    click(&mut window, "workflow-window-close");
    let discard = window
        .debug_bounds("workflow-discard")
        .expect("discard confirmation");
    window.simulate_click(discard.center(), gpui_kit::Modifiers::default());
    window.run_until_parked();
    assert!(!cx.update(|cx| cx.windows().contains(&handle)));
}

#[gpui_kit::test]
fn workflow_window_clean_native_close_releases_the_window(cx: &mut TestAppContext) {
    let (handle, editor, mut window) = open_editor(cx);
    window.update(|window, cx| {
        assert!(!super::workflow_window::native_close_requested(
            editor.downgrade(),
            window,
            cx
        ))
    });
    window.run_until_parked();
    assert!(!cx.update(|cx| cx.windows().contains(&handle)));
}

#[gpui_kit::test]
fn workflow_window_options_are_modeless_and_independently_resizable(cx: &mut TestAppContext) {
    for prepare in [false, true] {
        let options = cx.update(|cx| super::workflow_window::options(prepare, cx));
        assert!(matches!(options.kind, gpui_kit::WindowKind::Normal));
        assert!(options.is_resizable && options.is_minimizable);
        assert_eq!(
            options.window_min_size,
            Some(gpui_kit::size(gpui_kit::px(1040.), gpui_kit::px(640.)))
        );
        assert_eq!(options.show, !prepare);
        assert_eq!(options.focus, !prepare);
    }
}

fn workflow_package(id: &str, handler_id: &str) -> nxtools_extensions::InstalledPackage {
    let manifest = serde_json::json!({
        "schema_version":1,"id":id,"name":"Window fixture","version":"1.0.0",
        "handlers":[{"id":handler_id,"title":"Window fixture","feature":"clipboard",
            "entry":"action","action":{"type":"workflow","definition":{"version":1,"steps":[]}}}]
    });
    let preview = nxtools_extensions::ImportPreview::from_json(
        &serde_json::to_vec(&manifest).expect("fixture manifest"),
    )
    .expect("valid workflow fixture");
    let mut registry = nxtools_extensions::PackageRegistry::default();
    registry
        .install(preview, "window-fixture".into(), false)
        .expect("owned package");
    registry.packages.remove(0)
}

#[gpui_kit::test]
fn workflow_window_opening_another_package_does_not_return_the_first_draft(
    cx: &mut TestAppContext,
) {
    let package_a = workflow_package("example.window-a", "run");
    let package_b = workflow_package("example.window-b", "run");
    let (handle_a, editor_a, mut window_a) = open_editor_for(cx, Some(package_a.clone()));
    click(&mut window_a, "workflow-action-trim");
    let application = cx.new(|_| {
        ExtensionApplication::new(
            AppConfig::default(),
            Default::default(),
            None,
            WeakEntity::new_invalid(),
        )
    });
    let handle_b = cx.update(|cx| {
        super::workflow_window::open(application.clone(), Some(package_b), cx)
            .expect("second target")
    });
    assert_ne!(
        handle_a, handle_b,
        "different packages must have independent authoring sessions"
    );
    let editor_b =
        cx.update(|cx| super::workflow_window::editor(handle_b, cx).expect("second editor"));
    assert_ne!(editor_a.entity_id(), editor_b.entity_id());
    assert_eq!(
        cx.update(|cx| editor_b.read(cx).package_id().to_owned()),
        "example.window-b"
    );
    let reopened = cx.update(|cx| {
        super::workflow_window::open(application, Some(package_a), cx)
            .expect("first target reopened")
    });
    assert_eq!(reopened, handle_a);
    settle(&mut window_a);
    assert!(
        window_a.debug_bounds("workflow-step-0").is_some(),
        "reopen retains the edited draft"
    );
}

#[gpui_kit::test]
fn workflow_window_each_create_has_an_independent_draft_identity(cx: &mut TestAppContext) {
    let (first, first_editor, _) = open_editor(cx);
    let application = cx.new(|_| {
        ExtensionApplication::new(
            AppConfig::default(),
            Default::default(),
            None,
            WeakEntity::new_invalid(),
        )
    });
    let second =
        cx.update(|cx| super::workflow_window::open(application, None, cx).expect("new draft"));
    assert_ne!(
        first, second,
        "creating a function must not return a different unsaved function"
    );
    let second_editor =
        cx.update(|cx| super::workflow_window::editor(second, cx).expect("new editor"));
    assert_ne!(
        cx.update(|cx| first_editor.read(cx).package_id().to_owned()),
        cx.update(|cx| second_editor.read(cx).package_id().to_owned()),
    );
}

#[gpui_kit::test]
fn workflow_window_same_package_different_handlers_keep_independent_sessions(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let mut package = workflow_package("example.window-multiple", "first");
    let mut second = package.manifest.handlers[0].clone();
    second.id = "second".into();
    second.title = "Second workflow".into();
    package.manifest.handlers.push(second);
    let preview = nxtools_extensions::ImportPreview::from_json(
        &serde_json::to_vec(&package.manifest).expect("multiple handler manifest"),
    )
    .expect("valid multiple workflows");
    package.content_hash = preview.content_hash;
    let application = cx.new(|_| {
        ExtensionApplication::new(
            AppConfig::default(),
            Default::default(),
            None,
            WeakEntity::new_invalid(),
        )
    });
    let first = cx.update(|cx| {
        super::workflow_window::open_for_handler(
            application.clone(),
            package.clone(),
            "first".into(),
            cx,
        )
        .expect("first handler")
    });
    let second = cx.update(|cx| {
        super::workflow_window::open_for_handler(
            application.clone(),
            package.clone(),
            "second".into(),
            cx,
        )
        .expect("second handler")
    });
    assert_ne!(first, second);
    let first_editor =
        cx.update(|cx| super::workflow_window::editor(first, cx).expect("first editor"));
    let second_editor =
        cx.update(|cx| super::workflow_window::editor(second, cx).expect("second editor"));
    assert_ne!(first_editor.entity_id(), second_editor.entity_id());
    assert_eq!(
        cx.update(|cx| first_editor.read(cx).handler_id().to_owned()),
        "first"
    );
    assert_eq!(
        cx.update(|cx| second_editor.read(cx).handler_id().to_owned()),
        "second"
    );
    for (id, expected) in [("first", first), ("second", second)] {
        let actual = cx.update(|cx| {
            super::workflow_window::open_for_handler(
                application.clone(),
                package.clone(),
                id.into(),
                cx,
            )
            .expect("reuse exact handler")
        });
        assert_eq!(actual, expected);
    }
}

#[test]
fn workflow_candidate_activation_keeps_query_separate_from_native_effects() {
    use nxtools_extensions::{ExtensionEffect, workflow::WorkflowAction};
    let action = super::workflow_window::candidate_action(ExtensionEffect::Open {
        target: "https://fixture.invalid".into(),
    })
    .expect("finite native effect");
    assert!(matches!(action, WorkflowAction::Open { .. }));
    assert!(
        super::workflow_window::candidate_action(ExtensionEffect::Query {
            text: "next".into()
        })
        .is_none()
    );
    assert!(
        super::workflow_window::candidate_action(ExtensionEffect::Invoke {
            action_id: "script".into()
        })
        .is_none()
    );
}

#[gpui_kit::test]
fn workflow_candidate_activation_rejects_a_retired_editor_revision(cx: &mut TestAppContext) {
    let (_, editor, mut window) = open_editor(cx);
    let application = cx.new(|_| {
        ExtensionApplication::new(
            AppConfig::default(),
            Default::default(),
            None,
            WeakEntity::new_invalid(),
        )
    });
    let revision = editor.read_with(&window, |editor, _| editor.authoring_revision());
    window.update(|_, cx| {
        super::workflow_window::activate_candidate(
            application,
            editor.downgrade(),
            nxtools_extensions::ProviderItem {
                id: "retired".into(),
                title: "Retired".into(),
                subtitle: String::new(),
                action: nxtools_extensions::ExtensionEffect::Open {
                    target: "https://fixture.invalid".into(),
                },
            },
            revision.wrapping_add(1),
            cx,
        )
    });
    settle(&mut window);
    editor.read_with(&window, |editor, _| assert!(!editor.running()));
}

#[gpui_kit::test]
fn workflow_starters_gallery_renders_ten_templates_filters_and_clones_into_standalone_editor(
    cx: &mut TestAppContext,
) {
    let starters = super::workflow_starters::load_starters();
    assert_eq!(starters.len(), 10);
    assert_eq!(
        super::workflow_starters::filter_starters(
            &starters,
            super::workflow_starters::StarterCategory::Clipboard,
            ""
        )
        .len(),
        2
    );
    assert_eq!(
        super::workflow_starters::filter_starters(
            &starters,
            super::workflow_starters::StarterCategory::All,
            "resolve-link"
        )
        .len(),
        1
    );

    cx.update(gpui_kit::init);
    let application = cx.new(|_| {
        ExtensionApplication::new(
            AppConfig::default(),
            Default::default(),
            None,
            WeakEntity::new_invalid(),
        )
    });
    let (_, main) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| ExtensionManagerView::new(application, window, cx));
        gpui_kit::base::Root::new(view, window, cx)
    });
    main.simulate_resize(gpui_kit::size(gpui_kit::px(960.0), gpui_kit::px(680.0)));
    settle(main);
    let open_btn = main
        .debug_bounds("extension-workflow-starters-open")
        .expect("starters toolbar button");
    main.simulate_click(open_btn.center(), gpui_kit::Modifiers::default());
    settle(main);
    assert!(main.debug_bounds("workflow-starters-dialog").is_some());
    assert!(main.debug_bounds("extension-starters-import").is_some());

    let clone_btn = main
        .debug_bounds("extension-starter-clone-clipboard-clean")
        .expect("clone clipboard-clean starter button");
    main.simulate_click(clone_btn.center(), gpui_kit::Modifiers::default());
    settle(main);
    assert_eq!(
        main.read(|cx| cx.windows().len()),
        2,
        "cloning a starter template must open the standalone workflow editor window"
    );
    let editor_handle = main.read(|cx| cx.windows()[1]);
    let editor =
        main.update(|_, cx| super::workflow_window::editor(editor_handle, cx).expect("editor"));
    editor.read_with(main, |editor, _| {
        assert!(editor.expected_hash().is_none());
        assert!(!editor.package_id().is_empty());
    });
}

#[gpui_kit::test]
fn workflow_starters_explicit_enable_keeps_event_triggers_disabled(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let temp = tempfile::tempdir().expect("temp dir");
    let paths = nxtools_core::AppPaths {
        config_dir: temp.path().to_path_buf(),
        data_dir: temp.path().join("data"),
        cache_dir: temp.path().join("cache"),
        log_dir: temp.path().join("logs"),
    };
    let config = AppConfig::load_or_create(&paths).expect("bundled seed");
    let application = cx.new(|_| {
        ExtensionApplication::new(config, paths.config_file(), None, WeakEntity::new_invalid())
    });
    let app_read = application.clone();
    let (_, main) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| ExtensionManagerView::new(application, window, cx));
        gpui_kit::base::Root::new(view, window, cx)
    });
    main.simulate_resize(gpui_kit::size(gpui_kit::px(960.0), gpui_kit::px(680.0)));
    settle(main);
    let open_btn = main
        .debug_bounds("extension-workflow-starters-open")
        .expect("starters toolbar button");
    main.simulate_click(open_btn.center(), gpui_kit::Modifiers::default());
    settle(main);
    let enable_btn = main
        .debug_bounds("extension-starters-enable")
        .expect("explicit enable button when starter package disabled");
    main.simulate_click(enable_btn.center(), gpui_kit::Modifiers::default());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        settle(main);
        let ready = main.read(|cx| {
            let app = app_read.read(cx);
            !app.busy
                && app
                    .packages
                    .packages
                    .iter()
                    .find(|p| p.manifest.id == nxtools_extensions::WORKFLOW_STARTERS_PACKAGE_ID)
                    .is_some_and(|p| p.enabled)
        });
        if ready {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "explicit enable should commit"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    main.read(|cx| {
        let pkg = app_read
            .read(cx)
            .packages
            .packages
            .iter()
            .find(|p| p.manifest.id == nxtools_extensions::WORKFLOW_STARTERS_PACKAGE_ID)
            .expect("starter package");
        assert!(pkg.enabled);
        assert!(
            pkg.enabled_events.is_empty(),
            "enabling the starter package must never auto-enable event triggers"
        );
        assert!(
            pkg.enabled_providers.is_empty(),
            "enabling the starter package must never auto-enable providers"
        );
    });
}

#[gpui_kit::test]
fn workflow_editor_starter_picker_applies_template_in_place(cx: &mut TestAppContext) {
    let (_, editor, mut window) = open_editor(cx);
    let picker_btn = window
        .debug_bounds("workflow-starter-templates")
        .expect("editor templates button");
    window.simulate_click(picker_btn.center(), gpui_kit::Modifiers::default());
    settle(&mut window);
    assert!(
        window
            .debug_bounds("workflow-editor-starter-picker")
            .is_some()
    );
    let apply_btn = window
        .debug_bounds("workflow-starter-apply-clipboard-clean")
        .expect("apply starter template button");
    window.simulate_click(apply_btn.center(), gpui_kit::Modifiers::default());
    settle(&mut window);
    editor.read_with(&window, |editor, _| {
        assert!(editor.authoring_revision() > 0);
        assert!(
            editor.handler_id().starts_with("starter-"),
            "applying starter onto blank draft assigns a fresh handler id"
        );
    });
}
