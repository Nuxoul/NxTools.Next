use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
    alert::Alert,
    checkbox::Checkbox,
    dialog::Dialog,
    form::{Field, Form},
    input::Textarea,
};
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Styled as _, Window, div, px,
};
use nxtools_extensions::workflow::{
    MAX_TEXT_BYTES, StepProgress, StepState, TextBinding, WorkflowAction, WorkflowDefinition,
    WorkflowInput, WorkflowOutcome, WorkflowOutput, WorkflowReceipt, WorkflowRole,
    WorkflowRunResult, WorkflowRunStatus, WorkflowTextSource, WorkflowValue,
};
use tokio::sync::watch;
use uuid::Uuid;

use super::{
    EditorEvent, EditorRunRequest, WorkflowEditor,
    dialogs::{actions, scroll_body, textarea},
    error_message,
    history::{HistoryChoice, HistoryPicker},
    procedure::display_name,
};

pub(super) struct Trial {
    pub(super) definition: WorkflowDefinition,
    pub(super) revision: u64,
    pub(super) active: bool,
    pub(super) stop_requested: bool,
    pub(super) cancel: Option<watch::Sender<bool>>,
    pub(super) failure: Option<String>,
    candidate_feedback: Option<String>,
    pub(super) states: BTreeMap<Uuid, StepState>,
    result: Option<WorkflowRunResult>,
}

impl WorkflowEditor {
    pub(super) fn open_test(
        &mut self,
        step_id: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.role() != WorkflowRole::ClipboardAction
            || self
                .definition()
                .steps
                .iter()
                .any(|s| s.action.value_binding().is_some())
            || step_id.is_some_and(|id| {
                self.definition()
                    .steps
                    .iter()
                    .find(|s| s.id == id)
                    .is_some_and(|s| {
                        s.action.value_binding().is_some()
                            || s.action
                                .bindings()
                                .any(|(_, b)| matches!(b, TextBinding::StepOutput { .. }))
                    })
            })
        {
            self.open_context_test(step_id, window, cx);
            return;
        }
        let _ = self.open_test_dialog(step_id, window, cx);
    }

    pub(super) fn open_test_dialog(
        &mut self,
        step_id: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Rc<HistoryPicker>> {
        if self.locked() || self.dialog_open || self.definition().steps.is_empty() {
            return None;
        }
        let definition = if let Some(id) = step_id {
            let step = self
                .definition()
                .steps
                .iter()
                .find(|step| step.id == id && step.enabled)?;
            WorkflowDefinition {
                version: self.definition().version,
                steps: vec![step.clone()],
                variables: self.definition().variables.clone(),
                result: Default::default(),
            }
        } else {
            self.definition().clone()
        };
        let override_labels: Vec<String> = step_id
            .and_then(|_| definition.steps.first())
            .map(|step| {
                step.action
                    .bindings()
                    .filter_map(|(field, binding)| {
                        let TextBinding::Step { step_id: producer } = binding else {
                            return None;
                        };
                        let field = match field {
                            "message" => "通知消息",
                            "other" => "第二份文本",
                            _ => "文本",
                        };
                        Some(
                            self.definition()
                                .steps
                                .iter()
                                .find(|step| step.id == *producer)
                                .map_or_else(
                                    || format!("{field}（代替缺失的上一步结果）"),
                                    |step| {
                                        format!("{field}（代替「{}」的结果）", display_name(step))
                                    },
                                ),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let override_label = override_labels.first().cloned();
        if override_label.is_none()
            && let Err(error) = definition.compile()
        {
            self.operation_error = Some(error_message(self.definition(), error));
            cx.notify();
            return None;
        }
        let needs_input = definition
            .steps
            .iter()
            .filter(|step| step.enabled)
            .any(|step| {
                step.action.bindings().any(|(_, binding)| {
                    matches!(
                        binding,
                        TextBinding::Input
                            | TextBinding::Context {
                                field: nxtools_extensions::workflow::ContextField::ClipboardText
                            }
                    )
                }) || matches!(
                    step.action,
                    WorkflowAction::GetText {
                        source: WorkflowTextSource::InputHistory
                    }
                )
            });
        let needs_text = needs_input || !override_labels.is_empty();
        let primary_override = !needs_input && !override_labels.is_empty();
        let needs_source = definition
            .steps
            .iter()
            .filter(|step| step.enabled)
            .any(|step| matches!(&step.action, WorkflowAction::DerivedHistory { .. }));
        let reads_native = definition.steps.iter().any(|step| {
            step.enabled
                && matches!(
                    step.action,
                    WorkflowAction::GetText {
                        source: WorkflowTextSource::CurrentClipboard
                            | WorkflowTextSource::ForegroundSelection
                    }
                )
        });
        let title = if let Some(step) = step_id.and_then(|_| definition.steps.first()) {
            format!("测试单步 · {}", display_name(step))
        } else {
            "测试流程".into()
        };
        let revision = self.authoring_revision();
        let history = HistoryPicker::new(window, cx);
        let form_history = history.clone();
        let dismiss_history = history.clone();
        self.open_dialog_with_close(window, cx, move |view, window, cx| {
            let text = textarea(String::new(), window, cx);
            let extra_overrides = Rc::new(override_labels.iter().skip(usize::from(primary_override))
                .map(|label| (label.clone(), textarea(String::new(), window, cx))).collect::<Vec<_>>());
            let use_history = Rc::new(Cell::new(needs_source));
            let custom_override = Rc::new(Cell::new(override_label.is_some()));
            let empty = Rc::new(Cell::new(false));
            let error = Rc::new(RefCell::new(None::<String>));
            let definition = Rc::new(definition);
            if needs_source {
                form_history.load_initial(view.clone(), revision, window, cx);
            }
            move |dialog: Dialog, window: &mut Window, cx: &mut App| {
                let selecting = use_history.get();
                let custom = needs_text && (!selecting || custom_override.get());
                let mut form = Form::new();
                if needs_text && !needs_source {
                    let use_history = use_history.clone();
                    let picker = form_history.clone();
                    let view = view.clone();
                    form = form.child(Field::new().child(
                        Checkbox::new("workflow-test-use-history").label("从剪贴板历史选择输入")
                            .checked(selecting).on_change(move |checked, window, cx| {
                                use_history.set(*checked);
                                if *checked { picker.load_initial(view.clone(), revision, window, cx); }
                                window.refresh();
                            }),
                    ));
                }
                if selecting {
                    form = form_history.fields(form, view.clone(), revision, needs_source, cx);
                    if needs_text {
                        let override_flag = custom_override.clone();
                        form = form.child(Field::new().child(
                            Checkbox::new("workflow-test-override").label("使用自定义测试文本，保留选中的源记录")
                                .checked(custom_override.get()).on_change(move |checked, window, _| {
                                    override_flag.set(*checked);
                                    window.refresh();
                                }),
                        ));
                    }
                }
                if custom {
                    let empty_checkbox = empty.clone();
                    form = form.child(Field::new().label(if primary_override { override_label.clone().unwrap_or_default() } else { "自定义测试文本".into() })
                        .required(true).child(div().id("workflow-test-input").debug_selector(|| "workflow-test-input".into())
                            .child(Textarea::new(&text).h(px(92.)))))
                        .child(Field::new().child(Checkbox::new("workflow-trial-empty")
                            .label("明确使用空文本").checked(empty_checkbox.get())
                            .on_change(move |checked, window, _| { empty_checkbox.set(*checked); window.refresh(); })));
                }
                for (index, (label, value)) in extra_overrides.iter().enumerate() {
                    form = form.child(Field::new().label(label.clone()).description("明确填写此引用的测试值；留空表示空文本。")
                        .child(div().debug_selector(move || format!("workflow-test-override-{index}"))
                            .child(Textarea::new(value).h(px(62.)))));
                }
                let description = if reads_native {
                    "此流程含原生获取文本步骤，会按节点选择读取系统剪贴板或外部窗口的选中文本。"
                } else if step_id.is_some() {
                    "只执行选定的步骤，不运行前面的步骤，也不修改草稿。"
                } else if needs_source {
                    "保存为历史记录需要一条活动的文本源记录。测试不会读取系统剪贴板。"
                } else {
                    "可用自定义文本或历史记录试运行，不读取系统剪贴板。"
                };
                let extra_overrides = extra_overrides.clone();
                let result_error = error.borrow().clone();
                let error = error.clone();
                let picker = form_history.clone();
                let view = view.clone();
                let definition = definition.clone();
                let text = text.clone();
                let empty = empty.clone();
                dialog.title(title.clone())
                    .child(scroll_body("workflow-test-body", window)
                        .child(div().mb_2().child(description))
                        .child(div().mb_3().child("复制、保存历史记录和通知会实际执行。停止不会撤回已完成的操作。"))
                        .child(form))
                    .footer(div().flex().flex_col().flex_shrink_0()
                        .children(result_error.map(|error| Alert::error("workflow-trial-error", error).small()))
                        .child(actions("workflow-test-start", "开始测试", "workflow-test-cancel", "取消")))
                    .on_ok(move |_, window, cx| {
                        let selected = selecting.then(|| picker.selected(cx)).flatten();
                        let custom = custom.then(|| text.read(cx).value().to_string());
                        let mut overrides: Vec<_> = extra_overrides.iter().map(|(_, value)| value.read(cx).value().to_string()).collect();
                        if primary_override {
                            let value = custom.clone().or_else(|| selected.as_ref().map(|item| item.text.to_string())).unwrap_or_default();
                            overrides.insert(0, value);
                        }
                        let result = test_request(&definition, selected, custom, needs_text, selecting, &overrides, empty.get(), revision);
                        match result {
                            Ok(request) => view.update(cx, |editor, cx| editor.request_run(request, cx)).unwrap_or(false),
                            Err(message) => { *error.borrow_mut() = Some(message); window.refresh(); false },
                        }
                    })
            }
        }, move || dismiss_history.retire());
        Some(history)
    }

    pub(super) fn request_run(
        &mut self,
        request: EditorRunRequest,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.locked() || self.authoring_revision() != request.revision {
            return false;
        }
        let definition = request.definition.clone();
        let states = definition
            .steps
            .iter()
            .map(|step| (step.id, StepState::Pending))
            .collect();
        self.trial = Some(Trial {
            definition,
            revision: request.revision,
            active: true,
            stop_requested: false,
            cancel: None,
            failure: None,
            candidate_feedback: None,
            states,
            result: None,
        });
        self.trial_panel_open = true;
        self.operation_error = None;
        cx.emit(EditorEvent::Run(request));
        cx.notify();
        true
    }

    pub(in super::super) fn update_step(&mut self, progress: StepProgress, cx: &mut Context<Self>) {
        if let Some(trial) = self.trial.as_mut().filter(|trial| trial.active)
            && let Some(state) = trial.states.get_mut(&progress.step_id)
        {
            *state = progress.state;
            cx.notify();
        }
    }

    pub(in super::super) fn finish_run(
        &mut self,
        result: WorkflowRunResult,
        cx: &mut Context<Self>,
    ) {
        if let Some(trial) = self.trial.as_mut().filter(|trial| trial.active) {
            trial.active = false;
            trial.cancel = None;
            trial.states.clone_from(&result.steps);
            trial.result = Some(result);
            self.trial_panel_open = true;
            cx.notify();
            self.resume_close(cx);
        }
    }

    pub(in super::super) fn accepts_candidate(
        &self,
        item: &nxtools_extensions::ProviderItem,
        revision: u64,
    ) -> bool {
        !self.locked() && self.authoring_revision() == revision && self.trial.as_ref().is_some_and(|trial|
            trial.revision == revision && trial.result.as_ref().is_some_and(|result|
                matches!(&result.outcome, Some(WorkflowOutcome::Candidates(items)) if items.contains(item))))
    }

    pub(in super::super) fn request_candidate_action(
        &mut self,
        item: nxtools_extensions::ProviderItem,
        revision: u64,
        action: WorkflowAction,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_candidate(&item, revision) {
            return;
        }
        self.request_run(
            EditorRunRequest {
                definition: WorkflowDefinition {
                    steps: vec![nxtools_extensions::workflow::WorkflowStep {
                        id: Uuid::new_v4(),
                        name: format!("候选动作 · {}", item.title),
                        comment: String::new(),
                        enabled: true,
                        post_delay_ms: 0,
                        action,
                        outputs: Vec::new(),
                        failure_policy: Default::default(),
                    }],
                    ..Default::default()
                },
                input: WorkflowInput::from_host(
                    WorkflowRole::ToolsAction,
                    &serde_json::json!({"input":""}),
                )
                .expect("finite manual sample"),
                revision,
            },
            cx,
        );
    }

    pub(in super::super) fn begin_candidate_query(
        &mut self,
        item: &nxtools_extensions::ProviderItem,
        revision: u64,
        cancel: watch::Sender<bool>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.accepts_candidate(item, revision) {
            return false;
        }
        let trial = self.trial.as_mut().expect("current candidate result");
        trial.active = true;
        trial.stop_requested = false;
        trial.cancel = Some(cancel);
        self.trial_panel_open = true;
        trial.candidate_feedback = Some("正在显式更新速启查询".into());
        cx.notify();
        true
    }

    pub(in super::super) fn finish_candidate_query(
        &mut self,
        revision: u64,
        success: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(trial) = self
            .trial
            .as_mut()
            .filter(|trial| trial.active && trial.revision == revision)
        {
            trial.active = false;
            trial.cancel = None;
            trial.candidate_feedback = Some(
                if success {
                    "选中动作 · 速启查询已更新"
                } else if trial.stop_requested {
                    "选中动作 · 已停止，未更新查询"
                } else {
                    "选中动作 · 速启窗口不可用，未更新查询"
                }
                .into(),
            );
            self.trial_panel_open = true;
            cx.notify();
            self.resume_close(cx);
        }
    }

    pub(super) fn render_trial(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let trial = self.trial.as_ref()?;
        let title = if trial.active {
            if trial.stop_requested {
                "正在停止；等待已开始的操作返回"
            } else if trial.cancel.is_none() {
                "等待开始"
            } else {
                "正在测试"
            }
        } else if trial.failure.is_some() {
            "测试未开始"
        } else {
            match trial.result.as_ref().map(|result| result.status) {
                Some(WorkflowRunStatus::Completed) => "测试完成",
                Some(WorkflowRunStatus::CompletedWithFailures) => "测试完成但含失败",
                Some(WorkflowRunStatus::Failed) => "测试失败",
                Some(WorkflowRunStatus::Cancelled) => "测试已停止",
                None => "测试已结束",
            }
        };
        let finished = trial
            .states
            .values()
            .filter(|state| {
                matches!(
                    state,
                    StepState::Completed
                        | StepState::Skipped
                        | StepState::Failed
                        | StepState::Cancelled
                )
            })
            .count();
        let stale = if trial.revision == self.authoring_revision() {
            ""
        } else {
            " · 来自较早的草稿"
        };
        let muted = cx.theme().muted_foreground;
        let mut details = div()
            .id("workflow-results-details")
            .flex()
            .flex_col()
            .gap_2();
        if let Some(error) = &trial.failure {
            details =
                details.child(Alert::error("workflow-result-rejected", error.clone()).small());
        }
        if let Some(feedback) = &trial.candidate_feedback {
            details = details.child(div().child(feedback.clone()));
        }
        if let Some(result) = &trial.result {
            if let Some(error) = result.error {
                details = details.child(
                    Alert::error(
                        "workflow-result-error",
                        error_message(&trial.definition, error),
                    )
                    .small(),
                );
            }
            for failure in &result.failures {
                details = details.child(div().child(error_message(&trial.definition, *failure)));
            }
            if let Some(outcome) = &result.outcome {
                match outcome {
                    WorkflowOutcome::Action => {
                        details = details.child("业务结果 · 动作／事件完成（见实际回执）")
                    }
                    WorkflowOutcome::NotHandled => {
                        details = details.child("业务结果 · 未处理，解析链继续")
                    }
                    WorkflowOutcome::Resolved(request) => {
                        details = details.child(div().child(format!("解析结果 · {}", request.url)));
                        if let Some(name) = &request.file_name {
                            details = details.child(div().child(format!("文件名 · {name}")));
                        }
                        details = details.child(div().child(format!(
                                "请求上下文 · {}；有效时长 · {}",
                                request.context.as_ref().map_or("继承".into(), |c| format!(
                                    "整体替换（{} 个请求头）",
                                    c.headers.len()
                                )),
                                request
                                    .valid_for_ms
                                    .map_or("未指定".into(), |n| format!("{n} 毫秒"))
                            )));
                    }
                    WorkflowOutcome::Candidates(items) => {
                        details = details.child("业务结果 · 候选已计算；仅显式激活会执行选中动作");
                        for (index, item) in items.iter().enumerate() {
                            let item = item.clone();
                            let revision = trial.revision;
                            let label = format!(
                                "{} · {} · {}",
                                item.title,
                                item.subtitle,
                                candidate_action_label(&item.action)
                            );
                            details = details.child(
                                div().child(label).child(
                                    gpui_kit::component::button::Button::new((
                                        "workflow-candidate-activate",
                                        index,
                                    ))
                                    .label("显式激活动作")
                                    .outline()
                                    .with_size(gpui_kit::component::Size::Medium)
                                    .disabled(trial.active || revision != self.authoring_revision())
                                    .on_click(cx.listener(
                                        move |editor, _, _, cx| {
                                            if !editor.locked()
                                                && editor.authoring_revision() == revision
                                            {
                                                let item = item.clone();
                                                cx.emit(EditorEvent::ActivateCandidate {
                                                    item,
                                                    revision,
                                                });
                                            }
                                        },
                                    )),
                                ),
                            );
                        }
                    }
                }
            }
            for variable in &trial.definition.variables {
                if let Some(value) = result.variables.get(&variable.id) {
                    details = details.child(div().min_w_0().whitespace_normal().child(format!(
                        "变量「{}」 · {}：{}",
                        variable.name,
                        super::variables::type_label(value.value_type()),
                        super::variables::value_summary(value)
                    )));
                }
            }
            for (index, step) in trial.definition.steps.iter().enumerate() {
                let Some(&state) = trial.states.get(&step.id) else {
                    continue;
                };
                let heading = format!(
                    "{} · {} · {}",
                    index + 1,
                    display_name(step),
                    step_state_label(state)
                );
                let output = result.outputs.get(&step.id);
                let receipt = result
                    .receipts
                    .iter()
                    .find(|receipt| receipt.step_id == step.id)
                    .map(|entry| match entry.receipt {
                        WorkflowReceipt::Applied => "操作已实际完成".into(),
                        WorkflowReceipt::Accepted => {
                            "命令已受理（不代表任务已达到目标状态）".into()
                        }
                        WorkflowReceipt::Committed { item_id } => {
                            format!("已保存到历史记录 #{item_id}")
                        }
                        WorkflowReceipt::NoChange => "文本未变化，未新增历史记录".into(),
                    });
                details = details.child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_color(muted).child(heading))
                        .children(receipt.map(|text| div().child(text)))
                        .children(output.map(|text| {
                            div()
                                .w_full()
                                .whitespace_normal()
                                .child(if text.is_empty() {
                                    "（空文本）".to_owned()
                                } else {
                                    text.clone()
                                })
                        })),
                );
                if let Some(fields) = result.field_outputs.get(&step.id) {
                    for (output, value) in fields {
                        details = details.child(div().whitespace_normal().child(format!(
                            "{} · {}：{}",
                            super::expansion_parameters::output_label(*output),
                            super::variables::type_label(value.value_type()),
                            trial_field_value_summary(step.id, *output, value, result)
                        )));
                    }
                }
            }
        }
        Some(
            div()
                .id("workflow-results")
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap_1()
                .px_2()
                .py_1()
                .text_sm()
                .child(div().font_semibold().child(format!(
                    "{title} · {finished}/{}{stale}",
                    trial.states.len()
                )))
                .child(details)
                .into_any_element(),
        )
    }
}

pub(super) fn trial_field_value_summary(
    step_id: Uuid,
    output: WorkflowOutput,
    value: &WorkflowValue,
    result: &WorkflowRunResult,
) -> String {
    if output == WorkflowOutput::ErrorMessage
        && matches!(value, WorkflowValue::Text(text) if !text.is_empty())
    {
        let step_error = result
            .failures
            .iter()
            .rev()
            .find(|failure| failure.step_id == Some(step_id))
            .or_else(|| {
                result
                    .error
                    .as_ref()
                    .filter(|error| error.step_id == Some(step_id))
            });
        if let Some(error) = step_error {
            return super::error_code_message(error.code).to_string();
        }
    }
    super::variables::value_summary(value)
}

pub(super) fn step_state_label(state: StepState) -> &'static str {
    match state {
        StepState::Pending => "未执行",
        StepState::Running => "执行中",
        StepState::CleanupPending => "等待实际完成回执",
        StepState::Completed => "已完成",
        StepState::Skipped => "已跳过",
        StepState::Failed => "失败",
        StepState::Cancelled => "已停止",
    }
}

#[allow(clippy::too_many_arguments)]
fn test_request(
    definition: &WorkflowDefinition,
    selected: Option<HistoryChoice>,
    custom: Option<String>,
    needs_text: bool,
    selecting: bool,
    overrides: &[String],
    accept_empty: bool,
    revision: u64,
) -> Result<EditorRunRequest, String> {
    if selecting && selected.is_none() {
        return Err(
            "请从剪贴板历史中选择一条活动的文本记录。没有记录时，请先在剪贴板中保留一条文本。"
                .into(),
        );
    }
    let source_item_id = selected.as_ref().map(|item| item.item_id);
    let text = if !needs_text {
        String::new()
    } else if let Some(text) = custom {
        if text.is_empty() && !accept_empty {
            return Err("请输入测试文本，或明确选择使用空文本。".into());
        }
        text
    } else if let Some(item) = selected {
        item.text.to_string()
    } else {
        return Err("请选择历史文本或输入自定义测试文本。".into());
    };
    if text.len() > MAX_TEXT_BYTES {
        return Err(format!("测试文本：最多允许 {MAX_TEXT_BYTES} 字节。"));
    }
    let mut definition = definition.clone();
    if let Some(step) = definition.steps.first_mut() {
        let mut values = overrides.iter();
        for binding in step.action.bindings_mut() {
            if matches!(binding, TextBinding::Step { .. }) {
                let value = values.next().ok_or("请为每个引用的步骤提供测试值。")?;
                *binding = TextBinding::Literal {
                    value: value.clone(),
                };
            }
        }
    }
    let input = if let Some(item_id) = source_item_id {
        WorkflowInput::from_host(
            WorkflowRole::ClipboardAction,
            &serde_json::json!({"selection":{"item_id":item_id,"kind":"text","text":text}}),
        )
        .map_err(|error| error_message(&definition, error))?
    } else {
        WorkflowInput::legacy(&text, None)
    };
    definition
        .compile()
        .map_err(|error| error_message(&definition, error))?;
    Ok(EditorRunRequest {
        definition,
        input,
        revision,
    })
}

fn candidate_action_label(action: &nxtools_extensions::ExtensionEffect) -> String {
    use nxtools_extensions::ExtensionEffect;
    match action {
        ExtensionEffect::Open { target } => format!("打开 · {target}"),
        ExtensionEffect::Copy { text } => format!("复制 · {text}"),
        ExtensionEffect::Program {
            executable,
            arguments,
            working_directory,
        } => format!(
            "运行程序 · {executable} · 参数：{} · 工作目录：{working_directory}",
            arguments.join("；")
        ),
        ExtensionEffect::Query { text } => format!("更新查询 · {text}"),
        ExtensionEffect::Invoke { action_id } => format!("调用 · {action_id}"),
    }
}

#[cfg(test)]
mod expansion_tests {
    use super::super::catalog::{Catalog as _, Kind};
    use super::*;
    #[test]
    fn workflow_single_step_preserves_independent_producer_overrides() {
        let mut step = Kind::Concat.fresh();
        step.action = WorkflowAction::Concat {
            text: TextBinding::Step {
                step_id: Uuid::new_v4(),
            },
            other: TextBinding::Step {
                step_id: Uuid::new_v4(),
            },
            separator: " / ".into(),
        };
        let definition = WorkflowDefinition {
            steps: vec![step],
            ..Default::default()
        };
        let request = test_request(
            &definition,
            None,
            Some("input".into()),
            true,
            false,
            &["first".into(), "second".into()],
            false,
            1,
        )
        .expect("explicit producer overrides");
        let bindings: Vec<_> = request.definition.steps[0]
            .action
            .bindings()
            .map(|(_, binding)| binding.clone())
            .collect();
        assert_eq!(
            bindings,
            [
                TextBinding::Literal {
                    value: "first".into()
                },
                TextBinding::Literal {
                    value: "second".into()
                }
            ]
        );
        assert!(matches!(
            definition.steps[0]
                .action
                .binding()
                .expect("saved binding")
                .1,
            TextBinding::Step { .. }
        ));
    }
}
