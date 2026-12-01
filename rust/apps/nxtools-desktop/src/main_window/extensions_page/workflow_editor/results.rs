use super::{
    WorkflowEditor,
    bindings::ValueBindingForm,
    button,
    dialogs::{BindingForm, actions, scroll_body},
    input,
    variables::{Choices, choices, refresh_selection, selected},
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
    alert::Alert,
    checkbox::Checkbox,
    dialog::Dialog,
    form::{Field, Form},
    input::{Input, InputState},
    select::Select,
};
use gpui_kit::{
    App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _,
    Subscription, Window, div,
};
use nxtools_extensions::workflow::{
    ContextField, TextBinding, ValueBinding, WorkflowCandidate, WorkflowCandidateAction,
    WorkflowDefinition, WorkflowDraft, WorkflowHeader, WorkflowRequestContext,
    WorkflowResultBinding, WorkflowRole, WorkflowValue, WorkflowValueType, WorkflowVariable,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

type Flag = Rc<Cell<bool>>;
type HeaderFields = Rc<RefCell<Vec<(Entity<InputState>, Entity<InputState>)>>>;
fn flag(value: bool) -> Flag {
    Rc::new(Cell::new(value))
}
fn check(form: Form, id: &'static str, label: &'static str, value: &Flag) -> Form {
    let value = value.clone();
    form.child(
        Field::new().child(
            Checkbox::new(id)
                .label(label)
                .checked(value.get())
                .on_change(move |v, window, _| {
                    value.set(*v);
                    window.refresh();
                }),
        ),
    )
}
fn literal(value: &str) -> TextBinding {
    TextBinding::Literal {
        value: value.into(),
    }
}
struct CandidateForm {
    id: Entity<InputState>,
    title: BindingForm,
    subtitle: BindingForm,
    action: Choices,
    target: BindingForm,
    arguments: Rc<RefCell<Vec<BindingForm>>>,
    directory: BindingForm,
    conditional: Flag,
    when: ValueBindingForm,
    _changed: Subscription,
}
impl CandidateForm {
    fn new(
        item: &WorkflowCandidate,
        definition: &WorkflowDefinition,
        role: WorkflowRole,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let (index, target, arguments, directory) = match &item.action {
            WorkflowCandidateAction::Open { target } => {
                (0, target.clone(), Vec::new(), literal(""))
            }
            WorkflowCandidateAction::Copy { text } => (1, text.clone(), Vec::new(), literal("")),
            WorkflowCandidateAction::Query { text } => (2, text.clone(), Vec::new(), literal("")),
            WorkflowCandidateAction::Program {
                executable,
                arguments,
                working_directory,
            } => (
                3,
                executable.clone(),
                arguments.clone(),
                working_directory.clone(),
            ),
        };
        let binding = |value: &TextBinding, window: &mut Window, cx: &mut App| {
            BindingForm::new_for(
                value,
                &[],
                &definition.variables,
                role,
                &definition.steps,
                window,
                cx,
            )
        };
        let action = choices(
            vec![
                "打开目标".into(),
                "复制文本".into(),
                "更新查询".into(),
                "运行程序".into(),
            ],
            index,
            window,
            cx,
        );
        let changed = refresh_selection(&action, window, cx);
        Self {
            id: input(item.id.clone(), window, cx),
            title: binding(&item.title, window, cx),
            subtitle: binding(&item.subtitle, window, cx),
            target: binding(&target, window, cx),
            arguments: Rc::new(RefCell::new(
                arguments.iter().map(|a| binding(a, window, cx)).collect(),
            )),
            directory: binding(&directory, window, cx),
            action,
            conditional: flag(item.when.is_some()),
            when: ValueBindingForm::new(
                item.when.as_ref().unwrap_or(&ValueBinding::Literal {
                    value: WorkflowValue::Boolean(true),
                }),
                WorkflowValueType::Boolean,
                role,
                &definition.steps,
                &definition.variables,
                window,
                cx,
            ),
            _changed: changed,
        }
    }
    fn fields(&self, definition: &WorkflowDefinition, role: WorkflowRole, cx: &App) -> Form {
        let mut form = Form::new().child(
            Field::new()
                .label("候选标识（同一功能内唯一）")
                .child(Input::new(&self.id)),
        );
        form = self.title.add_fields(form, "候选标题", cx);
        form = self.subtitle.add_fields(form, "副标题", cx);
        form = check(
            form,
            "workflow-candidate-conditional",
            "仅在条件为真时返回此候选",
            &self.conditional,
        );
        if self.conditional.get() {
            form = self.when.fields(form, "返回条件（布尔）", cx);
        }
        form = form.child(
            Field::new()
                .label("选中后执行的动作（计算时不执行）")
                .child(Select::new(&self.action)),
        );
        form = self.target.add_fields(
            form,
            if selected(&self.action, cx) == 3 {
                "可执行文件"
            } else {
                "目标／文本"
            },
            cx,
        );
        if selected(&self.action, cx) == 3 {
            for (index, argument) in self.arguments.borrow().iter().enumerate() {
                let rows = self.arguments.clone();
                form = argument
                    .add_fields(form, "程序参数", cx)
                    .child(Field::new().child(
                        button(("workflow-candidate-remove-argument", index), "删除参数").on_click(
                            move |_, window, _| {
                                rows.borrow_mut().remove(index);
                                window.refresh();
                            },
                        ),
                    ));
            }
            let rows = self.arguments.clone();
            let definition = definition.clone();
            form = form.child(Field::new().child(
                button("workflow-candidate-add-argument", "添加参数").on_click(
                    move |_, window, cx| {
                        rows.borrow_mut().push(BindingForm::new_for(
                            &literal(""),
                            &[],
                            &definition.variables,
                            role,
                            &definition.steps,
                            window,
                            cx,
                        ));
                        window.refresh();
                    },
                ),
            ));
            form = self.directory.add_fields(form, "工作目录", cx);
        }
        form
    }
    fn finish(&self, cx: &App) -> Result<(WorkflowCandidate, Vec<WorkflowVariable>), String> {
        let mut variables = Vec::new();
        for b in [&self.title, &self.subtitle, &self.target] {
            variables.extend(b.created(cx));
        }
        let action = match selected(&self.action, cx) {
            1 => WorkflowCandidateAction::Copy {
                text: self.target.value(cx),
            },
            2 => WorkflowCandidateAction::Query {
                text: self.target.value(cx),
            },
            3 => {
                variables.extend(self.directory.created(cx));
                for a in self.arguments.borrow().iter() {
                    variables.extend(a.created(cx));
                }
                WorkflowCandidateAction::Program {
                    executable: self.target.value(cx),
                    arguments: self
                        .arguments
                        .borrow()
                        .iter()
                        .map(|a| a.value(cx))
                        .collect(),
                    working_directory: self.directory.value(cx),
                }
            }
            _ => WorkflowCandidateAction::Open {
                target: self.target.value(cx),
            },
        };
        let when = if self.conditional.get() {
            variables.extend(self.when.created(cx)?);
            Some(self.when.value(cx)?)
        } else {
            None
        };
        Ok((
            WorkflowCandidate {
                id: self.id.read(cx).value().trim().into(),
                title: self.title.value(cx),
                subtitle: self.subtitle.value(cx),
                action,
                when,
            },
            variables,
        ))
    }
}
struct ResultForm {
    definition: WorkflowDefinition,
    role: WorkflowRole,
    mode: Choices,
    modes: Vec<u8>,
    url: BindingForm,
    use_handled: Flag,
    handled: ValueBindingForm,
    use_filename: Flag,
    filename: BindingForm,
    replace_context: Flag,
    headers: HeaderFields,
    cookie: Entity<InputState>,
    referrer: Entity<InputState>,
    ttl: Entity<InputState>,
    candidates: Rc<RefCell<Vec<CandidateForm>>>,
    _changed: Subscription,
}
impl ResultForm {
    fn new(
        definition: WorkflowDefinition,
        role: WorkflowRole,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let current = match definition.result {
            WorkflowResultBinding::Action => 0,
            WorkflowResultBinding::NotHandled => 1,
            WorkflowResultBinding::Resolve { .. } => 2,
            WorkflowResultBinding::Candidates { .. } => 3,
        };
        let mut modes = match role {
            WorkflowRole::DownloadResolve => vec![1, 2],
            WorkflowRole::QuickLaunchCommand | WorkflowRole::QuickLaunchProvider => vec![3],
            _ => vec![0],
        };
        if !modes.contains(&current) {
            modes.push(current);
        }
        let mode = choices(
            modes.iter().map(|m| result_label(*m).into()).collect(),
            modes.iter().position(|m| *m == current).unwrap_or(0),
            window,
            cx,
        );
        let changed = refresh_selection(&mode, window, cx);
        let (url, handled, filename, context, ttl) = if let WorkflowResultBinding::Resolve {
            url,
            handled,
            file_name,
            context,
            valid_for_ms,
        } = &definition.result
        {
            (
                url.clone(),
                handled.clone(),
                file_name.clone(),
                context.clone(),
                *valid_for_ms,
            )
        } else {
            (
                TextBinding::Context {
                    field: ContextField::DownloadCurrentUrl,
                },
                None,
                None,
                None,
                None,
            )
        };
        let binding = |value: &TextBinding, window: &mut Window, cx: &mut App| {
            BindingForm::new_for(
                value,
                &[],
                &definition.variables,
                role,
                &definition.steps,
                window,
                cx,
            )
        };
        let candidates = if let WorkflowResultBinding::Candidates { items } = &definition.result {
            items
                .iter()
                .map(|i| CandidateForm::new(i, &definition, role, window, cx))
                .collect()
        } else {
            Vec::new()
        };
        let headers = context.as_ref().map_or(Vec::new(), |c| {
            c.headers
                .iter()
                .map(|h| {
                    (
                        input(h.name.clone(), window, cx),
                        input(h.value.clone(), window, cx),
                    )
                })
                .collect()
        });
        Self {
            mode,
            modes,
            url: binding(&url, window, cx),
            use_handled: flag(handled.is_some()),
            handled: ValueBindingForm::new(
                handled.as_ref().unwrap_or(&ValueBinding::Literal {
                    value: WorkflowValue::Boolean(true),
                }),
                WorkflowValueType::Boolean,
                role,
                &definition.steps,
                &definition.variables,
                window,
                cx,
            ),
            use_filename: flag(filename.is_some()),
            filename: binding(filename.as_ref().unwrap_or(&literal("")), window, cx),
            replace_context: flag(context.is_some()),
            headers: Rc::new(RefCell::new(headers)),
            cookie: input(
                context
                    .as_ref()
                    .and_then(|c| c.cookie.clone())
                    .unwrap_or_default(),
                window,
                cx,
            ),
            referrer: input(
                context
                    .as_ref()
                    .and_then(|c| c.referrer.clone())
                    .unwrap_or_default(),
                window,
                cx,
            ),
            ttl: input(ttl.map_or(String::new(), |t| t.to_string()), window, cx),
            candidates: Rc::new(RefCell::new(candidates)),
            definition,
            role,
            _changed: changed,
        }
    }
    fn fields(&self, cx: &App) -> Form {
        let mut form = Form::new().child(
            Field::new()
                .label("业务结果")
                .child(Select::new(&self.mode)),
        );
        match self.modes[selected(&self.mode, cx)] {
            2 => {
                form = self.url.add_fields(form, "解析后的 HTTP(S) 链接", cx);
                form = check(
                    form,
                    "workflow-result-handled",
                    "按布尔条件决定是否处理",
                    &self.use_handled,
                );
                if self.use_handled.get() {
                    form = self
                        .handled
                        .fields(form, "处理条件（false 表示未处理）", cx);
                }
                form = check(
                    form,
                    "workflow-result-filename",
                    "指定文件名",
                    &self.use_filename,
                );
                if self.use_filename.get() {
                    form = self.filename.add_fields(form, "文件名", cx);
                }
                form = form.child(
                    Field::new()
                        .label("有效时长（毫秒，可选）")
                        .child(Input::new(&self.ttl)),
                );
                form = check(
                    form,
                    "workflow-result-context",
                    "整体替换请求上下文（不选则继承）",
                    &self.replace_context,
                );
                if self.replace_context.get() {
                    for (index, (name, value)) in self.headers.borrow().iter().enumerate() {
                        let rows = self.headers.clone();
                        form = form
                            .child(Field::new().label("请求头名称").child(Input::new(name)))
                            .child(Field::new().label("请求头值").child(Input::new(value)))
                            .child(Field::new().child(
                                button(("workflow-header-remove", index), "删除请求头").on_click(
                                    move |_, window, _| {
                                        rows.borrow_mut().remove(index);
                                        window.refresh();
                                    },
                                ),
                            ));
                    }
                    let rows = self.headers.clone();
                    form = form
                        .child(Field::new().child(
                            button("workflow-header-add", "添加请求头").on_click(
                                move |_, window, cx| {
                                    rows.borrow_mut().push((
                                        input(String::new(), window, cx),
                                        input(String::new(), window, cx),
                                    ));
                                    window.refresh();
                                },
                            ),
                        ))
                        .child(
                            Field::new()
                                .label("Cookie（可选）")
                                .child(Input::new(&self.cookie)),
                        )
                        .child(
                            Field::new()
                                .label("Referrer（可选）")
                                .child(Input::new(&self.referrer)),
                        );
                }
            }
            3 => {
                for (index, item) in self.candidates.borrow().iter().enumerate() {
                    let rows = self.candidates.clone();
                    form = form
                        .child(
                            Field::new().label(format!("候选 {}", index + 1)).child(
                                div()
                                    .id(("workflow-candidate-form", index))
                                    .child(item.fields(&self.definition, self.role, cx)),
                            ),
                        )
                        .child(Field::new().child(
                            button(("workflow-candidate-remove", index), "删除候选").on_click(
                                move |_, window, _| {
                                    rows.borrow_mut().remove(index);
                                    window.refresh();
                                },
                            ),
                        ));
                }
                let rows = self.candidates.clone();
                let definition = self.definition.clone();
                let role = self.role;
                form = form.child(
                    Field::new()
                        .description("仅计算候选与动作声明，不打开、不复制、不运行程序。")
                        .child(
                            button("workflow-candidate-add", "添加候选")
                                .disabled(self.candidates.borrow().len() >= 200)
                                .on_click(move |_, window, cx| {
                                    let id = format!("candidate-{}", uuid::Uuid::new_v4().simple());
                                    rows.borrow_mut().push(CandidateForm::new(
                                        &WorkflowCandidate {
                                            id,
                                            title: TextBinding::Context {
                                                field: ContextField::Query,
                                            },
                                            subtitle: literal(""),
                                            action: WorkflowCandidateAction::Open {
                                                target: literal(""),
                                            },
                                            when: None,
                                        },
                                        &definition,
                                        role,
                                        window,
                                        cx,
                                    ));
                                    window.refresh();
                                }),
                        ),
                );
            }
            1 => {
                form = form
                    .child(Field::new().description("明确返回未处理，原下载解析链继续下一阶段。"))
            }
            _ => {
                form =
                    form.child(Field::new().description(
                        "以真实完成状态与效果回执结束，不把末尾文本当成解析或搜索结果。",
                    ))
            }
        }
        form
    }
    fn finish(&self, cx: &App) -> Result<(WorkflowResultBinding, Vec<WorkflowVariable>), String> {
        let mut variables = Vec::new();
        let result = match self.modes[selected(&self.mode, cx)] {
            1 => WorkflowResultBinding::NotHandled,
            2 => {
                variables.extend(self.url.created(cx));
                let handled = if self.use_handled.get() {
                    variables.extend(self.handled.created(cx)?);
                    Some(self.handled.value(cx)?)
                } else {
                    None
                };
                let file_name = if self.use_filename.get() {
                    variables.extend(self.filename.created(cx));
                    Some(self.filename.value(cx))
                } else {
                    None
                };
                let optional = |value: &Entity<InputState>| {
                    let value = value.read(cx).value().to_string();
                    (!value.is_empty()).then_some(value)
                };
                let context = self.replace_context.get().then(|| WorkflowRequestContext {
                    headers: self
                        .headers
                        .borrow()
                        .iter()
                        .map(|(name, value)| WorkflowHeader {
                            name: name.read(cx).value().to_string(),
                            value: value.read(cx).value().to_string(),
                        })
                        .collect(),
                    cookie: optional(&self.cookie),
                    referrer: optional(&self.referrer),
                });
                let ttl = self.ttl.read(cx).value();
                let valid_for_ms = if ttl.trim().is_empty() {
                    None
                } else {
                    Some(ttl.trim().parse().map_err(|_| "有效时长须为非负整数。")?)
                };
                WorkflowResultBinding::Resolve {
                    url: self.url.value(cx),
                    handled,
                    file_name,
                    context,
                    valid_for_ms,
                }
            }
            3 => {
                let mut items = Vec::new();
                for item in self.candidates.borrow().iter() {
                    let (item, created) = item.finish(cx)?;
                    items.push(item);
                    variables.extend(created);
                }
                WorkflowResultBinding::Candidates { items }
            }
            _ => WorkflowResultBinding::Action,
        };
        Ok((result, variables))
    }
}
fn result_label(mode: u8) -> &'static str {
    match mode {
        1 => "未处理",
        2 => "返回解析结果",
        3 => "返回速启候选",
        _ => "动作／事件完成",
    }
}
impl WorkflowEditor {
    pub(super) fn result_summary(&self) -> String {
        match &self.definition().result {
            WorkflowResultBinding::Action => "动作／事件完成 · 返回实际效果回执".into(),
            WorkflowResultBinding::NotHandled => "未处理 · 交由后续解析器".into(),
            WorkflowResultBinding::Resolve { .. } => "返回下载解析结果".into(),
            WorkflowResultBinding::Candidates { items } => {
                if items.is_empty() {
                    "返回速启候选（尚未添加候选）".into()
                } else {
                    format!("返回 {} 个速启候选", items.len())
                }
            }
        }
    }

    pub(super) fn render_result(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = match self.definition().result {
            WorkflowResultBinding::Action => 0,
            WorkflowResultBinding::NotHandled => 1,
            WorkflowResultBinding::Resolve { .. } => 2,
            WorkflowResultBinding::Candidates { .. } => 3,
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .font_semibold()
                    .child(format!("业务结果 · {}", result_label(mode))),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.result_summary()),
            )
            .child(
                button("workflow-result-edit", "配置结果")
                    .debug_selector(|| "workflow-result-edit".into())
                    .disabled(self.locked())
                    .on_click(cx.listener(|editor, _, window, cx| editor.edit_result(window, cx))),
            )
    }
    pub(super) fn edit_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        let definition = self.definition().clone();
        let role = self.role();
        self.open_dialog(window, cx, move |view, window, cx| {
            let fields = Rc::new(ResultForm::new(definition, role, window, cx));
            let error = Rc::new(RefCell::new(None::<String>));
            move |dialog: Dialog, window: &mut Window, cx: &mut App| {
                let fields_ok = fields.clone();
                let view = view.clone();
                let error_ok = error.clone();
                dialog
                    .title("业务结果")
                    .child(scroll_body("workflow-result-form", window).child(fields.fields(cx)))
                    .footer(
                        div()
                            .flex()
                            .flex_col()
                            .children(
                                error
                                    .borrow()
                                    .clone()
                                    .map(|e| Alert::error("workflow-result-form-error", e).small()),
                            )
                            .child(actions(
                                "workflow-result-save",
                                "保存结果",
                                "workflow-result-cancel",
                                "取消",
                            )),
                    )
                    .on_ok(move |_, window, cx| {
                        let result = fields_ok.finish(cx).and_then(|(result, variables)| {
                            view.update(cx, |editor, cx| {
                                let mut checked = WorkflowDraft::new(editor.definition().clone());
                                for variable in &variables {
                                    checked
                                        .upsert_variable(variable.clone())
                                        .map_err(|_| "新变量名称重复或无效。")?;
                                }
                                checked.set_result(result.clone());
                                if let Err(error) = checked.definition().compile_for(editor.role())
                                    && error.step_id.is_none()
                                {
                                    return Err(super::error_message(checked.definition(), error));
                                }
                                editor.checkpoint = editor.snapshot(cx);
                                for variable in variables {
                                    editor
                                        .draft
                                        .upsert_variable(variable)
                                        .map_err(|_| "新变量无效。")?;
                                }
                                editor.draft.set_result(result);
                                editor.changed(cx);
                                Ok(())
                            })
                            .unwrap_or_else(|_| Err("编辑器已关闭。".into()))
                        });
                        if let Err(e) = result {
                            *error_ok.borrow_mut() = Some(e);
                            window.refresh();
                            false
                        } else {
                            true
                        }
                    })
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[gpui_kit::test]
    fn workflow_resolver_result_form_roundtrips_every_declared_field(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (_, window) = super::super::tests::mount(cx);
        window.update(|window, cx| {
            let result = WorkflowResultBinding::Resolve {
                url: TextBinding::Context {
                    field: ContextField::DownloadCurrentUrl,
                },
                handled: Some(ValueBinding::Literal {
                    value: WorkflowValue::Boolean(false),
                }),
                file_name: Some(literal("fixture.bin")),
                context: Some(WorkflowRequestContext {
                    headers: vec![WorkflowHeader {
                        name: "X-Fixture".into(),
                        value: "sample".into(),
                    }],
                    cookie: Some("fixture=1".into()),
                    referrer: Some("https://example.invalid/".into()),
                }),
                valid_for_ms: Some(60000),
            };
            let form = ResultForm::new(
                WorkflowDefinition {
                    result: result.clone(),
                    ..Default::default()
                },
                WorkflowRole::DownloadResolve,
                window,
                cx,
            );
            let (actual, variables) = form.finish(cx).expect("resolver form");
            assert_eq!(actual, result);
            assert!(variables.is_empty());
        });
    }
    #[gpui_kit::test]
    fn workflow_candidate_result_form_preserves_declarations_without_activation(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (_, window) = super::super::tests::mount(cx);
        window.update(|window, cx| {
            let actions = vec![
                WorkflowCandidateAction::Open {
                    target: literal("https://example.invalid/"),
                },
                WorkflowCandidateAction::Copy {
                    text: literal("sample"),
                },
                WorkflowCandidateAction::Query {
                    text: TextBinding::Context {
                        field: ContextField::Query,
                    },
                },
                WorkflowCandidateAction::Program {
                    executable: literal("fixture.exe"),
                    arguments: vec![
                        literal("one"),
                        TextBinding::Context {
                            field: ContextField::Query,
                        },
                    ],
                    working_directory: literal("C:\\fixture"),
                },
            ];
            let result = WorkflowResultBinding::Candidates {
                items: actions
                    .into_iter()
                    .enumerate()
                    .map(|(i, action)| WorkflowCandidate {
                        id: format!("fixture-{i}"),
                        title: literal("Fixture"),
                        subtitle: literal("Test only"),
                        action,
                        when: Some(ValueBinding::Context {
                            field: ContextField::KeywordMode,
                        }),
                    })
                    .collect(),
            };
            let form = ResultForm::new(
                WorkflowDefinition {
                    result: result.clone(),
                    ..Default::default()
                },
                WorkflowRole::QuickLaunchCommand,
                window,
                cx,
            );
            let (actual, variables) = form.finish(cx).expect("candidate declarations");
            assert_eq!(actual, result);
            assert!(variables.is_empty());
        });
    }
}
