use super::*;
use gpui_kit::SharedString;
use gpui_kit::component::{
    IndexPath,
    dialog::Dialog,
    form::{Field, Form},
    select::{Select, SelectState},
};
use nxtools_extensions::workflow::WorkflowRole;
use std::{cell::RefCell, rc::Rc};
use workflow_editor::registration::{RegistrationForm, default_handler};

impl ExtensionManagerView {
    pub(super) fn open_workflow(
        &mut self,
        package_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.application.read(cx).busy {
            return;
        }
        let package = package_id.as_ref().and_then(|id| {
            self.application
                .read(cx)
                .packages
                .packages
                .iter()
                .find(|package| package.manifest.id == *id && package.manifest.runtime.is_none())
                .cloned()
        });
        if package_id.is_some() && package.is_none() {
            return;
        }
        if let Some(draft) = self.settings_draft.take() {
            self.parked_settings
                .insert(draft.package_id().to_owned(), draft);
        }
        if self.detail_sheet_open {
            window.close_sheet(cx);
        }
        self.detail_sheet_open = false;
        self.selected_package = None;
        let application = self.application.clone();
        let manager = cx.weak_entity();
        if let Some(package) = package {
            let handlers: Vec<_> = package
                .manifest
                .handlers
                .iter()
                .filter(|h| {
                    matches!(
                        h.action,
                        nxtools_extensions::DeclarativeAction::Workflow { .. }
                    )
                })
                .map(|h| {
                    (
                        h.id.clone(),
                        format!("{} · {} / {}", h.title, h.feature, h.entry),
                    )
                })
                .collect();
            if handlers.is_empty() {
                return;
            }
            if handlers.len() == 1 {
                let id = handlers[0].0.clone();
                cx.defer(move |cx| {
                    if workflow_window::open_for_handler(application, package, id, cx).is_err() {
                        let _ = manager.update(cx, |manager, cx| {
                            manager.draft_error = Some("无法打开功能编辑器，请重试。".into());
                            cx.notify();
                        });
                    }
                });
            } else {
                window.defer(cx, move |window, cx| {
                    let labels = handlers
                        .iter()
                        .map(|(_, label)| label.clone().into())
                        .collect::<Vec<SharedString>>();
                    let select = cx.new(|cx| {
                        SelectState::new(labels, Some(IndexPath::default().row(0)), window, cx)
                    });
                    window.open_dialog(cx, move |dialog: Dialog, _, _| {
                        let select_ok = select.clone();
                        let handlers = handlers.clone();
                        let package = package.clone();
                        let application = application.clone();
                        dialog
                            .title("选择要编辑的功能")
                            .child(
                                Form::new().child(
                                    Field::new().label("功能入口").child(Select::new(&select)),
                                ),
                            )
                            .footer(workflow_editor::dialogs::actions(
                                "workflow-select-handler",
                                "编辑功能",
                                "workflow-select-handler-cancel",
                                "取消",
                            ))
                            .on_ok(move |_, _, cx| {
                                let index =
                                    select_ok.read(cx).selected_index(cx).map_or(0, |i| i.row);
                                let id = handlers[index].0.clone();
                                let application = application.clone();
                                let package = package.clone();
                                cx.defer(move |cx| {
                                    let _ = workflow_window::open_for_handler(
                                        application,
                                        package,
                                        id,
                                        cx,
                                    );
                                });
                                true
                            })
                    });
                });
            }
        } else {
            window.defer(cx, move |window, cx| {
                let fields = Rc::new(RegistrationForm::new(
                    default_handler(WorkflowRole::ClipboardAction),
                    window,
                    cx,
                ));
                let error = Rc::new(RefCell::new(None::<String>));
                window.open_dialog(cx, move |dialog: Dialog, window, cx| {
                    let accepted = fields.clone();
                    let error_ok = error.clone();
                    let application = application.clone();
                    let manager = manager.clone();
                    dialog
                        .title("创建功能 · 接入与触发")
                        .w(px(560.))
                        .overlay_closable(false)
                        .bg(crate::theme::overlay_background(cx))
                        .child(
                            workflow_editor::dialogs::scroll_body("workflow-create-body", window)
                                .child(fields.fields(cx)),
                        )
                        .footer(
                            div()
                                .flex()
                                .flex_col()
                                .children(
                                    error
                                        .borrow()
                                        .clone()
                                        .map(|e| Alert::error("workflow-create-error", e).small()),
                                )
                                .child(workflow_editor::dialogs::actions(
                                    "workflow-create-accept",
                                    "创建功能",
                                    "workflow-create-cancel",
                                    "取消",
                                )),
                        )
                        .on_ok(move |_, window, cx| match accepted.finish(cx) {
                            Err(e) => {
                                *error_ok.borrow_mut() = Some(e);
                                window.refresh();
                                false
                            }
                            Ok(handler) => {
                                let application = application.clone();
                                let manager = manager.clone();
                                cx.defer(move |cx| {
                                    match workflow_window::open(application, None, cx).and_then(
                                        |handle| {
                                            workflow_window::editor(handle, cx)
                                                .map(|editor| (handle, editor))
                                        },
                                    ) {
                                        Ok((handle, editor)) => {
                                            let _ = handle.update(cx, |_, window, cx| {
                                                editor.update(cx, |editor, cx| {
                                                    editor.initialize_registration_named(
                                                        handler, window, cx,
                                                    )
                                                })
                                            });
                                        }
                                        Err(_) => {
                                            let _ = manager.update(cx, |manager, cx| {
                                                manager.draft_error =
                                                    Some("无法创建功能编辑器，请重试。".into());
                                                cx.notify();
                                            });
                                        }
                                    }
                                });
                                true
                            }
                        })
                });
            });
        }
        cx.notify();
    }
}
