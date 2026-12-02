use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui_kit::component::{
    IndexPath, Sizable as _, WindowExt as _,
    alert::Alert,
    button::ButtonVariants as _,
    checkbox::Checkbox,
    dialog::{Dialog, DialogAction, DialogClose, DialogFooter},
    form::{Field, Form},
    input::{Input, InputState, Textarea, TextareaState},
    select::{Select, SelectEvent, SelectState},
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity,
    Window, div, px,
};
use nxtools_extensions::workflow::{
    ContextField, FailurePolicy, MAX_STEPS, NotificationLevel, TextBinding, WorkflowAction,
    WorkflowDraft, WorkflowOutput, WorkflowRole, WorkflowStep, WorkflowValue, WorkflowValueType,
    WorkflowVariable, context_schema,
};
use uuid::Uuid;

use super::{
    EditorEvent, WorkflowEditor, button,
    catalog::{Catalog as _, Kind},
    error_message,
    expansion_parameters::{ExpansionFields, OutputFields},
    input,
    procedure::display_name,
};

pub(super) fn observe_inline<T: 'static>(
    entity: &Entity<T>,
    subs: &mut Vec<Subscription>,
    cx: &mut Context<WorkflowEditor>,
) {
    subs.push(cx.observe(entity, |this, _, cx| this.schedule_inline_step_apply(cx)));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Input,
    Literal,
    Step(Uuid),
    Variable(Uuid),
    Context(ContextField),
    Output(Uuid, WorkflowOutput),
    NewVariable,
}

type Choices = Entity<SelectState<Vec<gpui_kit::SharedString>>>;

pub(super) struct BindingForm {
    select: Choices,
    literal: Entity<TextareaState>,
    sources: Vec<Source>,
    _selection_changed: Subscription,
    new_name: Entity<InputState>,
    new_id: Uuid,
}

impl BindingForm {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new_for(
        binding: &TextBinding,
        earlier: &[(Uuid, String)],
        variables: &[WorkflowVariable],
        role: WorkflowRole,
        steps: &[WorkflowStep],
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let current = match binding {
            TextBinding::Input => Source::Input,
            TextBinding::Literal { .. } => Source::Literal,
            TextBinding::Step { step_id } => Source::Step(*step_id),
            TextBinding::Variable { variable_id } => Source::Variable(*variable_id),
            TextBinding::Context { field } => Source::Context(*field),
            TextBinding::StepOutput { step_id, output } => Source::Output(*step_id, *output),
        };
        let has_primary_input = !matches!(
            role,
            WorkflowRole::ClipboardCommitted
                | WorkflowRole::DownloadAction
                | WorkflowRole::DownloadCreated
                | WorkflowRole::DownloadCompleted
                | WorkflowRole::DownloadFailed
        );
        let mut sources = vec![Source::Literal];
        let mut labels: Vec<gpui_kit::SharedString> = vec!["固定文本（直接输入）".into()];
        if has_primary_input || current == Source::Input {
            sources.push(Source::Input);
            labels.push(if has_primary_input {
                "入口主文本".into()
            } else {
                "入口主文本（当前入口为空）".into()
            });
        }
        for schema in context_schema(role)
            .into_iter()
            .filter(|s| s.value_type == WorkflowValueType::Text)
        {
            sources.push(Source::Context(schema.field));
            labels.push(
                format!(
                    "本次上下文 · {}{}",
                    schema.label,
                    if schema.optional { "（可选）" } else { "" }
                )
                .into(),
            );
        }
        for variable in variables
            .iter()
            .filter(|variable| variable.default.value_type() == WorkflowValueType::Text)
        {
            sources.push(Source::Variable(variable.id));
            labels.push(format!("变量 · {}", variable.name).into());
        }
        for (id, label) in earlier {
            sources.push(Source::Step(*id));
            labels.push(label.clone().into());
        }
        for step in steps.iter().filter(|s| s.enabled) {
            let listed_as_step = earlier.iter().any(|(id, _)| *id == step.id);
            for schema in step
                .action
                .output_schema()
                .into_iter()
                .filter(|s| s.value_type == WorkflowValueType::Text)
            {
                // Avoid duplicating the same upstream step as both "第 N 步" and "步骤「X」· 内容".
                if listed_as_step
                    && schema.output == WorkflowOutput::Content
                    && current != Source::Output(step.id, schema.output)
                {
                    continue;
                }
                sources.push(Source::Output(step.id, schema.output));
                labels.push(
                    format!(
                        "步骤「{}」 · {}{}",
                        step.name,
                        schema.label,
                        if schema.optional { "（可选）" } else { "" }
                    )
                    .into(),
                );
            }
        }
        sources.push(Source::NewVariable);
        labels.push("＋ 新建文本变量并绑定…".into());
        if !sources.contains(&current) {
            sources.push(current);
            labels.push("原引用不可用（请选择来源）".into());
        }
        let index = sources
            .iter()
            .position(|source| *source == current)
            .unwrap_or(0);
        let select = cx
            .new(|cx| SelectState::new(labels, Some(IndexPath::default().row(index)), window, cx));
        let selection_changed = window.subscribe(
            &select,
            cx,
            |_, _: &SelectEvent<Vec<gpui_kit::SharedString>>, window, _| window.refresh(),
        );
        let literal_value = match binding {
            TextBinding::Literal { value } => value.clone(),
            _ => String::new(),
        };
        Self {
            select,
            literal: textarea(literal_value, window, cx),
            sources,
            _selection_changed: selection_changed,
            new_name: input(String::new(), window, cx),
            new_id: Uuid::new_v4(),
        }
    }

    fn source(&self, cx: &App) -> Source {
        self.select
            .read(cx)
            .selected_index(cx)
            .and_then(|index| self.sources.get(index.row))
            .copied()
            .unwrap_or(Source::Input)
    }

    pub(super) fn value(&self, cx: &App) -> TextBinding {
        match self.source(cx) {
            Source::Input => TextBinding::Input,
            Source::Literal => TextBinding::Literal {
                value: self.literal.read(cx).value().to_string(),
            },
            Source::Step(step_id) => TextBinding::Step { step_id },
            Source::Variable(variable_id) => TextBinding::Variable { variable_id },
            Source::Context(field) => TextBinding::Context { field },
            Source::Output(step_id, output) => TextBinding::StepOutput { step_id, output },
            Source::NewVariable => TextBinding::Variable {
                variable_id: self.new_id,
            },
        }
    }

    pub(super) fn has_pending_new_variable(&self, cx: &App) -> bool {
        self.source(cx) == Source::NewVariable
    }

    pub(super) fn observe(&self, subs: &mut Vec<Subscription>, cx: &mut Context<WorkflowEditor>) {
        observe_inline(&self.select, subs, cx);
        observe_inline(&self.literal, subs, cx);
        observe_inline(&self.new_name, subs, cx);
    }

    pub(super) fn created(&self, cx: &App) -> Option<WorkflowVariable> {
        (self.source(cx) == Source::NewVariable).then(|| WorkflowVariable {
            id: self.new_id,
            name: self.new_name.read(cx).value().trim().into(),
            default: WorkflowValue::Text(self.literal.read(cx).value().to_string()),
        })
    }

    pub(super) fn add_fields(&self, form: Form, label: &'static str, cx: &App) -> Form {
        let source = self.source(cx);
        let select_state = self.select.clone();
        let selector_row = if source == Source::Literal {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .child(Select::new(&self.select))
                .child(Textarea::new(&self.literal).h(px(72.)))
        } else {
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_1()
                .child(div().flex_1().min_w_0().child(Select::new(&self.select)))
                .child(
                    gpui_kit::component::button::Button::new(format!(
                        "workflow-binding-to-literal-{}",
                        self.new_id
                    ))
                    .label("手动")
                    .tooltip("切换为直接输入固定文本")
                    .ghost()
                    .with_size(gpui_kit::component::Size::Small)
                    .on_click(move |_, window, cx| {
                        select_state.update(cx, |state, cx| {
                            state.set_selected_index(Some(IndexPath::default().row(0)), window, cx);
                        });
                        window.refresh();
                    }),
                )
        };
        let form = form.child(Field::new().label(label).child(selector_row));
        if source == Source::NewVariable {
            form.child(
                Field::new()
                    .label("新变量名称")
                    .child(Input::new(&self.new_name)),
            )
            .child(
                Field::new()
                    .label("默认文本")
                    .child(Textarea::new(&self.literal).h(px(64.))),
            )
        } else {
            form
        }
    }
}

enum Extra {
    None,
    Replace {
        find: Entity<TextareaState>,
        replacement: Entity<TextareaState>,
    },
    Notify {
        title: Entity<InputState>,
        level: Choices,
    },
    Delay {
        duration: Entity<InputState>,
    },
}

pub(super) struct Parameters {
    pub(super) step: WorkflowStep,
    name: Entity<InputState>,
    comment: Entity<TextareaState>,
    disabled: Rc<Cell<bool>>,
    post_delay: Entity<InputState>,
    binding: Option<BindingForm>,
    extra: Extra,
    expansion: ExpansionFields,
    outputs: OutputFields,
    host: super::host_parameters::HostFields,
    failure: Choices,
    advanced_open: Rc<Cell<bool>>,
}

pub(super) struct InlineStep {
    pub(super) step_id: Uuid,
    pub(super) index: usize,
    pub(super) revision: u64,
    pub(super) params: Rc<Parameters>,
    pub(super) error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Parameters {
    #[cfg(test)]
    fn new(
        step: WorkflowStep,
        earlier: &[(Uuid, String)],
        variables: &[WorkflowVariable],
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        Self::new_for(
            step,
            earlier,
            variables,
            WorkflowRole::ClipboardAction,
            &[],
            window,
            cx,
        )
    }

    fn new_for(
        step: WorkflowStep,
        earlier: &[(Uuid, String)],
        variables: &[WorkflowVariable],
        role: WorkflowRole,
        steps: &[WorkflowStep],
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let binding = step.action.binding().map(|(_, value)| {
            BindingForm::new_for(value, earlier, variables, role, steps, window, cx)
        });
        let extra = match &step.action {
            WorkflowAction::Replace { find, replace, .. } => Extra::Replace {
                find: textarea(find.clone(), window, cx),
                replacement: textarea(replace.clone(), window, cx),
            },
            WorkflowAction::Notify { title, level, .. } => {
                let index = match level {
                    NotificationLevel::Info => 0,
                    NotificationLevel::Success => 1,
                    NotificationLevel::Error => 2,
                };
                let level = cx.new(|cx| {
                    SelectState::new(
                        vec!["信息".into(), "成功".into(), "错误".into()],
                        Some(IndexPath::default().row(index)),
                        window,
                        cx,
                    )
                });
                Extra::Notify {
                    title: input(title.clone(), window, cx),
                    level,
                }
            }
            WorkflowAction::Delay { milliseconds } => Extra::Delay {
                duration: input(milliseconds.to_string(), window, cx),
            },
            _ => Extra::None,
        };
        let advanced_open = !step.comment.trim().is_empty()
            || step.failure_policy == FailurePolicy::Continue
            || (!step.name.is_empty() && step.name != step.action.kind().label());
        Self {
            name: input(step.name.clone(), window, cx),
            comment: textarea(step.comment.clone(), window, cx),
            disabled: Rc::new(Cell::new(!step.enabled)),
            post_delay: input(step.post_delay_ms.to_string(), window, cx),
            expansion: ExpansionFields::new(
                &step.action,
                earlier,
                variables,
                role,
                steps,
                window,
                cx,
            ),
            outputs: OutputFields::new(&step.action, &step.outputs, variables, window, cx),
            host: super::host_parameters::HostFields::new(
                &step.action,
                variables,
                role,
                steps,
                window,
                cx,
            ),
            failure: super::variables::choices(
                vec!["失败时停止".into(), "记录失败并继续".into()],
                usize::from(step.failure_policy == FailurePolicy::Continue),
                window,
                cx,
            ),
            advanced_open: Rc::new(Cell::new(advanced_open)),
            step,
            binding,
            extra,
        }
    }

    pub(super) fn has_pending_new_variable(&self, cx: &App) -> bool {
        self.binding
            .as_ref()
            .is_some_and(|b| b.has_pending_new_variable(cx))
            || self.expansion.has_pending_new_variable(cx)
            || self.host.has_pending_new_variable(cx)
            || self.outputs.has_pending_new_variable(cx)
    }

    fn observe(&self, cx: &mut Context<WorkflowEditor>) -> Vec<Subscription> {
        let mut subs = Vec::new();
        observe_inline(&self.name, &mut subs, cx);
        observe_inline(&self.comment, &mut subs, cx);
        observe_inline(&self.post_delay, &mut subs, cx);
        observe_inline(&self.failure, &mut subs, cx);
        if let Some(binding) = &self.binding {
            binding.observe(&mut subs, cx);
        }
        match &self.extra {
            Extra::None => {}
            Extra::Replace { find, replacement } => {
                observe_inline(find, &mut subs, cx);
                observe_inline(replacement, &mut subs, cx);
            }
            Extra::Notify { title, level } => {
                observe_inline(title, &mut subs, cx);
                observe_inline(level, &mut subs, cx);
            }
            Extra::Delay { duration } => {
                observe_inline(duration, &mut subs, cx);
            }
        }
        self.expansion.observe(&mut subs, cx);
        self.outputs.observe(&mut subs, cx);
        self.host.observe(&mut subs, cx);
        subs
    }

    fn created_variables(&self, cx: &App) -> Vec<WorkflowVariable> {
        let mut variables = self
            .binding
            .iter()
            .filter_map(|b| b.created(cx))
            .collect::<Vec<_>>();
        variables.extend(self.host.created(cx));
        variables.extend(self.expansion.created(cx));
        variables.extend(self.outputs.created(cx));
        variables
    }

    pub(super) fn form(&self, cx: &App) -> Form {
        self.form_with_toggle(None, false, cx)
    }

    pub(super) fn form_for_inline(&self, editor: WeakEntity<WorkflowEditor>, cx: &App) -> Form {
        self.form_with_toggle(Some(editor), true, cx)
    }

    fn form_with_toggle(
        &self,
        editor: Option<WeakEntity<WorkflowEditor>>,
        include_footer_controls: bool,
        cx: &App,
    ) -> Form {
        let mut form = Form::new();
        match &self.extra {
            Extra::None => {}
            Extra::Replace { find, replacement } => {
                form = form
                    .child(
                        Field::new()
                            .label("查找文字")
                            .required(!self.disabled.get())
                            .child(Textarea::new(find).h(px(62.))),
                    )
                    .child(
                        Field::new()
                            .label("替换为")
                            .child(Textarea::new(replacement).h(px(62.))),
                    );
            }
            Extra::Notify { title, level } => {
                form = form
                    .child(Field::new().label("通知类型").child(Select::new(level)))
                    .child(Field::new().label("标题").child(Input::new(title)));
            }
            Extra::Delay { duration } => {
                form = form.child(
                    Field::new()
                        .label("等待时长（毫秒）")
                        .child(Input::new(duration)),
                );
            }
        }
        if let Some(binding) = &self.binding {
            form = binding.add_fields(
                form,
                if matches!(self.extra, Extra::Notify { .. }) {
                    "消息来源"
                } else {
                    "文本来源"
                },
                cx,
            );
        }
        form = self.expansion.fields(form, &self.step.action, cx);
        form = self.host.fields(form, cx);
        form = self.outputs.fields(form, self.step.id, editor.clone(), cx);

        let advanced_flag = self.advanced_open.clone();
        let advanced_shown = advanced_flag.get();
        let mut advanced_section = div().w_full().flex().flex_col().gap_2().child(
            gpui_kit::component::button::Button::new(format!(
                "workflow-step-advanced-toggle-{}",
                self.step.id
            ))
            .label(if advanced_shown {
                "▾ 收起高级与备注（名称 / 备注 / 失败策略）"
            } else {
                "▸ 高级与备注（名称 / 备注 / 失败策略）"
            })
            .ghost()
            .with_size(gpui_kit::component::Size::Small)
            .on_click(move |_, window, _| {
                advanced_flag.set(!advanced_flag.get());
                window.refresh();
            }),
        );
        if advanced_shown {
            let mut common = Form::new()
                .child(Field::new().label("步骤名称").child(Input::new(&self.name)))
                .child(
                    Field::new()
                        .label("步骤备注（显示在画布摘要中）")
                        .child(Textarea::new(&self.comment).h(px(58.))),
                )
                .child(
                    Field::new()
                        .label("失败策略")
                        .description("取消和停止总是中止；继续不会抹掉失败与实际回执。")
                        .child(
                            Select::new(&self.failure)
                                .disabled(self.step.action.kind().is_control()),
                        ),
                );
            if include_footer_controls {
                let disabled = self.disabled.clone();
                common = common
                    .child(
                        Field::new().child(
                            Checkbox::new("workflow-step-disabled")
                                .label("停用此步骤")
                                .checked(disabled.get())
                                .on_change(move |checked, window, cx| {
                                    disabled.set(*checked);
                                    if let Some(editor) = editor.clone() {
                                        window.defer(cx, move |_, cx| {
                                            let _ = editor.update(cx, |editor, cx| {
                                                editor.schedule_inline_step_apply(cx)
                                            });
                                        });
                                    }
                                    window.refresh();
                                }),
                        ),
                    )
                    .child(
                        Field::new()
                            .label("运行后延迟（毫秒）")
                            .child(Input::new(&self.post_delay)),
                    );
            }
            advanced_section = advanced_section.child(common);
        }
        form.child(Field::new().child(advanced_section))
    }

    #[cfg(test)]
    pub(super) fn set_delay_for_test(&self, value: &str, window: &mut Window, cx: &mut App) {
        if let Extra::Delay { duration } = &self.extra {
            duration.update(cx, |state, cx| {
                state.set_value(value.to_owned(), window, cx)
            });
        }
    }

    fn finish(&self, cx: &App) -> Result<WorkflowStep, String> {
        let mut step = self.step.clone();
        step.name = self.name.read(cx).value().trim().into();
        step.comment = self.comment.read(cx).value().to_string();
        step.enabled = !self.disabled.get();
        step.post_delay_ms = duration(&self.post_delay, "完成后等待", cx)?;
        step.failure_policy = if super::variables::selected(&self.failure, cx) == 1 {
            FailurePolicy::Continue
        } else {
            FailurePolicy::Stop
        };
        if let Some((target, binding)) = step.action.binding_mut().zip(self.binding.as_ref()) {
            *target = binding.value(cx);
        }
        match (&mut step.action, &self.extra) {
            (
                WorkflowAction::Replace { find, replace, .. },
                Extra::Replace {
                    find: find_input,
                    replacement,
                },
            ) => {
                *find = find_input.read(cx).value().to_string();
                *replace = replacement.read(cx).value().to_string();
            }
            (
                WorkflowAction::Notify { title, level, .. },
                Extra::Notify {
                    title: title_input,
                    level: select,
                },
            ) => {
                *title = title_input.read(cx).value().to_string();
                *level = match select.read(cx).selected_index(cx).map(|index| index.row) {
                    Some(1) => NotificationLevel::Success,
                    Some(2) => NotificationLevel::Error,
                    _ => NotificationLevel::Info,
                };
            }
            (WorkflowAction::Delay { milliseconds }, Extra::Delay { duration: field }) => {
                *milliseconds = duration(field, "等待时长", cx)?
            }
            _ => {}
        }
        self.expansion.finish(&mut step.action, cx)?;
        self.host.finish(&mut step.action, cx)?;
        step.outputs = self.outputs.value(cx);
        Ok(step)
    }
}

impl WorkflowEditor {
    pub(super) fn sync_inline_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let super::InspectorMode::Step(step_id) = self.inspector_mode else {
            self.inline_step = None;
            return;
        };
        if self.draft.selection().len() != 1 || self.draft.selection().first() != Some(&step_id) {
            if self.draft.selection().len() == 1 {
                self.inspector_mode = super::InspectorMode::Step(self.draft.selection()[0]);
            } else {
                self.inline_step = None;
                return;
            }
        }
        let super::InspectorMode::Step(step_id) = self.inspector_mode else {
            self.inline_step = None;
            return;
        };
        let Some((index, step)) = self
            .definition()
            .steps
            .iter()
            .enumerate()
            .find(|(_, step)| step.id == step_id)
            .map(|(index, step)| (index, step.clone()))
        else {
            self.inspector_mode = super::InspectorMode::Entry;
            self.inline_step = None;
            return;
        };
        let revision = self.authoring_revision();
        let up_to_date = self.inline_step.as_ref().is_some_and(|inline| {
            inline.step_id == step_id && inline.index == index && inline.revision == revision
        });
        if up_to_date {
            return;
        }
        let steps = &self.definition().steps;
        let earlier: Vec<_> = steps
            .iter()
            .take(index)
            .enumerate()
            .filter(|(_, step)| step.enabled && step.action.yields_text())
            .map(|(index, step)| {
                (
                    step.id,
                    format!("第 {} 步 · {}", index + 1, display_name(step)),
                )
            })
            .collect();
        let earlier_steps = steps.iter().take(index).cloned().collect::<Vec<_>>();
        let variables = self.definition().variables.clone();
        let role = self.role();
        let params = Rc::new(Parameters::new_for(
            step,
            &earlier,
            &variables,
            role,
            &earlier_steps,
            window,
            cx,
        ));
        let subscriptions = params.observe(cx);
        self.inline_step = Some(InlineStep {
            step_id,
            index,
            revision,
            params,
            error: None,
            _subscriptions: subscriptions,
        });
    }

    pub(super) fn schedule_inline_step_apply(&mut self, cx: &mut Context<Self>) {
        if self.inline_apply_scheduled {
            return;
        }
        self.inline_apply_scheduled = true;
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |editor, cx| {
                editor.inline_apply_scheduled = false;
                editor.apply_inline_step(false, cx);
            });
        });
    }

    pub(super) fn apply_inline_step(&mut self, commit_new_vars: bool, cx: &mut Context<Self>) {
        if self.locked() || self.dialog_open {
            return;
        }
        let Some((step_id, index, params)) = self
            .inline_step
            .as_ref()
            .map(|inline| (inline.step_id, inline.index, inline.params.clone()))
        else {
            return;
        };
        if self
            .definition()
            .steps
            .get(index)
            .is_none_or(|step| step.id != step_id)
        {
            return;
        }
        if params.has_pending_new_variable(cx) && !commit_new_vars {
            if let Some(inline) = self.inline_step.as_mut() {
                inline.error = None;
            }
            cx.notify();
            return;
        }
        let step = match params.finish(cx) {
            Ok(step) => step,
            Err(message) => {
                if let Some(inline) = self.inline_step.as_mut() {
                    inline.error = Some(message);
                }
                cx.notify();
                return;
            }
        };
        let variables = params.created_variables(cx);
        if variables.is_empty() && self.definition().steps.get(index) == Some(&step) {
            if let Some(inline) = self.inline_step.as_mut() {
                inline.error = None;
            }
            cx.notify();
            return;
        }
        let mut candidate = self.definition().clone();
        let Some(slot) = candidate
            .steps
            .get_mut(index)
            .filter(|slot| slot.id == step.id)
        else {
            return;
        };
        *slot = step.clone();
        let mut checked = WorkflowDraft::new(candidate);
        for variable in &variables {
            if checked.upsert_variable(variable.clone()).is_err() {
                if let Some(inline) = self.inline_step.as_mut() {
                    inline.error = Some("变量名称或类型无效。".into());
                }
                cx.notify();
                return;
            }
        }
        let candidate = checked.definition().clone();
        if let Err(error) = candidate.compile_for(self.role())
            && error.step_id == Some(step.id)
            && !matches!(
                error.code,
                nxtools_extensions::workflow::WorkflowErrorCode::InvalidControl
                    | nxtools_extensions::workflow::WorkflowErrorCode::IncompatibleResult
            )
        {
            if let Some(inline) = self.inline_step.as_mut() {
                inline.error = Some(error_message(&candidate, error));
            }
            cx.notify();
            return;
        }
        let coalesce = self.inline_undo_step == Some(step_id)
            && variables.is_empty()
            && !self.history.is_empty();
        if !coalesce {
            self.checkpoint = self.snapshot(cx);
        }
        for variable in &variables {
            if self.draft.upsert_variable(variable.clone()).is_err() {
                if let Some(inline) = self.inline_step.as_mut() {
                    inline.error = Some("变量无效。".into());
                }
                cx.notify();
                return;
            }
        }
        let Ok(changed) = self.draft.update(step) else {
            return;
        };
        if changed || !variables.is_empty() {
            if coalesce {
                self.checkpoint = self.snapshot(cx);
                self.revision = self.revision.wrapping_add(1);
                self.operation_error = None;
                self.validation_error = super::validate_for(self.definition(), self.role());
            } else {
                self.changed(cx);
                self.inline_undo_step = variables.is_empty().then_some(step_id);
            }
        }
        if !variables.is_empty() {
            // Rebuild dropdowns so the newly created variable appears cleanly as selected.
            self.inline_step = None;
        } else {
            let revision = self.authoring_revision();
            if let Some(inline) = self.inline_step.as_mut() {
                inline.revision = revision;
                inline.error = None;
            }
        }
        cx.notify();
    }

    pub(super) fn insert_kind_inline(&mut self, kind: Kind, index: usize, cx: &mut Context<Self>) {
        if self.locked() || self.dialog_open || self.definition().steps.len() >= MAX_STEPS {
            return;
        }
        let index = index.min(self.definition().steps.len());
        let step = kind.fresh_for(self.role());
        let id = step.id;
        let closing = match kind {
            Kind::If | Kind::IfVariable | Kind::IfValue => Some(Kind::EndIf),
            Kind::Repeat => Some(Kind::EndRepeat),
            _ => None,
        };
        self.checkpoint = self.snapshot(cx);
        self.inline_undo_step = None;
        if self.draft.insert(index, step).is_err() {
            return;
        }
        if let Some(end_kind) = closing
            && self.definition().steps.len() < MAX_STEPS
        {
            let _ = self
                .draft
                .insert(index + 1, end_kind.fresh_for(self.role()));
        }
        self.select_only(id);
        self.inspector_mode = super::InspectorMode::Step(id);
        self.inline_step = None;
        self.changed(cx);
        self.scroll_selection();
    }

    pub(super) fn open_parameters(
        &mut self,
        existing: Option<Uuid>,
        kind: Kind,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.locked() || self.dialog_open {
            return;
        }
        let steps = &self.definition().steps;
        if existing.is_none() && steps.len() >= MAX_STEPS {
            return;
        }
        let step = match existing {
            Some(id) => {
                let Some(step) = steps.get(index).filter(|step| step.id == id) else {
                    return;
                };
                step.clone()
            }
            None => kind.fresh_for(self.role()),
        };
        let earlier: Vec<_> = steps
            .iter()
            .take(index)
            .enumerate()
            .filter(|(_, step)| step.enabled && step.action.yields_text())
            .map(|(index, step)| {
                (
                    step.id,
                    format!("第 {} 步 · {}", index + 1, display_name(step)),
                )
            })
            .collect();
        let variables = self.definition().variables.clone();
        let role = self.role();
        let earlier_steps = steps.iter().take(index).cloned().collect::<Vec<_>>();
        self.open_dialog(window, cx, move |view, window, cx| {
            let params = Rc::new(Parameters::new_for(
                step,
                &earlier,
                &variables,
                role,
                &earlier_steps,
                window,
                cx,
            ));
            let error = Rc::new(RefCell::new(None::<String>));
            let title = if existing.is_some() {
                format!("编辑步骤 · {}", kind.label())
            } else {
                format!("添加步骤 · {}", kind.label())
            };
            move |dialog: Dialog, window: &mut Window, cx: &mut App| {
                let params_ok = params.clone();
                let error_ok = error.clone();
                let view_ok = view.clone();
                let result_error = error.borrow().clone();
                let disabled_flag = params.disabled.clone();
                let post_delay = params.post_delay.clone();
                dialog
                    .title(title.clone())
                    .w(px(720.))
                    .bg(crate::theme::overlay_background(cx))
                    .child(scroll_body("workflow-parameter-body", window).child(params.form(cx)))
                    .footer(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .flex_shrink_0()
                            .children(result_error.map(|error| {
                                Alert::error("workflow-parameter-error", error).small()
                            }))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_3()
                                            .child(
                                                Checkbox::new("workflow-step-disabled")
                                                    .label("停用此步骤")
                                                    .checked(disabled_flag.get())
                                                    .on_change(move |checked, window, _| {
                                                        disabled_flag.set(*checked);
                                                        window.refresh();
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .child(div().text_xs().child("延迟(ms)"))
                                                    .child(div().w(px(76.)).child(
                                                        Input::new(&post_delay).with_size(
                                                            gpui_kit::component::Size::Small,
                                                        ),
                                                    )),
                                            ),
                                    )
                                    .child(actions(
                                        "workflow-parameter-save",
                                        "保存步骤",
                                        "workflow-parameter-cancel",
                                        "取消",
                                    )),
                            ),
                    )
                    .on_ok(move |_, window, cx| {
                        let result = params_ok.finish(cx).and_then(|step| {
                            view_ok
                                .update(cx, |editor, cx| {
                                    let variables = params_ok.created_variables(cx);
                                    editor.commit_parameters_with_variables(
                                        existing, index, step, variables, cx,
                                    )
                                })
                                .unwrap_or(Ok(()))
                        });
                        if let Err(message) = result {
                            *error_ok.borrow_mut() = Some(message);
                            window.refresh();
                            false
                        } else {
                            true
                        }
                    })
            }
        });
    }

    fn commit_parameters_with_variables(
        &mut self,
        existing: Option<Uuid>,
        index: usize,
        step: WorkflowStep,
        variables: Vec<WorkflowVariable>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.locked() {
            return Err("请先等待当前操作结束。".into());
        }
        let mut candidate = self.definition().clone();
        if existing.is_some() {
            let slot = candidate
                .steps
                .get_mut(index)
                .filter(|slot| slot.id == step.id)
                .ok_or("步骤已不存在。")?;
            *slot = step.clone();
        } else {
            if index > candidate.steps.len() {
                return Err("插入位置已变化。".into());
            }
            candidate.steps.insert(index, step.clone());
        }
        let mut checked = WorkflowDraft::new(candidate.clone());
        for variable in &variables {
            checked
                .upsert_variable(variable.clone())
                .map_err(|_| "变量名称或类型无效。")?;
        }
        candidate = checked.definition().clone();
        if let Err(error) = candidate.compile_for(self.role())
            && error.step_id == Some(step.id)
            && !matches!(
                error.code,
                nxtools_extensions::workflow::WorkflowErrorCode::InvalidControl
                    | nxtools_extensions::workflow::WorkflowErrorCode::IncompatibleResult
            )
        {
            return Err(error_message(&candidate, error));
        }
        self.checkpoint = self.snapshot(cx);
        for variable in variables {
            self.draft
                .upsert_variable(variable)
                .map_err(|_| "变量无效。")?;
        }
        let changed = if existing.is_some() {
            self.draft.update(step)
        } else {
            self.draft.insert(index, step).map(|()| true)
        }
        .map_err(|_| "步骤或插入位置已变化。".to_owned())?;
        if changed {
            self.changed(cx);
            self.scroll_selection();
        }
        Ok(())
    }

    pub(super) fn show_help(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dialog(window, cx, move |_, _, _| {
            move |dialog: Dialog, _: &mut Window, _: &mut App| {
                dialog
                    .title(kind.label())
                    .child(div().child(kind.help()))
                    .footer(DialogFooter::new().child(close_action("workflow-help-close", "关闭")))
            }
        });
    }

    pub(super) fn confirm_stop_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dialog(window, cx, move |view, _, _| {
            move |dialog: Dialog, _: &mut Window, _: &mut App| {
                let view = view.clone();
                dialog
                    .title("停止运行并关闭？")
                    .child(div().child(
                        "将停止后续步骤，等待已开始的操作返回。已经完成的复制或历史记录不会撤回。",
                    ))
                    .footer(actions(
                        "workflow-stop-close",
                        "停止并关闭",
                        "workflow-keep-running",
                        "继续运行",
                    ))
                    .on_ok(move |_, window, cx| {
                        let _ = view.update(cx, |editor, cx| {
                            editor.close_after_run = Some(window.window_handle());
                            editor.stop(cx);
                        });
                        true
                    })
            }
        });
    }

    pub(super) fn confirm_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dialog(window, cx, move |view, _, _| {
            move |dialog: Dialog, _: &mut Window, _: &mut App| {
                let view = view.clone();
                dialog
                    .title("放弃修改？")
                    .child(div().child("未保存的更改将被丢弃。测试中已完成的操作不会被撤回。"))
                    .footer(actions(
                        "workflow-discard",
                        "放弃修改",
                        "workflow-continue",
                        "继续编辑",
                    ))
                    .on_ok(move |_, window, cx| {
                        let view = view.clone();
                        window.defer(cx, move |_, cx| {
                            let _ = view.update(cx, |_, cx| cx.emit(EditorEvent::Close));
                        });
                        true
                    })
            }
        });
    }

    pub(super) fn open_dialog<B, F>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        build: B,
    ) where
        B: FnOnce(WeakEntity<Self>, &mut Window, &mut App) -> F + 'static,
        F: Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
    {
        self.open_dialog_with_close(window, cx, build, || {});
    }

    pub(super) fn open_dialog_with_close<B, F>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        build: B,
        on_close: impl Fn() + Clone + 'static,
    ) where
        B: FnOnce(WeakEntity<Self>, &mut Window, &mut App) -> F + 'static,
        F: Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
    {
        if self.dialog_open {
            return;
        }
        self.dialog_open = true;
        self.menu = None;
        let focus = if self.variable_dialog {
            self.variable_search.read(cx).focus_handle(cx)
        } else {
            self.focus.clone()
        };
        focus.focus(window, cx);
        let view = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            if !view
                .upgrade()
                .is_some_and(|editor| editor.read(cx).dialog_open)
            {
                return;
            }
            let render = build(view.clone(), window, cx);
            window.open_dialog(cx, move |dialog, window, cx| {
                let view = view.clone();
                let focus = focus.clone();
                let on_close = on_close.clone();
                render(
                    dialog
                        .w(px(560.))
                        .overlay_closable(false)
                        .bg(crate::theme::overlay_background(cx)),
                    window,
                    cx,
                )
                .on_close(move |_, window, cx| {
                    on_close();
                    let view = view.clone();
                    let focus = focus.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = view.update(cx, |editor, cx| {
                            editor.dialog_open = false;
                            editor.variable_dialog = false;
                            editor.resume_close(cx);
                            focus.focus(window, cx);
                            cx.notify();
                        });
                    });
                })
            });
        });
        cx.notify();
    }
}

pub(in crate::main_window) fn scroll_body(
    id: &'static str,
    window: &Window,
) -> impl gpui_kit::ParentElement + IntoElement {
    div()
        .id(id)
        .overflow_y_scroll()
        .max_h(
            (window.viewport_size().height - px(210.))
                .min(px(375.))
                .max(px(100.)),
        )
        .pr_2()
}

pub(super) fn textarea(value: String, window: &mut Window, cx: &mut App) -> Entity<TextareaState> {
    cx.new(|cx| TextareaState::new(window, cx).default_value(value))
}

pub(in crate::main_window) fn actions(
    save_id: &'static str,
    save: &'static str,
    cancel_id: &'static str,
    cancel: &'static str,
) -> DialogFooter {
    DialogFooter::new()
        .child(close_action(cancel_id, cancel))
        .child(
            DialogAction::new().child(
                button(save_id, save)
                    .primary()
                    .debug_selector(move || save_id.into()),
            ),
        )
}

fn close_action(id: &'static str, label: &'static str) -> DialogClose {
    DialogClose::new().trigger(move |button| {
        button
            .label(label)
            .outline()
            .debug_selector(move || id.into())
    })
}

fn duration(state: &Entity<InputState>, label: &str, cx: &App) -> Result<u64, String> {
    state
        .read(cx)
        .value()
        .trim()
        .parse()
        .map_err(|_| format!("{label}：请输入大于或等于零的整数毫秒数。"))
}

#[cfg(test)]
mod expansion_tests {
    use super::*;
    use gpui_kit::TestAppContext;
    use nxtools_extensions::workflow::{
        OutputMapping, WorkflowOutput, WorkflowTextSource, WorkflowValue,
    };

    #[gpui_kit::test]
    fn workflow_parameters_preserve_all_five_get_text_output_mappings(cx: &mut TestAppContext) {
        let (_, window) = super::super::tests::mount(cx);
        window.update(|window, cx| {
            let outputs = [
                WorkflowOutput::Success,
                WorkflowOutput::Content,
                WorkflowOutput::UrlEncodedContent,
                WorkflowOutput::SourceUrl,
                WorkflowOutput::ErrorMessage,
            ];
            let variables: Vec<_> = outputs
                .iter()
                .map(|output| WorkflowVariable {
                    id: Uuid::new_v4(),
                    name: format!("{output:?}"),
                    default: if *output == WorkflowOutput::Success {
                        WorkflowValue::Boolean(false)
                    } else {
                        WorkflowValue::Text(String::new())
                    },
                })
                .collect();
            let mut step = Kind::GetText.fresh();
            step.action = WorkflowAction::GetText {
                source: WorkflowTextSource::CurrentClipboard,
            };
            step.outputs = outputs
                .into_iter()
                .zip(&variables)
                .map(|(output, variable)| OutputMapping {
                    output,
                    variable_id: variable.id,
                })
                .collect();
            let params = Parameters::new(step.clone(), &[], &variables, window, cx);
            assert_eq!(
                params.finish(cx).expect("finish typed parameter draft"),
                step
            );
        });
    }

    #[gpui_kit::test]
    fn workflow_concat_parameter_roundtrip_keeps_both_variable_bindings(cx: &mut TestAppContext) {
        let (_, window) = super::super::tests::mount(cx);
        window.update(|window, cx| {
            let variables: Vec<_> = ["第一份", "第二份"]
                .into_iter()
                .map(|name| WorkflowVariable {
                    id: Uuid::new_v4(),
                    name: name.into(),
                    default: WorkflowValue::Text(String::new()),
                })
                .collect();
            let mut step = Kind::Concat.fresh();
            step.action = WorkflowAction::Concat {
                text: TextBinding::Variable {
                    variable_id: variables[0].id,
                },
                other: TextBinding::Variable {
                    variable_id: variables[1].id,
                },
                separator: " / ".into(),
            };
            let params = Parameters::new(step.clone(), &[], &variables, window, cx);
            assert_eq!(
                params.finish(cx).expect("finish concat parameter draft"),
                step
            );
        });
    }
}

#[cfg(test)]
mod context_tests {
    use super::*;
    use nxtools_extensions::workflow::{ValueBinding, WorkflowDownloadOperation};
    #[gpui_kit::test]
    fn workflow_host_parameter_forms_roundtrip_all_eight_new_operations(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (_, window) = super::super::tests::mount(cx);
        window.update(|window, cx| {
            let id = Uuid::new_v4();
            let variables = vec![WorkflowVariable {
                id,
                name: "fixture".into(),
                default: WorkflowValue::Text("sample".into()),
            }];
            let text = TextBinding::Literal {
                value: "fixture".into(),
            };
            let actions = vec![
                WorkflowAction::ReadClipboard {
                    item_id: ValueBinding::Literal {
                        value: WorkflowValue::Number(42),
                    },
                },
                WorkflowAction::ReadDownload {
                    task_id: text.clone(),
                },
                WorkflowAction::DownloadOperation {
                    task_id: text.clone(),
                    operation: WorkflowDownloadOperation::Cancel,
                },
                WorkflowAction::Open {
                    target: text.clone(),
                },
                WorkflowAction::Program {
                    executable: text.clone(),
                    arguments: vec!["a".into(), "b".into()],
                    working_directory: "C:\\fixture".into(),
                },
                WorkflowAction::BindVariable {
                    variable_id: id,
                    binding: ValueBinding::Literal {
                        value: WorkflowValue::Text("sample".into()),
                    },
                },
                WorkflowAction::IfValue {
                    binding: ValueBinding::Literal {
                        value: WorkflowValue::Boolean(false),
                    },
                    equals: WorkflowValue::Boolean(true),
                },
                WorkflowAction::JoinValues {
                    items: ValueBinding::Literal {
                        value: WorkflowValue::TextList(vec!["one".into(), "two".into()]),
                    },
                    separator: " / ".into(),
                },
            ];
            for action in actions {
                let mut step = action.kind().fresh();
                step.action = action;
                let form = Parameters::new_for(
                    step.clone(),
                    &[],
                    &variables,
                    WorkflowRole::ToolsAction,
                    &[],
                    window,
                    cx,
                );
                assert_eq!(form.finish(cx).expect("host parameter roundtrip"), step);
            }
        });
    }
    #[gpui_kit::test]
    fn workflow_text_selector_exposes_named_text_context_and_outputs_only(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (_, window) = super::super::tests::mount(cx);
        window.update(|window, cx| {
            let step = Kind::ReadDownload.fresh();
            let binding = TextBinding::StepOutput {
                step_id: step.id,
                output: WorkflowOutput::SourceUrl,
            };
            let form = BindingForm::new_for(
                &binding,
                &[],
                &[],
                WorkflowRole::QuickLaunchProvider,
                std::slice::from_ref(&step),
                window,
                cx,
            );
            assert!(form.sources.contains(&Source::Context(ContextField::Query)));
            assert!(
                !form
                    .sources
                    .contains(&Source::Context(ContextField::KeywordMode))
            );
            assert!(
                form.sources
                    .contains(&Source::Output(step.id, WorkflowOutput::SourceUrl))
            );
            assert!(
                !form
                    .sources
                    .contains(&Source::Output(step.id, WorkflowOutput::Success))
            );
            assert_eq!(form.value(cx), binding);
        });
    }
}
