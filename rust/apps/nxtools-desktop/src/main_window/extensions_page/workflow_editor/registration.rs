use super::{
    WorkflowEditor, button,
    dialogs::{actions, scroll_body, textarea},
    input,
    variables::{Choices, choices, refresh_selection, selected, type_label},
};
use gpui_kit::component::{
    Sizable as _, StyledExt as _,
    alert::Alert,
    checkbox::Checkbox,
    description_list::{DescriptionItem, DescriptionList},
    dialog::Dialog,
    form::{Field, Form},
    input::{Input, InputState, Textarea, TextareaState},
    select::Select,
    tag::Tag,
};
use gpui_kit::{
    App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _,
    Window, div, px,
};
use nxtools_extensions::{
    AcceptedInput, DeclarativeAction, Handler, InputKind, UrlMatch,
    workflow::{WorkflowDefinition, WorkflowDraft, WorkflowRole, context_schema},
};
use std::{cell::RefCell, rc::Rc};

pub(in crate::main_window) fn role(handler: &Handler) -> WorkflowRole {
    WorkflowRole::from_entry(&handler.feature, &handler.entry).expect("workflow registration role")
}
pub(in crate::main_window) fn role_label(role: WorkflowRole) -> &'static str {
    match role {
        WorkflowRole::ClipboardAction => "剪贴板 · 所选条目操作",
        WorkflowRole::ClipboardCommitted => "剪贴板 · 新内容提交事件",
        WorkflowRole::DownloadResolve => "下载 · 链接解析",
        WorkflowRole::DownloadAction => "下载 · 所选任务操作",
        WorkflowRole::DownloadCreated => "下载 · 任务创建事件",
        WorkflowRole::DownloadCompleted => "下载 · 任务完成事件",
        WorkflowRole::DownloadFailed => "下载 · 任务失败事件",
        WorkflowRole::QuickLaunchCommand => "速启 · 关键词功能",
        WorkflowRole::QuickLaunchProvider => "速启 · 搜索提供者",
        WorkflowRole::ToolsAction => "扩展 · 手动功能",
    }
}
pub(in crate::main_window) fn default_handler(role: WorkflowRole) -> Handler {
    let (feature, entry) = role.entry();
    Handler {
        id: "workflow".into(),
        title: "新功能".into(),
        feature: feature.into(),
        entry: entry.into(),
        keywords: Vec::new(),
        url_matches: Vec::new(),
        accepts: None,
        action: DeclarativeAction::Workflow {
            definition: WorkflowDefinition::default(),
        },
    }
}
struct MatchFields {
    host: Entity<InputState>,
    path: Entity<InputState>,
    priority: Entity<InputState>,
    subdomains: Rc<std::cell::Cell<bool>>,
}
pub(in crate::main_window) struct RegistrationForm {
    original: Handler,
    role: Choices,
    title: Entity<InputState>,
    keywords: Entity<TextareaState>,
    matches: Rc<RefCell<Vec<MatchFields>>>,
    kinds: Vec<(InputKind, Rc<std::cell::Cell<bool>>)>,
    restrict: Rc<std::cell::Cell<bool>>,
    minimum: Entity<InputState>,
    maximum: Entity<InputState>,
    bytes: Entity<InputState>,
    _changed: gpui_kit::Subscription,
}
impl RegistrationForm {
    pub(in crate::main_window) fn new(handler: Handler, window: &mut Window, cx: &mut App) -> Self {
        let role = choices(
            WorkflowRole::ALL
                .into_iter()
                .map(|r| role_label(r).into())
                .collect(),
            WorkflowRole::ALL
                .iter()
                .position(|r| *r == role(&handler))
                .unwrap_or(0),
            window,
            cx,
        );
        let changed = refresh_selection(&role, window, cx);
        let matches = handler
            .url_matches
            .iter()
            .map(|m| MatchFields {
                host: input(m.host.clone(), window, cx),
                path: input(m.path.clone(), window, cx),
                priority: input(m.priority.to_string(), window, cx),
                subdomains: Rc::new(std::cell::Cell::new(m.include_subdomains)),
            })
            .collect();
        let accepts = handler.accepts.as_ref();
        Self {
            title: input(handler.title.clone(), window, cx),
            keywords: textarea(handler.keywords.join("\n"), window, cx),
            matches: Rc::new(RefCell::new(matches)),
            kinds: [
                InputKind::Text,
                InputKind::Files,
                InputKind::Image,
                InputKind::Download,
            ]
            .into_iter()
            .map(|kind| {
                (
                    kind,
                    Rc::new(std::cell::Cell::new(
                        accepts.is_some_and(|a| a.kinds.contains(&kind)),
                    )),
                )
            })
            .collect(),
            restrict: Rc::new(std::cell::Cell::new(accepts.is_some())),
            minimum: input(accepts.map_or(1, |a| a.min_items).to_string(), window, cx),
            maximum: input(accepts.map_or(32, |a| a.max_items).to_string(), window, cx),
            bytes: input(
                accepts
                    .and_then(|a| a.max_bytes)
                    .map_or(String::new(), |n| n.to_string()),
                window,
                cx,
            ),
            original: handler,
            role,
            _changed: changed,
        }
    }
    pub(in crate::main_window) fn fields(&self, cx: &App) -> Form {
        let role = WorkflowRole::ALL[selected(&self.role, cx)];
        let mut form = Form::new()
            .child(
                Field::new()
                    .label("接入与触发")
                    .child(Select::new(&self.role)),
            )
            .child(
                Field::new()
                    .label("功能入口标题")
                    .child(Input::new(&self.title)),
            );
        if matches!(
            role,
            WorkflowRole::QuickLaunchCommand | WorkflowRole::QuickLaunchProvider
        ) {
            form = form.child(
                Field::new()
                    .label("关键词（每行一个）")
                    .description("普通搜索参与仍需保存后显式启用。关键词功能至少填写一个关键词。")
                    .child(Textarea::new(&self.keywords).h(px(70.))),
            );
        }
        if role == WorkflowRole::DownloadResolve {
            for (index, m) in self.matches.borrow().iter().enumerate() {
                let flag = m.subdomains.clone();
                let rows = self.matches.clone();
                form = form.child(
                    Field::new()
                        .label(format!("站点规则 {}", index + 1))
                        .child(
                            Form::new()
                                .columns(2)
                                .child(Field::new().label("主机名").child(Input::new(&m.host)))
                                .child(Field::new().label("路径匹配").child(Input::new(&m.path)))
                                .child(Field::new().label("优先级").child(Input::new(&m.priority)))
                                .child(
                                    Field::new().child(
                                        Checkbox::new(("workflow-subdomains", index))
                                            .label("包括子域名")
                                            .checked(flag.get())
                                            .on_change(move |value, window, _| {
                                                flag.set(*value);
                                                window.refresh();
                                            }),
                                    ),
                                ),
                        )
                        .child(
                            button(("workflow-remove-match", index), "删除规则").on_click(
                                move |_, window, _| {
                                    rows.borrow_mut().remove(index);
                                    window.refresh();
                                },
                            ),
                        ),
                );
            }
            let rows = self.matches.clone();
            form = form.child(
                Field::new()
                    .description("留空使用原解析链配置；规则不创建下载任务。")
                    .child(button("workflow-add-match", "添加站点规则").on_click(
                        move |_, window, cx| {
                            rows.borrow_mut().push(MatchFields {
                                host: input(String::new(), window, cx),
                                path: input("*".into(), window, cx),
                                priority: input("0".into(), window, cx),
                                subdomains: Rc::new(std::cell::Cell::new(false)),
                            });
                            window.refresh();
                        },
                    )),
            );
        }
        if matches!(
            role,
            WorkflowRole::ClipboardAction | WorkflowRole::DownloadAction
        ) {
            let flag = self.restrict.clone();
            form = form.child(
                Field::new().child(
                    Checkbox::new("workflow-accepts-restrict")
                        .label("限制接受的输入")
                        .checked(flag.get())
                        .on_change(move |v, window, _| {
                            flag.set(*v);
                            window.refresh();
                        }),
                ),
            );
            if self.restrict.get() {
                for (kind, flag) in &self.kinds {
                    if (role == WorkflowRole::DownloadAction) != (*kind == InputKind::Download) {
                        continue;
                    }
                    let flag = flag.clone();
                    let label = match kind {
                        InputKind::Text => "文本",
                        InputKind::Files => "文件",
                        InputKind::Image => "图片元数据",
                        InputKind::Download => "下载任务",
                    };
                    form = form.child(
                        Field::new().child(
                            Checkbox::new(label)
                                .label(label)
                                .checked(flag.get())
                                .on_change(move |v, window, _| {
                                    flag.set(*v);
                                    window.refresh();
                                }),
                        ),
                    );
                }
                form = form
                    .child(
                        Field::new()
                            .label("最少条目")
                            .child(Input::new(&self.minimum)),
                    )
                    .child(
                        Field::new()
                            .label("最多条目（1–32）")
                            .child(Input::new(&self.maximum)),
                    )
                    .child(
                        Field::new()
                            .label("最大字节数（可选，仅文本／文件）")
                            .child(Input::new(&self.bytes)),
                    );
            }
        }
        form.child(Field::new().description(
            "更改入口保留已有步骤与引用，错误会明确显示；保存和测试不会开启事件订阅或搜索参与。",
        ))
    }
    pub(in crate::main_window) fn finish(&self, cx: &App) -> Result<Handler, String> {
        let mut handler = self.original.clone();
        let role = WorkflowRole::ALL[selected(&self.role, cx)];
        let (feature, entry) = role.entry();
        handler.feature = feature.into();
        handler.entry = entry.into();
        handler.title = self.title.read(cx).value().trim().to_owned();
        if handler.title.is_empty() {
            return Err("请输入功能入口标题。".into());
        }
        handler.keywords = if matches!(
            role,
            WorkflowRole::QuickLaunchCommand | WorkflowRole::QuickLaunchProvider
        ) {
            self.keywords
                .read(cx)
                .value()
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        } else {
            Vec::new()
        };
        if role == WorkflowRole::QuickLaunchCommand && handler.keywords.is_empty() {
            return Err("关键词功能至少需要一个关键词。".into());
        }
        handler.url_matches = if role == WorkflowRole::DownloadResolve {
            self.matches
                .borrow()
                .iter()
                .map(|m| {
                    Ok(UrlMatch {
                        host: m.host.read(cx).value().trim().into(),
                        path: m.path.read(cx).value().to_string(),
                        include_subdomains: m.subdomains.get(),
                        priority: m
                            .priority
                            .read(cx)
                            .value()
                            .trim()
                            .parse()
                            .map_err(|_| "优先级须为整数。")?,
                    })
                })
                .collect::<Result<_, String>>()?
        } else {
            Vec::new()
        };
        handler.accepts = if matches!(
            role,
            WorkflowRole::ClipboardAction | WorkflowRole::DownloadAction
        ) && self.restrict.get()
        {
            let raw = self.bytes.read(cx).value();
            let a = AcceptedInput {
                kinds: self
                    .kinds
                    .iter()
                    .filter(|(k, v)| {
                        v.get()
                            && ((role == WorkflowRole::DownloadAction)
                                == (*k == InputKind::Download))
                    })
                    .map(|(k, _)| *k)
                    .collect(),
                min_items: self
                    .minimum
                    .read(cx)
                    .value()
                    .trim()
                    .parse()
                    .map_err(|_| "最少条目须为整数。")?,
                max_items: self
                    .maximum
                    .read(cx)
                    .value()
                    .trim()
                    .parse()
                    .map_err(|_| "最多条目须为整数。")?,
                max_bytes: if raw.trim().is_empty() {
                    None
                } else {
                    Some(raw.trim().parse().map_err(|_| "字节数须为整数。")?)
                },
            };
            if !a.validate() {
                return Err(
                    "输入限制无效：条目为 1–32，字节限制仅支持文本／文件且不超过 131072。".into(),
                );
            }
            Some(a)
        } else {
            None
        };
        Ok(handler)
    }
}
fn default_result_for_role(
    role: WorkflowRole,
) -> nxtools_extensions::workflow::WorkflowResultBinding {
    use nxtools_extensions::workflow::WorkflowResultBinding;
    match role {
        WorkflowRole::DownloadResolve => WorkflowResultBinding::NotHandled,
        WorkflowRole::QuickLaunchCommand | WorkflowRole::QuickLaunchProvider => {
            WorkflowResultBinding::Candidates { items: Vec::new() }
        }
        _ => WorkflowResultBinding::Action,
    }
}

fn result_compatible_with_role(
    role: WorkflowRole,
    result: &nxtools_extensions::workflow::WorkflowResultBinding,
) -> bool {
    use nxtools_extensions::workflow::WorkflowResultBinding;
    match result {
        WorkflowResultBinding::Action => !role.calculates(),
        WorkflowResultBinding::NotHandled | WorkflowResultBinding::Resolve { .. } => {
            role == WorkflowRole::DownloadResolve
        }
        WorkflowResultBinding::Candidates { .. } => matches!(
            role,
            WorkflowRole::QuickLaunchCommand | WorkflowRole::QuickLaunchProvider
        ),
    }
}

impl WorkflowEditor {
    pub(super) fn current_handler(&self) -> Handler {
        let mut h = self.registration.clone();
        h.action = DeclarativeAction::Workflow {
            definition: self.definition().clone(),
        };
        h
    }
    #[cfg(test)]
    pub(in crate::main_window) fn initialize_registration(
        &mut self,
        mut handler: Handler,
        cx: &mut Context<Self>,
    ) {
        handler.id = self.registration.id.clone();
        let role = role(&handler);
        self.checkpoint = self.snapshot(cx);
        if self.definition().steps.is_empty() {
            self.draft.set_result(default_result_for_role(role));
        }
        self.registration = handler;
        self.changed(cx);
    }
    pub(super) fn apply_registration(&mut self, handler: Handler, cx: &mut Context<Self>) {
        self.checkpoint = self.snapshot(cx);
        let next_role = role(&handler);
        if !result_compatible_with_role(next_role, &self.definition().result) {
            self.draft.set_result(default_result_for_role(next_role));
        }
        self.registration = handler;
        self.changed(cx);
    }

    pub(super) fn edit_registration(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        let handler = self.current_handler();
        self.open_dialog(window, cx, move |view, window, cx| {
            let fields = Rc::new(RegistrationForm::new(handler, window, cx));
            let error = Rc::new(RefCell::new(None::<String>));
            move |dialog: Dialog, window: &mut Window, cx: &mut App| {
                let accepted = fields.clone();
                let view = view.clone();
                let error_ok = error.clone();
                dialog
                    .title("接入与触发")
                    .child(
                        scroll_body("workflow-registration-body", window).child(fields.fields(cx)),
                    )
                    .footer(
                        div()
                            .flex()
                            .flex_col()
                            .children(
                                error.borrow().clone().map(|e| {
                                    Alert::error("workflow-registration-error", e).small()
                                }),
                            )
                            .child(actions(
                                "workflow-registration-save",
                                "保存接入",
                                "workflow-registration-cancel",
                                "取消",
                            )),
                    )
                    .on_ok(move |_, window, cx| match accepted.finish(cx) {
                        Ok(handler) => {
                            let _ = view.update(cx, |editor, cx| {
                                editor.apply_registration(handler, cx);
                            });
                            true
                        }
                        Err(e) => {
                            *error_ok.borrow_mut() = Some(e);
                            window.refresh();
                            false
                        }
                    })
            }
        });
    }
    pub(super) fn trigger_summary(&self) -> String {
        if !self.registration.keywords.is_empty() {
            format!("关键词：{}", self.registration.keywords.join("、"))
        } else if !self.registration.url_matches.is_empty() {
            format!(
                "站点：{}",
                self.registration
                    .url_matches
                    .iter()
                    .map(|m| m.host.as_str())
                    .collect::<Vec<_>>()
                    .join("、")
            )
        } else if let Some(accepts) = &self.registration.accepts {
            let kinds = accepts
                .kinds
                .iter()
                .map(|kind| match kind {
                    InputKind::Text => "文本",
                    InputKind::Files => "文件",
                    InputKind::Image => "图片元数据",
                    InputKind::Download => "下载任务",
                })
                .collect::<Vec<_>>()
                .join("／");
            if accepts.min_items == accepts.max_items {
                format!("接受 {} 条 · {}", accepts.min_items, kinds)
            } else {
                format!(
                    "接受 {}–{} 条 · {}",
                    accepts.min_items, accepts.max_items, kinds
                )
            }
        } else {
            match self.role() {
                WorkflowRole::QuickLaunchProvider => "普通搜索（需显式启用）",
                WorkflowRole::ClipboardCommitted
                | WorkflowRole::DownloadCreated
                | WorkflowRole::DownloadCompleted
                | WorkflowRole::DownloadFailed => "自动事件（需显式启用）",
                WorkflowRole::DownloadResolve => "解析链",
                _ => "显式调用",
            }
            .into()
        }
    }

    pub(super) fn render_registration(&self, _: &mut Context<Self>) -> impl IntoElement {
        let trigger = self.trigger_summary();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(Tag::secondary().small().child(role_label(self.role())))
            .child(div().min_w_0().text_sm().whitespace_normal().child(trigger))
    }

    pub(super) fn render_context(&self, _: &mut Context<Self>) -> impl IntoElement {
        let mut description = DescriptionList::vertical().columns(1).small();
        for (index, field) in context_schema(self.role()).iter().enumerate() {
            description = description.child(
                DescriptionItem::new(field.label).value(
                    div()
                        .debug_selector(move || format!("workflow-context-value-{index}"))
                        .child(format!(
                            "{}{} · 调用时只读快照",
                            type_label(field.value_type),
                            if field.optional { "（可选）" } else { "" }
                        ))
                        .into_any_element(),
                ),
            );
        }
        div()
            .id("workflow-context")
            .debug_selector(|| "workflow-context".into())
            .flex_shrink_0()
            .child(div().font_semibold().child("本次输入"))
            .child(description)
    }
    pub(super) fn history_edit(
        &mut self,
        redo: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let current = self.snapshot(cx);
        let next = if redo {
            self.future
                .pop()
                .inspect(|_| self.history.push(current.clone()))
        } else {
            self.history
                .pop()
                .inspect(|_| self.future.push(current.clone()))
        };
        let Some(next) = next else {
            return false;
        };
        while self.draft.definition() != &next.definition {
            let changed = if redo {
                self.draft.redo()
            } else {
                self.draft.undo()
            };
            if !changed {
                break;
            }
        }
        if self.draft.definition() != &next.definition {
            self.draft = WorkflowDraft::new(next.definition.clone());
        }
        self.draft.set_selection(next.selection.clone());
        self.registration = next.handler.clone();
        self.name.update(cx, |state, cx| {
            state.set_value(next.name.clone(), window, cx)
        });
        self.description.update(cx, |state, cx| {
            state.set_value(next.description.clone(), window, cx)
        });
        self.checkpoint = next;
        self.inline_undo_step = None;
        self.inline_step = None;
        self.revision = self.revision.wrapping_add(1);
        self.validation_error = super::validate_for(self.definition(), self.role());
        self.anchor = self
            .anchor
            .filter(|id| self.definition().steps.iter().any(|step| step.id == *id));
        self.variable_selection = self.variable_selection.filter(|id| {
            self.definition()
                .variables
                .iter()
                .any(|variable| variable.id == *id)
        });
        if let super::InspectorMode::Step(id) = self.inspector_mode
            && !self.definition().steps.iter().any(|step| step.id == id)
        {
            self.inspector_mode = super::InspectorMode::Entry;
        }
        self.operation_error = None;
        cx.notify();
        true
    }
}
