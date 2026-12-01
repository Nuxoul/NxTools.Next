use super::{
    input,
    variables::{Choices, ValueFields, choices, refresh_selection, selected, type_label},
};
use gpui_kit::component::{
    form::{Field, Form},
    input::{Input, InputState},
    select::Select,
};
use gpui_kit::{App, Entity, ParentElement as _, Subscription, Window};
use nxtools_extensions::workflow::{
    ContextField, ValueBinding, WorkflowOutput, WorkflowRole, WorkflowStep, WorkflowValue,
    WorkflowValueType, WorkflowVariable, context_schema,
};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Literal,
    Context(ContextField),
    Output(Uuid, WorkflowOutput),
    Variable(Uuid),
    New,
}
pub(super) struct ValueBindingForm {
    kind: WorkflowValueType,
    select: Choices,
    sources: Vec<Source>,
    literal: ValueFields,
    name: Entity<InputState>,
    id: Uuid,
    _changed: Subscription,
}
impl ValueBindingForm {
    pub(super) fn new(
        binding: &ValueBinding,
        kind: WorkflowValueType,
        role: WorkflowRole,
        steps: &[WorkflowStep],
        variables: &[WorkflowVariable],
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let current = match binding {
            ValueBinding::Literal { .. } => Source::Literal,
            ValueBinding::Context { field } => Source::Context(*field),
            ValueBinding::StepOutput { step_id, output } => Source::Output(*step_id, *output),
            ValueBinding::Variable { variable_id } => Source::Variable(*variable_id),
        };
        let mut sources = vec![Source::Literal];
        let mut labels = vec![format!("固定值 · {}", type_label(kind)).into()];
        for s in context_schema(role)
            .into_iter()
            .filter(|s| s.value_type == kind)
        {
            sources.push(Source::Context(s.field));
            labels.push(
                format!(
                    "本次上下文 · {}{}",
                    s.label,
                    if s.optional { "（可选）" } else { "" }
                )
                .into(),
            );
        }
        for step in steps.iter().filter(|s| s.enabled) {
            for s in step
                .action
                .output_schema()
                .into_iter()
                .filter(|s| s.value_type == kind)
            {
                sources.push(Source::Output(step.id, s.output));
                labels.push(
                    format!(
                        "步骤「{}」 · {}{}",
                        step.name,
                        s.label,
                        if s.optional { "（可选）" } else { "" }
                    )
                    .into(),
                );
            }
        }
        for v in variables.iter().filter(|v| v.default.value_type() == kind) {
            sources.push(Source::Variable(v.id));
            labels.push(format!("变量 · {}", v.name).into());
        }
        sources.push(Source::New);
        labels.push("新建同类型变量并绑定…".into());
        if !sources.contains(&current) {
            sources.push(current);
            labels.push("原引用不可用（请选择来源）".into());
        }
        let select = choices(
            labels,
            sources.iter().position(|s| *s == current).unwrap_or(0),
            window,
            cx,
        );
        let changed = refresh_selection(&select, window, cx);
        let value = match binding {
            ValueBinding::Literal { value } => value.clone(),
            _ => default_value(kind),
        };
        Self {
            kind,
            select,
            sources,
            literal: ValueFields::new(&value, window, cx),
            name: input(String::new(), window, cx),
            id: Uuid::new_v4(),
            _changed: changed,
        }
    }
    fn source(&self, cx: &App) -> Source {
        self.sources[selected(&self.select, cx)]
    }
    pub(super) fn fields(&self, form: Form, label: &'static str, cx: &App) -> Form {
        let form = form.child(
            Field::new()
                .label(label)
                .description(format!(
                    "{}；可选字段缺失时报告错误，不伪造空值。",
                    type_label(self.kind)
                ))
                .child(Select::new(&self.select)),
        );
        match self.source(cx) {
            Source::Literal => self.literal.fields(form, self.kind, "固定值"),
            Source::New => self.literal.fields(
                form.child(
                    Field::new()
                        .label("新变量名称")
                        .child(Input::new(&self.name)),
                ),
                self.kind,
                "默认值",
            ),
            _ => form,
        }
    }
    pub(super) fn observe(
        &self,
        subs: &mut Vec<Subscription>,
        cx: &mut gpui_kit::Context<super::WorkflowEditor>,
    ) {
        super::dialogs::observe_inline(&self.select, subs, cx);
        super::dialogs::observe_inline(&self.name, subs, cx);
        self.literal.observe(subs, cx);
    }
    pub(super) fn has_pending_new_variable(&self, cx: &App) -> bool {
        self.source(cx) == Source::New
    }
    pub(super) fn value(&self, cx: &App) -> Result<ValueBinding, String> {
        Ok(match self.source(cx) {
            Source::Literal => ValueBinding::Literal {
                value: self.literal.value(self.kind, cx)?,
            },
            Source::Context(field) => ValueBinding::Context { field },
            Source::Output(step_id, output) => ValueBinding::StepOutput { step_id, output },
            Source::Variable(variable_id) => ValueBinding::Variable { variable_id },
            Source::New => ValueBinding::Variable {
                variable_id: self.id,
            },
        })
    }
    pub(super) fn created(&self, cx: &App) -> Result<Option<WorkflowVariable>, String> {
        if self.source(cx) != Source::New {
            return Ok(None);
        }
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err("请输入新变量名称。".into());
        }
        Ok(Some(WorkflowVariable {
            id: self.id,
            name,
            default: self.literal.value(self.kind, cx)?,
        }))
    }
}
pub(super) fn default_value(kind: WorkflowValueType) -> WorkflowValue {
    match kind {
        WorkflowValueType::Text => WorkflowValue::Text(String::new()),
        WorkflowValueType::Boolean => WorkflowValue::Boolean(false),
        WorkflowValueType::Number => WorkflowValue::Number(0),
        WorkflowValueType::TextList => WorkflowValue::TextList(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::catalog::{Catalog as _, Kind};
    use super::*;
    #[gpui_kit::test]
    fn workflow_typed_selector_filters_context_and_named_outputs(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (_, window) = super::super::tests::mount(cx);
        window.update(|window, cx| {
            let step = Kind::ReadDownload.fresh();
            let binding = ValueBinding::StepOutput {
                step_id: step.id,
                output: WorkflowOutput::Success,
            };
            let form = ValueBindingForm::new(
                &binding,
                WorkflowValueType::Boolean,
                WorkflowRole::QuickLaunchProvider,
                std::slice::from_ref(&step),
                &[],
                window,
                cx,
            );
            assert!(
                form.sources
                    .contains(&Source::Context(ContextField::KeywordMode))
            );
            assert!(!form.sources.contains(&Source::Context(ContextField::Query)));
            assert!(
                form.sources
                    .contains(&Source::Output(step.id, WorkflowOutput::Success))
            );
            assert!(
                !form
                    .sources
                    .contains(&Source::Output(step.id, WorkflowOutput::Status))
            );
            assert_eq!(form.value(cx).expect("boolean binding"), binding);
        });
    }
    #[gpui_kit::test]
    fn workflow_inline_variable_is_staged_until_the_parent_form_accepts(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (editor, window) = super::super::tests::mount(cx);
        window.update(|window, cx| {
            let form = ValueBindingForm::new(
                &ValueBinding::Literal {
                    value: WorkflowValue::Number(17),
                },
                WorkflowValueType::Number,
                WorkflowRole::ToolsAction,
                &[],
                &[],
                window,
                cx,
            );
            let index = form
                .sources
                .iter()
                .position(|s| *s == Source::New)
                .expect("inline variable choice");
            form.select.update(cx, |s, cx| {
                s.set_selected_index(
                    Some(gpui_kit::component::IndexPath::default().row(index)),
                    window,
                    cx,
                )
            });
            form.name
                .update(cx, |s, cx| s.set_value("staged", window, cx));
            let created = form
                .created(cx)
                .expect("staged variable")
                .expect("new variable");
            assert_eq!(created.default, WorkflowValue::Number(17));
            assert_eq!(
                form.value(cx).expect("binding"),
                ValueBinding::Variable {
                    variable_id: created.id
                }
            );
            assert!(
                editor.read(cx).definition().variables.is_empty(),
                "form construction and cancellation cannot mutate the editor"
            );
        });
    }
}
