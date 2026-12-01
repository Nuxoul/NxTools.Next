//! Isolated consent-settings preview using the production MainWindow and Sheet.
use super::*;
use crate::main_window::extensions_page::ExtensionManagerView;
use gpui_kit::WeakEntity;
use gpui_kit::base::Root;
use std::path::PathBuf;

pub(super) fn open(cx: &mut App) -> anyhow::Result<()> {
    let root = PathBuf::from(std::env::var("PI_SCRATCH_DIR")?)
        .join(format!("consent-focus-{}", uuid::Uuid::new_v4()));
    let source = root.join("sample");
    std::fs::create_dir_all(&source)?;
    for (name, bytes) in [
        (
            "extension.json",
            include_bytes!(
                "../../../../../../docs/extensions/examples/github-public-proxy/extension.json"
            )
            .as_slice(),
        ),
        (
            "main.py",
            include_bytes!(
                "../../../../../../docs/extensions/examples/github-public-proxy/main.py"
            )
            .as_slice(),
        ),
        (
            "protocol.py",
            include_bytes!(
                "../../../../../../docs/extensions/examples/github-public-proxy/protocol.py"
            )
            .as_slice(),
        ),
        (
            "test_main.py",
            include_bytes!(
                "../../../../../../docs/extensions/examples/github-public-proxy/test_main.py"
            )
            .as_slice(),
        ),
        (
            "README.md",
            include_bytes!(
                "../../../../../../docs/extensions/examples/github-public-proxy/README.md"
            )
            .as_slice(),
        ),
    ] {
        std::fs::write(source.join(name), bytes)?;
    }
    let preview = nxtools_extensions::ImportPreview::from_directory(&source)?
        .stage_into(&root.join("packages"))?;
    let mut config = nxtools_core::AppConfig::default();
    config
        .extensions
        .install(preview, "隔离预览示例".into(), false)?;
    let config_path = root.join("config.json");
    config.save_to(&config_path)?;
    cx.set_global(crate::ui::motion::UiMotionPreference::Known {
        reduced_motion: false,
    });
    cx.set_reduce_motion(false);
    let notifications = cx.new(|_| NotificationCenter::default());
    crate::notifications::register(&notifications, cx);
    let application = cx.new(|_| {
        crate::extensions::ExtensionApplication::new(
            config,
            config_path,
            None,
            WeakEntity::new_invalid(),
        )
    });
    application.update(cx, |app, cx| {
        app.bind_ui(WeakEntity::new_invalid(), notifications.clone(), cx)
    });
    cx.open_window(final_gallery::options(1060.0, 650.0), move |window, cx| {
        window.set_window_title("NxTools — 镜像设置隔离预览");
        let main = cx.new(|cx| {
            let mut main = MainWindow::new(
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
            );
            main.extension_application = Some(application.clone());
            main.shell.activate(MainModule::Extensions);
            let manager = cx.new(|cx| {
                let mut view = ExtensionManagerView::new(application, window, cx);
                view.open_report_settings("example.github-public-proxy".into(), window, cx);
                view
            });
            main.extension_manager = Some(manager);
            main
        });
        cx.new(|cx| Root::new(main, window, cx))
    })?;
    println!("consent.preview.directory={}", root.display());
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    Ok(())
}
