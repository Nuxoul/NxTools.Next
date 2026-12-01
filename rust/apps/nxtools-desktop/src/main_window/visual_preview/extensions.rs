//! Debug-only production Extensions rendering with owned scratch configuration and no runtime.
use super::*;
use nxtools_core::AppConfig;
use std::path::PathBuf;

pub(super) fn open(cx: &mut App) -> anyhow::Result<()> {
    let root = PathBuf::from(std::env::var("PI_SCRATCH_DIR")?)
        .join(format!("extensions-ui-preview-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root)?;
    let scene = std::env::var("NXTOOLS_PREVIEW_EXTENSIONS")
        .ok()
        .filter(|value| value != "1");
    // Synthetic presentation fixture only; no native preference reader is connected.
    cx.set_global(crate::ui::motion::UiMotionPreference::Known {
        reduced_motion: false,
    });
    cx.set_reduce_motion(false);
    for (mode, width, height, populated) in [
        ("extensions-empty", 1060.0, 650.0, false),
        ("extensions-workflow", 1060.0, 650.0, false),
        ("extensions-workflow-minimum", 920.0, 480.0, false),
        ("extensions-workflow-empty", 1060.0, 650.0, false),
        ("extensions-workflow-parameter", 1060.0, 650.0, false),
        ("extensions-workflow-parameter-minimum", 920.0, 480.0, false),
        ("extensions-workflow-parameter-replace", 920.0, 480.0, false),
        ("extensions-workflow-parameter-notify", 920.0, 480.0, false),
        ("extensions-workflow-parameter-delay", 920.0, 480.0, false),
        ("extensions-workflow-trial", 1060.0, 650.0, false),
        ("extensions-workflow-trial-minimum", 920.0, 480.0, false),
        ("extensions-workflow-multi", 1060.0, 650.0, false),
        ("extensions-workflow-menu", 1060.0, 650.0, false),
        ("extensions-workflow-disabled", 920.0, 480.0, false),
        ("extensions-workflow-error", 920.0, 480.0, false),
        ("extensions-workflow-expanded", 1060.0, 650.0, false),
        ("extensions-workflow-expanded-minimum", 920.0, 480.0, false),
        (
            "extensions-workflow-expanded-variables",
            1060.0,
            650.0,
            false,
        ),
        (
            "extensions-workflow-expanded-variables-minimum",
            920.0,
            480.0,
            false,
        ),
        ("extensions-workflow-expanded-outputs", 1060.0, 650.0, false),
        (
            "extensions-workflow-expanded-outputs-minimum",
            920.0,
            480.0,
            false,
        ),
        (
            "extensions-workflow-expanded-variable-dialog",
            920.0,
            480.0,
            false,
        ),
        ("extensions-chain", 1060.0, 650.0, true),
        ("extensions-chain-minimum", 920.0, 480.0, true),
        ("extensions-list", 1060.0, 650.0, true),
        ("extensions-list-minimum", 920.0, 480.0, true),
        ("extensions-import-minimum", 920.0, 480.0, false),
        ("extensions-detail-minimum", 920.0, 480.0, true),
        ("extensions-proxy", 1060.0, 650.0, true),
        ("extensions-proxy-minimum", 920.0, 480.0, true),
        ("extensions-proxy-settings", 1060.0, 650.0, true),
        ("extensions-proxy-settings-minimum", 920.0, 480.0, true),
        ("extensions-environment", 1060.0, 650.0, false),
        ("extensions-environment-minimum", 920.0, 480.0, false),
        ("extensions-confirm", 1060.0, 650.0, false),
        ("extensions-confirm-minimum", 920.0, 480.0, false),
        ("extensions-confirm-replace", 920.0, 480.0, false),
        ("extensions-confirm-long", 920.0, 480.0, false),
        ("extensions-trust", 1060.0, 650.0, false),
        ("extensions-trust-minimum", 920.0, 480.0, false),
        ("extensions-trust-missing", 920.0, 480.0, false),
    ] {
        if scene.as_deref().is_some_and(|selected| selected != mode) {
            continue;
        }
        let mut config = AppConfig::default();
        if populated {
            for (id, name, keyword, url) in [
                (
                    "synthetic.docs",
                    "文档搜索",
                    "docs",
                    "https://example.invalid/search?q={query}",
                ),
                (
                    "synthetic.reference",
                    "参考资料",
                    "ref",
                    "https://reference.invalid/?q={query}",
                ),
            ] {
                let manifest = serde_json::json!({"schema_version":1,"id":id,"name":name,"version":"1.0.0",
                    "description":"使用关键词查找指定站点的文档，在快速启动中打开匹配结果。",
                    "handlers":[{"id":"search","title":"搜索文档","feature":"quick_launch","entry":"command",
                    "keywords":[keyword],"action":{"type":"website","url_template":url}}]});
                config.extensions.install(
                    nxtools_extensions::ImportPreview::from_json(&serde_json::to_vec(&manifest)?)?,
                    "合成预览包".into(),
                    false,
                )?;
            }
            config.extensions.set_enabled("synthetic.docs", true, &[])?;
            let bundle = root.join(format!("{mode}-catalog-cleaner"));
            std::fs::create_dir_all(&bundle)?;
            std::fs::write(bundle.join("main.py"), "# synthetic UI only; never run\n")?;
            std::fs::write(
                bundle.join("extension.json"),
                serde_json::to_vec(&serde_json::json!({
                    "schema_version":1,"id":"synthetic.cleaner","name":"剪贴板文本整理","version":"1.0.0",
                    "description":"去掉行尾空白、合并连续空行，生成整理结果并保留原文。",
                    "runtime":{"program":"python"},"files":["main.py"],
                    "handlers":[{"id":"clean","title":"整理文本并保留原文","feature":"clipboard","entry":"action","action":{"type":"script","entry_file":"main.py"}}]
                }))?,
            )?;
            config.extensions.install(
                nxtools_extensions::ImportPreview::from_directory(&bundle)?
                    .stage_into(&root.join("catalog-managed"))?,
                "合成剪贴板插件".into(),
                false,
            )?;
            let manifest = serde_json::json!({"schema_version":1,"id":"synthetic.resources","name":"常用资料","version":"1.0.0",
                "description":"打开常用文档和资料目录，不启动插件脚本。",
                "handlers":[{"id":"open","title":"打开资料站","feature":"tools","entry":"action","action":{"type":"website","url_template":"https://example.invalid/resources"}}]});
            config.extensions.install(
                nxtools_extensions::ImportPreview::from_json(&serde_json::to_vec(&manifest)?)?,
                "合成工具包".into(),
                false,
            )?;
            config
                .extensions
                .set_enabled("synthetic.resources", true, &[])?;
            config
                .extensions
                .packages
                .sort_by_key(|package| package.manifest.id != "synthetic.cleaner");
            if mode.contains("proxy") || mode.contains("list") || mode.contains("chain") {
                let bundle = root.join(format!("{mode}-proxy"));
                std::fs::create_dir_all(&bundle)?;
                std::fs::write(bundle.join("main.py"), "# synthetic UI only; never run\n")?;
                let mut manifest: serde_json::Value = serde_json::from_slice(include_bytes!(
                    "../../../../../../docs/extensions/examples/github-public-proxy/extension.json"
                ))?;
                manifest["files"] = serde_json::json!(["main.py"]);
                std::fs::write(
                    bundle.join("extension.json"),
                    serde_json::to_vec(&manifest)?,
                )?;
                config.extensions.install(
                    nxtools_extensions::ImportPreview::from_directory(&bundle)?
                        .stage_into(&root.join("proxy-managed"))?,
                    "合成代理预览包".into(),
                    false,
                )?;
            }
        }
        let confirmation = if mode.contains("confirm") || mode.contains("trust") {
            let bundle = root.join(format!("{mode}-bundle"));
            std::fs::create_dir_all(&bundle)?;
            std::fs::write(
                bundle.join("main.py"),
                "# synthetic preview; never executed\n",
            )?;
            let description = if mode.contains("long") {
                "整理所选剪贴板文本，合并重复空格并保留原始记录。".repeat(12)
            } else {
                "整理所选文本的空白与换行，生成新条目并保留原文。".into()
            };
            let manifest = serde_json::json!({"schema_version":1,"id":"synthetic.cleaner","name":"剪贴板文本整理","version":"1.0.0","description":description,"runtime":{"program":"python","timeout_ms":10000},"files":["main.py"],"permissions":[{"id":"clipboard.read","reason":"读取用户明确选中的文本历史条目"},{"id":"clipboard.write","reason":"创建新的整理结果，不覆盖原条目"}],"handlers":[{"id":"clean","title":"整理文本并保留原文","feature":"clipboard","entry":"action","action":{"type":"script","entry_file":"main.py"}}]});
            std::fs::write(
                bundle.join("extension.json"),
                serde_json::to_vec(&manifest)?,
            )?;
            let preview = nxtools_extensions::ImportPreview::from_directory(&bundle)?;
            if mode.contains("trust") {
                config.extensions.install(
                    preview.stage_into(&root.join("managed"))?,
                    "clipboard-cleaner.zip".into(),
                    false,
                )?;
            }
            if mode.contains("replace") {
                config.extensions.install(
                    preview.stage_into(&root.join("managed"))?,
                    "合成旧包".into(),
                    false,
                )?;
            }
            if mode.contains("trust") {
                None
            } else {
                Some((preview, "C:\\Synthetic\\clipboard-cleaner.zip".into()))
            }
        } else {
            None
        };
        if mode.contains("workflow") && !mode.contains("empty") {
            let trim = uuid::Uuid::new_v4();
            let unique = uuid::Uuid::new_v4();
            let manifest = serde_json::json!({
                "schema_version":1,"id":"synthetic.workflow","name":"整理文本并保留原文","version":"1.0.0",
                "description":"清理首尾空白、移除重复行，生成历史结果并提示完成。",
                "handlers":[{"id":"run","title":"整理文本并保留原文","feature":"clipboard","entry":"action",
                    "accepts":{"kinds":["text"],"min_items":1,"max_items":1,"max_bytes":131072},
                    "action":{"type":"workflow","definition":{"version":1,"steps":[
                        {"id":trim,"name":"清理首尾空白","comment":"保留文本正文","action":{"kind":"trim","text":{"source":"input"}}},
                        {"id":unique,"name":"移除重复行","comment":"保留首次出现的行","action":{"kind":"unique_lines","text":{"source":"step","step_id":trim}}},
                        {"id":uuid::Uuid::new_v4(),"name":"保留处理结果","comment":"原文不变","action":{"kind":"derived_history","text":{"source":"step","step_id":unique}}},
                        {"id":uuid::Uuid::new_v4(),"name":"完成提示","comment":"统一通知","action":{"kind":"notify","level":"success","title":"文本已整理","message":{"source":"literal","value":"已保留原文和处理结果。"}}}
                    ]}}}]
            });
            config.extensions.install(
                nxtools_extensions::ImportPreview::from_json(&serde_json::to_vec(&manifest)?)?,
                "合成流程预览".into(),
                false,
            )?;
        }
        let path = root.join(format!("{mode}.json"));
        config.save_to(&path)?;
        let notifications = cx.new(|_| NotificationCenter::default());
        let application = cx.new(|_| {
            let mut app = crate::extensions::ExtensionApplication::new(
                config,
                path,
                None,
                gpui_kit::WeakEntity::new_invalid(),
            );
            app.preview = confirmation;
            app
        });
        let handle: gpui_kit::AnyWindowHandle = if mode.contains("workflow") {
            let package = application
                .read(cx)
                .packages
                .packages
                .iter()
                .find(|package| package.manifest.id == "synthetic.workflow")
                .cloned();
            let handle =
                super::super::extensions_page::workflow_window::open(application, package, cx)?;
            let editor = super::super::extensions_page::workflow_window::editor(handle, cx)?;
            let (width, height) = if mode.contains("minimum") || mode.contains("variable-dialog") {
                (1040., 640.)
            } else {
                (1280., 800.)
            };
            handle.update(cx, |_, window, cx| {
                window.resize(gpui_kit::size(px(width), px(height)));
                editor.update(cx, |editor, cx| {
                    editor.initialize_visual_scene(mode, window, cx)
                });
                final_gallery::ready(mode, width, height, window);
            })?;
            handle
        } else {
            cx.open_window(final_gallery::options(width, height), move |window, cx| {
                let main = cx.new(|cx| {
                    let mut main = MainWindow::new(
                        gpui_kit::WeakEntity::new_invalid(),
                        gpui_kit::WeakEntity::new_invalid(),
                        gpui_kit::WeakEntity::new_invalid(),
                        MainWindowShellContext {
                            settings: None,
                            platform: None,
                            system_settings: Rc::new(RefCell::new(SystemSettings::default())),
                        },
                        notifications,
                        window,
                        cx,
                    );
                    main.extension_application = Some(application);
                    main.shell.activate(MainModule::Extensions);
                    if mode.contains("import")
                        || mode.contains("detail")
                        || mode.contains("proxy")
                        || mode.contains("environment")
                        || mode.contains("confirm")
                        || mode.contains("trust")
                        || mode.contains("workflow")
                        || mode.contains("chain")
                    {
                        let application =
                            main.extension_application.clone().expect("synthetic owner");
                        main.extension_manager = Some(cx.new(|cx| {
                            let mut view = super::super::extensions_page::ExtensionManagerView::new(
                                application,
                                window,
                                cx,
                            );
                            view.initialize_preview(
                                mode.contains("import"),
                                mode.contains("detail").then(|| "synthetic.docs".to_owned()),
                            );
                            if mode.contains("proxy") {
                                view.initialize_preview(
                                    false,
                                    Some("example.github-public-proxy".into()),
                                );
                                if mode.contains("settings") {
                                    view.open_report_settings(
                                        "example.github-public-proxy".into(),
                                        window,
                                        cx,
                                    );
                                }
                            }
                            if mode.contains("environment") {
                                view.open_environment(None, window, cx);
                            }
                            if mode.contains("trust") {
                                view.initialize_trust_preview(mode.contains("missing"), window, cx);
                            }
                            if mode.contains("workflow") || mode.contains("chain") {
                                view.initialize_builder_preview(mode, window, cx);
                            }
                            view
                        }));
                    }
                    main
                });
                final_gallery::ready(mode, width, height, window);
                cx.new(|cx| gpui_kit::base::Root::new(main, window, cx))
            })?
            .into()
        };
        cx.spawn(async move |cx| {
            // Occluded preview windows still need actual draws to finish their entrance.
            for _ in 0..3 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(250))
                    .await;
                if cx
                    .update(|cx| {
                        handle.update(cx, |_, window, cx| {
                            window.refresh();
                            window.draw(cx).clear(cx);
                        })
                    })
                    .is_err()
                {
                    return;
                }
            }
            println!("ui.extensions.capture.ready mode={mode}");
        })
        .detach();
    }
    if scene.is_some() {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        return Ok(());
    }
    for (mode, running) in [
        ("extensions-feedback-running", true),
        ("extensions-feedback-saved", false),
    ] {
        let application = cx.new(|_| {
            crate::extensions::ExtensionApplication::new(
                AppConfig::default(),
                root.join(format!("{mode}-unused.json")),
                None,
                gpui_kit::WeakEntity::new_invalid(),
            )
        });
        let run = application.update(cx, |app, _| app.seed_manual_feedback_preview(running));
        let history_path = root.join(format!("{mode}-history.db"));
        let mut history = nxtools_clipboard::ClipboardHistory::open(&history_path)?;
        for index in 0..5 {
            history.capture(nxtools_clipboard::TextCapture {
                text: format!("合成历史记录 {}：原面板内查看处理结果。", index + 1),
                native_formats: Vec::new(),
                source: nxtools_clipboard::CaptureSource {
                    window_handle: 0,
                    process_id: 0,
                    process_name: "预览数据".into(),
                    process_icon_path: String::new(),
                    window_title: String::new(),
                },
                captured_at_unix_ms: index + 1,
            })?;
        }
        let page = history.query_category_page(
            "",
            nxtools_clipboard::BUILTIN_ALL_CATEGORY_ID,
            nxtools_clipboard::ClipboardSearchScope::Content,
            0,
            80,
        )?;
        let categories = history.categories()?;
        drop(history);
        let worker = crate::clipboard_worker::ClipboardCaptureWorkerHandle::spawn(
            history_path,
            root.join(format!("{mode}-assets")),
            nxtools_clipboard::ClipboardRetentionPolicy {
                max_items: 100,
                retention_days: 30,
            },
            100,
        )?;
        let source_item_id = page.items.get(1).expect("second synthetic item").id;
        cx.open_window(final_gallery::options(300.0, 440.0), move |window, cx| {
            let session = uuid::Uuid::new_v4();
            let panel = cx.new(|cx| {
                crate::ui::ClipboardPanel::new(
                    page,
                    categories,
                    Default::default(),
                    Vec::new(),
                    Default::default(),
                    nxtools_protocol::ForegroundContext {
                        window_handle: 0,
                        focus_window_handle: 0,
                        process_id: 0,
                        process_name: String::new(),
                        window_title: String::new(),
                    },
                    worker,
                    gpui_kit::WeakEntity::new_invalid(),
                    session,
                    None,
                    window,
                    cx,
                )
            });
            let origin = crate::extensions::manual_actions::ClipboardOrigin {
                panel: panel.downgrade(),
                session_id: session,
                window: window.window_handle(),
                item_id: source_item_id,
            };
            panel.update(cx, |panel, cx| {
                panel.show_extension_feedback(application, run, origin, window, cx)
            });
            final_gallery::ready(mode, 300.0, 440.0, window);
            cx.new(|cx| gpui_kit::base::Root::new(panel, window, cx))
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn extensions_preview_is_scratch_only_without_runtime_or_connected_bridges() {
        let all = include_str!("extensions.rs");
        let source = all.split("#[cfg(test)]").next().expect("preview source");
        assert!(source.contains("PI_SCRATCH_DIR") && source.contains("WeakEntity::new_invalid()"));
        assert!(!source.contains("ExtensionService::new") && !source.contains("DesktopRuntime"));
    }
}
