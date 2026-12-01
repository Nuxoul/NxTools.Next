use super::{
    bindings::{ValueBindingForm, default_value},
    dialogs::textarea,
    expansion_parameters::VariablePicker,
    input,
    variables::{Choices, TYPES, ValueFields, choices, refresh_selection, selected},
};
use gpui_kit::component::{
    form::{Field, Form},
    input::{Input, InputState, Textarea, TextareaState},
    select::Select,
};
use gpui_kit::{App, Entity, ParentElement as _, Subscription, Window, px};
use nxtools_extensions::workflow::{
    ValueBinding, WorkflowAction, WorkflowDownloadOperation, WorkflowRole, WorkflowStep,
    WorkflowValueType, WorkflowVariable,
};

pub(super) struct HostFields {
    bindings: Vec<ValueBindingForm>,
    kind: Option<Choices>,
    variable: Vec<VariablePicker>,
    equals: Option<ValueFields>,
    operation: Option<Choices>,
    separator: Option<Entity<InputState>>,
    arguments: Option<Entity<TextareaState>>,
    original_arguments: Vec<String>,
    directory: Option<Entity<InputState>>,
    _changed: Vec<Subscription>,
}
impl HostFields {
    pub(super) fn new(
        action: &WorkflowAction,
        variables: &[WorkflowVariable],
        role: WorkflowRole,
        steps: &[WorkflowStep],
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let mut this = Self {
            bindings: Vec::new(),
            kind: None,
            variable: Vec::new(),
            equals: None,
            operation: None,
            separator: None,
            arguments: None,
            original_arguments: Vec::new(),
            directory: None,
            _changed: Vec::new(),
        };
        if let Some(binding) = action.value_binding() {
            let kind = match action {
                WorkflowAction::ReadClipboard { .. } => WorkflowValueType::Number,
                WorkflowAction::JoinValues { .. } => WorkflowValueType::TextList,
                WorkflowAction::IfValue { equals, .. } => equals.value_type(),
                WorkflowAction::BindVariable { variable_id, .. } => variables
                    .iter()
                    .find(|v| v.id == *variable_id)
                    .map_or(WorkflowValueType::Text, |v| v.default.value_type()),
                _ => WorkflowValueType::Text,
            };
            let kinds: Vec<_> = if matches!(
                action,
                WorkflowAction::IfValue { .. } | WorkflowAction::BindVariable { .. }
            ) {
                TYPES.to_vec()
            } else {
                vec![kind]
            };
            if kinds.len() > 1 {
                let select = choices(
                    TYPES
                        .iter()
                        .map(|k| super::variables::type_label(*k).into())
                        .collect(),
                    TYPES.iter().position(|k| *k == kind).unwrap_or(0),
                    window,
                    cx,
                );
                this._changed.push(refresh_selection(&select, window, cx));
                this.kind = Some(select);
            }
            this.bindings = kinds
                .into_iter()
                .map(|k| {
                    let value = if k == kind {
                        binding.clone()
                    } else {
                        ValueBinding::Literal {
                            value: default_value(k),
                        }
                    };
                    ValueBindingForm::new(&value, k, role, steps, variables, window, cx)
                })
                .collect();
        }
        match action {
            WorkflowAction::BindVariable { variable_id, .. } => {
                this.variable = TYPES
                    .into_iter()
                    .map(|kind| {
                        VariablePicker::new(
                            variables,
                            Some(kind),
                            Some(*variable_id).filter(|id| !id.is_nil()),
                            "选择同类型目标变量",
                            window,
                            cx,
                        )
                    })
                    .collect();
            }
            WorkflowAction::IfValue { equals, .. } => {
                this.equals = Some(ValueFields::new(equals, window, cx))
            }
            WorkflowAction::JoinValues { separator, .. } => {
                this.separator = Some(input(separator.clone(), window, cx))
            }
            WorkflowAction::DownloadOperation { operation, .. } => {
                this.operation = Some(choices(
                    vec![
                        "暂停（受理后由引擎执行）".into(),
                        "继续".into(),
                        "取消".into(),
                    ],
                    match operation {
                        WorkflowDownloadOperation::Pause => 0,
                        WorkflowDownloadOperation::Resume => 1,
                        WorkflowDownloadOperation::Cancel => 2,
                    },
                    window,
                    cx,
                ))
            }
            WorkflowAction::Program {
                arguments,
                working_directory,
                ..
            } => {
                this.arguments = Some(textarea(arguments.join("\n"), window, cx));
                this.original_arguments = arguments.clone();
                this.directory = Some(input(working_directory.clone(), window, cx));
            }
            _ => {}
        }
        this
    }
    fn index(&self, cx: &App) -> usize {
        self.kind.as_ref().map_or(0, |s| selected(s, cx))
    }
    pub(super) fn fields(&self, mut form: Form, cx: &App) -> Form {
        if let Some(kind) = &self.kind {
            form = form.child(Field::new().label("值类型").child(Select::new(kind)));
        }
        if let Some(binding) = self.bindings.get(self.index(cx)) {
            form = binding.fields(form, "值来源", cx);
        }
        if let Some(variable) = self.variable.get(self.index(cx)) {
            form = form.child(variable.field("目标变量", "workflow-bind-destination".into()));
        }
        if let Some(value) = &self.equals {
            form = value.fields(form, TYPES[self.index(cx)], "比较值（相等）");
        }
        if let Some(operation) = &self.operation {
            form = form.child(
                Field::new()
                    .label("任务操作")
                    .description("已受理不代表任务已到达目标状态。")
                    .child(Select::new(operation)),
            );
        }
        if let Some(separator) = &self.separator {
            form = form.child(Field::new().label("分隔文字").child(Input::new(separator)));
        }
        if let Some(arguments) = &self.arguments {
            form = form.child(
                Field::new()
                    .label("程序参数（每行一个）")
                    .child(Textarea::new(arguments).h(px(80.))),
            );
        }
        if let Some(directory) = &self.directory {
            form = form.child(
                Field::new()
                    .label("工作目录（可选）")
                    .child(Input::new(directory)),
            );
        }
        form
    }
    pub(super) fn created(&self, cx: &App) -> Vec<WorkflowVariable> {
        self.bindings
            .get(self.index(cx))
            .and_then(|b| b.created(cx).ok().flatten())
            .into_iter()
            .collect()
    }
    pub(super) fn has_pending_new_variable(&self, cx: &App) -> bool {
        self.bindings
            .get(self.index(cx))
            .is_some_and(|b| b.has_pending_new_variable(cx))
    }
    pub(super) fn observe(
        &self,
        subs: &mut Vec<Subscription>,
        cx: &mut gpui_kit::Context<super::WorkflowEditor>,
    ) {
        for binding in &self.bindings {
            binding.observe(subs, cx);
        }
        if let Some(kind) = &self.kind {
            super::dialogs::observe_inline(kind, subs, cx);
        }
        for variable in &self.variable {
            variable.observe(subs, cx);
        }
        if let Some(equals) = &self.equals {
            equals.observe(subs, cx);
        }
        if let Some(operation) = &self.operation {
            super::dialogs::observe_inline(operation, subs, cx);
        }
        if let Some(separator) = &self.separator {
            super::dialogs::observe_inline(separator, subs, cx);
        }
        if let Some(arguments) = &self.arguments {
            super::dialogs::observe_inline(arguments, subs, cx);
        }
        if let Some(directory) = &self.directory {
            super::dialogs::observe_inline(directory, subs, cx);
        }
    }
    pub(super) fn finish(&self, action: &mut WorkflowAction, cx: &App) -> Result<(), String> {
        if let Some(binding) = self.bindings.get(self.index(cx)) {
            binding.created(cx)?;
            if let Some(target) = action.value_binding_mut() {
                *target = binding.value(cx)?;
            }
        }
        match action {
            WorkflowAction::BindVariable { variable_id, .. } => {
                *variable_id = self
                    .variable
                    .get(self.index(cx))
                    .ok_or("请选择目标变量。")?
                    .required(cx)?
            }
            WorkflowAction::IfValue { equals, .. } => {
                *equals = self
                    .equals
                    .as_ref()
                    .ok_or("请输入比较值。")?
                    .value(TYPES[self.index(cx)], cx)?
            }
            WorkflowAction::JoinValues { separator, .. } => {
                *separator = self
                    .separator
                    .as_ref()
                    .expect("separator")
                    .read(cx)
                    .value()
                    .to_string()
            }
            WorkflowAction::DownloadOperation { operation, .. } => {
                *operation = match selected(self.operation.as_ref().expect("operation"), cx) {
                    1 => WorkflowDownloadOperation::Resume,
                    2 => WorkflowDownloadOperation::Cancel,
                    _ => WorkflowDownloadOperation::Pause,
                }
            }
            WorkflowAction::Program {
                arguments,
                working_directory,
                ..
            } => {
                let raw = self.arguments.as_ref().expect("arguments").read(cx).value();
                *arguments = if raw.as_ref() == self.original_arguments.join("\n") {
                    self.original_arguments.clone()
                } else if raw.is_empty() {
                    Vec::new()
                } else {
                    raw.split('\n').map(str::to_owned).collect()
                };
                *working_directory = self
                    .directory
                    .as_ref()
                    .expect("directory")
                    .read(cx)
                    .value()
                    .to_string();
            }
            _ => {}
        }
        Ok(())
    }
}
