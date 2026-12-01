//! Owned Windows event-loop regression for extension settings focus and dismissal.
use super::*;
use gpui_kit::{Bounds, MouseDownEvent, MouseUpEvent, PlatformInput, WeakEntity, point, size};

#[test]
#[ignore = "explicit owned visible Windows interaction fixture"]
fn proxy_consent_native_focus_keeps_pointer_and_escape_dismissal() {
    let temp = tempfile::tempdir().expect("owned native consent fixture");
    let path = temp.path().join("config.json");
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../docs/extensions/examples/github-public-proxy");
    let preview = nxtools_extensions::ImportPreview::from_directory(&source)
        .expect("bundled proxy")
        .stage_into(&temp.path().join("packages"))
        .expect("owned stage");
    let mut config = nxtools_core::AppConfig::default();
    config
        .extensions
        .install(preview, "owned proxy".into(), false)
        .expect("install");
    config.save_to(&path).expect("owned config");
    let before = std::fs::read(&path).expect("before");
    let outcome = Rc::new(RefCell::new(None));
    let recorded = outcome.clone();
    gpui_kit::application()
        .with_assets(crate::assets::NxToolsAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(false);
            crate::theme::apply_component_theme(cx);
            crate::assets::register_fonts(cx).expect("fonts");
            let center = cx.new(|_| crate::notifications::NotificationCenter::default());
            let application = cx.new(|_| {
                ExtensionApplication::new(config, path.clone(), None, WeakEntity::new_invalid())
            });
            application.update(cx, |app, cx| {
                app.bind_ui(WeakEntity::new_invalid(), center.clone(), cx)
            });
            let slot = Rc::new(RefCell::new(None));
            let retained = slot.clone();
            let handle: gpui_kit::AnyWindowHandle = cx
                .open_window(
                    gpui_kit::WindowOptions {
                        window_bounds: Some(gpui_kit::WindowBounds::Windowed(Bounds::new(
                            point(px(40.0), px(40.0)),
                            size(px(1060.0), px(650.0)),
                        ))),
                        titlebar: None,
                        show: true,
                        focus: true,
                        window_decorations: Some(gpui_kit::WindowDecorations::Client),
                        ..Default::default()
                    },
                    move |window, cx| {
                        window.set_window_title("NxTools consent route regression — isolated");
                        let main = cx.new(|cx| {
                            let mut main = crate::main_window::MainWindow::new(
                                WeakEntity::new_invalid(),
                                WeakEntity::new_invalid(),
                                WeakEntity::new_invalid(),
                                crate::main_window::MainWindowShellContext {
                                    settings: None,
                                    platform: None,
                                    system_settings: Rc::new(RefCell::new(
                                        nxtools_core::SystemSettings::default(),
                                    )),
                                },
                                center,
                                window,
                                cx,
                            );
                            main.extension_application = Some(application.clone());
                            main.shell
                                .activate(crate::main_window::MainModule::Extensions);
                            let manager =
                                cx.new(|cx| ExtensionManagerView::new(application, window, cx));
                            *retained.borrow_mut() = Some(manager.clone());
                            main.extension_manager = Some(manager);
                            main
                        });
                        cx.new(|cx| gpui_kit::base::Root::new(main, window, cx))
                    },
                )
                .expect("owned visible window")
                .into();
            let manager = slot.borrow().clone().expect("manager");
            cx.spawn(async move |cx| {
                let result: anyhow::Result<()> = async {
                    for (pass, (keyboard, save_settings)) in
                        [(false, false), (true, false), (false, true), (true, true)]
                            .into_iter()
                            .enumerate()
                    {
                        cx.update(|cx| {
                            handle.update(cx, |_, window, cx| {
                                window.draw(cx).clear(cx);
                                let entry = gpui_kit::base::test_support::snapshots(window)
                                    .into_iter()
                                    .find(|node| {
                                        node.path().iter().any(|id| {
                                            id == &gpui_kit::ElementId::from(
                                                "extension-manage-example.github-public-proxy",
                                            )
                                        })
                                    })
                                    .expect("actual catalog detail action");
                                native_click(window, cx, entry.bounds().center());
                            })
                        })?;
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(20))
                            .await;
                        cx.update(|cx| {
                            handle.update(cx, |_, window, cx| window.draw(cx).clear(cx))
                        })?;
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(300))
                            .await;
                        cx.update(|cx| {
                            handle.update(cx, |_, window, cx| {
                                window.draw(cx).clear(cx);
                                let settings = gpui_kit::base::test_support::snapshots(window)
                                    .into_iter()
                                    .find(|node| node.label() == Some("设置"))
                                    .expect("actual Settings tab after Usage");
                                native_click(window, cx, settings.bounds().center());
                            })
                        })?;
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(100))
                            .await;
                        // Reopening restores either the parked or explicitly saved true value.
                        for _ in 0..if pass == 0 { 1 } else { 2 } {
                            let position = cx.update(|cx| {
                                handle.update(cx, |_, window, cx| {
                                    window.draw(cx).clear(cx);
                                    let node = gpui_kit::base::test_support::snapshots(window)
                                        .into_iter()
                                        .find(|node| {
                                            node.role() == Some(gpui_kit::Role::Switch)
                                                && node.label() == Some("允许使用第三方镜像")
                                        })
                                        .expect("actual consent Switch");
                                    let position = node.bounds().center();
                                    window.simulate_mouse_move(position, cx);
                                    window.dispatch_event(
                                        PlatformInput::MouseDown(MouseDownEvent {
                                            position,
                                            button: gpui_kit::MouseButton::Left,
                                            ..Default::default()
                                        }),
                                        cx,
                                    );
                                    position
                                })
                            })?;
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(30))
                                .await;
                            cx.update(|cx| {
                                handle.update(cx, |_, window, cx| {
                                    window.dispatch_event(
                                        PlatformInput::MouseUp(MouseUpEvent {
                                            position,
                                            button: gpui_kit::MouseButton::Left,
                                            ..Default::default()
                                        }),
                                        cx,
                                    );
                                })
                            })?;
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(700))
                                .await;
                        }
                        cx.update(|cx| {
                            handle.update(cx, |_, window, cx| -> anyhow::Result<()> {
                                let node = gpui_kit::base::test_support::snapshots(window)
                                    .into_iter()
                                    .find(|node| {
                                        node.role() == Some(gpui_kit::Role::Switch)
                                            && node.label() == Some("允许使用第三方镜像")
                                    })
                                    .expect("consent after native frames");
                                anyhow::ensure!(
                                    node.checked() == Some(true),
                                    "native Switch must show requested consent"
                                );
                                anyhow::ensure!(
                                    node.focused() == Some(true),
                                    "consent Switch must retain pointer focus"
                                );
                                anyhow::ensure!(
                                    window
                                        .is_action_available(&gpui_kit::base::actions::Cancel, cx),
                                    "Cancel must remain reachable from the consent Switch"
                                );
                                if !save_settings {
                                    anyhow::ensure!(
                                        std::fs::read(&path)? == before,
                                        "toggle must not save consent"
                                    );
                                }
                                if save_settings {
                                    let save = gpui_kit::base::test_support::snapshots(window)
                                        .into_iter()
                                        .find(|node| {
                                            node.role() == Some(gpui_kit::Role::Button)
                                                && node.label() == Some("保存")
                                        })
                                        .expect("actual Save action");
                                    native_click(window, cx, save.bounds().center());
                                }
                                Ok(())
                            })
                        })??;
                        if save_settings {
                            let deadline =
                                std::time::Instant::now() + std::time::Duration::from_secs(5);
                            loop {
                                if cx.update(|cx| {
                                    manager.read(cx).settings_draft.is_none()
                                        && !manager.read(cx).application.read(cx).busy
                                }) {
                                    break;
                                }
                                anyhow::ensure!(
                                    std::time::Instant::now() < deadline,
                                    "native settings save must finish"
                                );
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(10))
                                    .await;
                            }
                            let saved = nxtools_core::AppConfig::load_from(&path)?;
                            anyhow::ensure!(
                                saved.extensions.packages[0].settings["third_party_opt_in"]
                                    == serde_json::json!(true),
                                "native Save must persist consent"
                            );
                        }
                        let saved_before_close = std::fs::read(&path)?;
                        cx.update(|cx| {
                            handle.update(cx, |_, window, cx| -> anyhow::Result<()> {
                                anyhow::ensure!(
                                    gpui_kit::base::active_focus_trap(window, cx)
                                        .is_some_and(|scope| scope.contains_focused(window, cx)),
                                    "native focus must remain inside the retained Sheet"
                                );
                                if keyboard {
                                    window.dispatch_keystroke(
                                        gpui_kit::Keystroke::parse("escape").expect("Escape"),
                                        cx,
                                    );
                                } else {
                                    let close = gpui_kit::base::test_support::snapshots(window)
                                        .into_iter()
                                        .find(|node| {
                                            node.role() == Some(gpui_kit::Role::Button)
                                                && node.label() == Some("Close")
                                                && node.path().iter().any(|id| {
                                                    id == &gpui_kit::ElementId::from(
                                                        "sheet-content",
                                                    )
                                                })
                                        })
                                        .expect("official Sheet Close");
                                    native_click(window, cx, close.bounds().center());
                                }
                                Ok(())
                            })
                        })??;
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(300))
                            .await;
                        cx.update(|cx| {
                            handle.update(cx, |_, window, cx| -> anyhow::Result<()> {
                                anyhow::ensure!(
                                    !window.has_active_sheet(cx),
                                    "native dismissal must remove the Sheet (keyboard={keyboard})"
                                );
                                anyhow::ensure!(
                                    manager.read(cx).selected_package.is_none(),
                                    "detail selection must retire"
                                );
                                anyhow::ensure!(
                                    std::fs::read(&path)? == saved_before_close,
                                    "dismissal must not rewrite saved consent"
                                );
                                Ok(())
                            })
                        })??;
                    }
                    Ok(())
                }
                .await;
                cx.update(|cx| {
                    *recorded.borrow_mut() = Some(result);
                    cx.quit();
                });
            })
            .detach();
        });
    outcome
        .borrow_mut()
        .take()
        .expect("native fixture completed")
        .expect("consent dismissal");
}

fn native_click(window: &mut Window, cx: &mut App, position: gpui_kit::Point<gpui_kit::Pixels>) {
    window.simulate_mouse_move(position, cx);
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            position,
            button: gpui_kit::MouseButton::Left,
            ..Default::default()
        }),
        cx,
    );
    window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            position,
            button: gpui_kit::MouseButton::Left,
            ..Default::default()
        }),
        cx,
    );
}
