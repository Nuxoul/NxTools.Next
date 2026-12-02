use super::{
    dialogs::{BindingForm, textarea},
    input,
    variables::{Choices, ValueFields, choices, refresh_selection, selected, type_label},
};
use gpui_kit::component::{
    Sizable as _, Size,
    button::Button,
    form::{Field, Form},
    input::{Input, InputState, Textarea, TextareaState},
    select::Select,
};
use gpui_kit::{
    App, Entity, InteractiveElement as _, ParentElement as _, Styled as _, Subscription,
    WeakEntity, Window, div, px,
};
use nxtools_extensions::workflow::{
    OutputMapping, TextComparison, WorkflowAction, WorkflowOutput, WorkflowTextSource,
    WorkflowValue, WorkflowValueType, WorkflowVariable,
};
use uuid::Uuid;

pub(super) struct VariablePicker {
    select: Choices,
    ids: Vec<Option<Uuid>>,
    variables: Vec<WorkflowVariable>,
    create_index: Option<usize>,
    create_id: Uuid,
    create_kind: WorkflowValueType,
    create_name: Option<Entity<InputState>>,
    _changed: Subscription,
}
impl VariablePicker {
    pub(super) fn new(
        variables: &[WorkflowVariable],
        kind: Option<WorkflowValueType>,
        current: Option<Uuid>,
        empty: &'static str,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        Self::new_inner(variables, kind, current, empty, None, window, cx)
    }

    pub(super) fn new_with_create(
        variables: &[WorkflowVariable],
        kind: WorkflowValueType,
        current: Option<Uuid>,
        empty: &'static str,
        suggested_name: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        Self::new_inner(
            variables,
            Some(kind),
            current,
            empty,
            Some(suggested_name),
            window,
            cx,
        )
    }

    fn new_inner(
        variables: &[WorkflowVariable],
        kind: Option<WorkflowValueType>,
        current: Option<Uuid>,
        empty: &'static str,
        suggested_name: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let mut ids = vec![None];
        let mut labels = vec![empty.into()];
        for variable in variables
            .iter()
            .filter(|variable| kind.is_none_or(|kind| variable.default.value_type() == kind))
        {
            ids.push(Some(variable.id));
            labels.push(
                format!(
                    "{} · {}",
                    type_label(variable.default.value_type()),
                    variable.name
                )
                .into(),
            );
        }
        let create_id = Uuid::new_v4();
        let mut create_index = None;
        let mut create_name = None;
        if let Some(base_name) = suggested_name
            && variables.len() < 64
        {
            let mut unique = base_name.to_owned();
            let mut suffix = 2_usize;
            while variables
                .iter()
                .any(|v| v.name.eq_ignore_ascii_case(&unique))
            {
                unique = format!("{base_name}{suffix}");
                suffix += 1;
            }
            create_index = Some(ids.len());
            ids.push(Some(create_id));
            labels.push(
                format!(
                    "＋ 新建{}变量「{unique}」…",
                    type_label(kind.unwrap_or(WorkflowValueType::Text))
                )
                .into(),
            );
            create_name = Some(input(unique, window, cx));
        }
        if current.is_some() && !ids.contains(&current) {
            ids.push(current);
            labels.push("原变量不可用（请重新选择）".into());
        }
        let index = ids.iter().position(|id| *id == current).unwrap_or(0);
        let select = choices(labels, index, window, cx);
        let changed = refresh_selection(&select, window, cx);
        Self {
            select,
            ids,
            variables: variables.to_vec(),
            create_index,
            create_id,
            create_kind: kind.unwrap_or(WorkflowValueType::Text),
            create_name,
            _changed: changed,
        }
    }
    pub(super) fn observe(
        &self,
        subs: &mut Vec<Subscription>,
        cx: &mut gpui_kit::Context<super::WorkflowEditor>,
    ) {
        super::dialogs::observe_inline(&self.select, subs, cx);
        if let Some(name) = &self.create_name {
            super::dialogs::observe_inline(name, subs, cx);
        }
    }
    pub(super) fn is_creating(&self, cx: &App) -> bool {
        self.create_index
            .is_some_and(|idx| selected(&self.select, cx) == idx)
    }
    pub(super) fn created(&self, cx: &App) -> Option<WorkflowVariable> {
        if !self.is_creating(cx) {
            return None;
        }
        let name = self
            .create_name
            .as_ref()?
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let default = match self.create_kind {
            WorkflowValueType::Text => WorkflowValue::Text(String::new()),
            WorkflowValueType::Boolean => WorkflowValue::Boolean(false),
            WorkflowValueType::Number => WorkflowValue::Number(0),
            WorkflowValueType::TextList => WorkflowValue::TextList(Vec::new()),
        };
        Some(WorkflowVariable {
            id: self.create_id,
            name,
            default,
        })
    }
    pub(super) fn id(&self, cx: &App) -> Option<Uuid> {
        self.ids.get(selected(&self.select, cx)).copied().flatten()
    }
    pub(super) fn required(&self, cx: &App) -> Result<Uuid, String> {
        let id = self.id(cx).ok_or("请先定义并选择变量。")?;
        if self.is_creating(cx) {
            return Ok(id);
        }
        if !self.variables.iter().any(|variable| variable.id == id) {
            return Err("引用的变量已不存在。".into());
        }
        Ok(id)
    }
    fn kind(&self, cx: &App) -> WorkflowValueType {
        if self.is_creating(cx) {
            return self.create_kind;
        }
        self.variables
            .iter()
            .find(|variable| Some(variable.id) == self.id(cx))
            .map_or(WorkflowValueType::Text, |variable| {
                variable.default.value_type()
            })
    }
    pub(super) fn field(&self, label: &'static str, selector: String) -> Field {
        Field::new().label(label).child(
            div()
                .debug_selector(move || selector.clone())
                .child(Select::new(&self.select)),
        )
    }
}

pub(super) struct OutputFields(Vec<(WorkflowOutput, VariablePicker)>);
impl OutputFields {
    pub(super) fn new(
        action: &WorkflowAction,
        mappings: &[OutputMapping],
        variables: &[WorkflowVariable],
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        Self(
            action
                .outputs()
                .into_iter()
                .map(|output| {
                    let current = mappings
                        .iter()
                        .find(|mapping| mapping.output == output)
                        .map(|mapping| mapping.variable_id);
                    (
                        output,
                        VariablePicker::new_with_create(
                            variables,
                            output.value_type(),
                            current,
                            "不保存到变量",
                            suggested_output_variable_name(output),
                            window,
                            cx,
                        ),
                    )
                })
                .collect(),
        )
    }
    pub(super) fn has_pending_new_variable(&self, cx: &App) -> bool {
        self.0.iter().any(|(_, picker)| picker.is_creating(cx))
    }
    pub(super) fn created(&self, cx: &App) -> Vec<WorkflowVariable> {
        self.0
            .iter()
            .filter_map(|(_, picker)| picker.created(cx))
            .collect()
    }
    pub(super) fn fields(
        &self,
        mut form: Form,
        step_id: Uuid,
        inline_editor: Option<WeakEntity<super::WorkflowEditor>>,
        cx: &App,
    ) -> Form {
        if !self.0.is_empty() {
            form = form.child(
                Field::new()
                    .label("输出到变量")
                    .description("选择已有变量，或点击右侧「+ 新建」一键建好并绑定。"),
            );
        }
        for (output, picker) in &self.0 {
            let selector = format!("workflow-output-{}", output_key(*output));
            let create_btn = inline_editor.clone().map(|editor| {
                let output_val = *output;
                let btn_id = format!("workflow-output-quick-create-{}", output_key(*output));
                Button::new(btn_id.clone())
                    .debug_selector(move || btn_id.clone())
                    .label("+ 新建")
                    .tooltip("立即新建并绑定此输出的匹配变量")
                    .outline()
                    .with_size(Size::Small)
                    .on_click(move |_, window, cx| {
                        let editor = editor.clone();
                        window.defer(cx, move |_, cx| {
                            let _ = editor.update(cx, |editor, cx| {
                                editor.quick_create_and_bind_output(step_id, output_val, cx)
                            });
                        });
                    })
            });
            let mut row = div().w_full().flex().items_center().gap_2().child(
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(move || selector.clone())
                    .child(Select::new(&picker.select)),
            );
            if let Some(btn) = create_btn {
                row = row.child(btn);
            }
            form = form.child(Field::new().label(output_label(*output)).child(row));
            if picker.is_creating(cx)
                && let Some(name_input) = &picker.create_name
            {
                form = form.child(
                    Field::new()
                        .label("新输出变量名")
                        .child(Input::new(name_input)),
                );
            }
        }
        form
    }
    pub(super) fn observe(
        &self,
        subs: &mut Vec<Subscription>,
        cx: &mut gpui_kit::Context<super::WorkflowEditor>,
    ) {
        for (_, picker) in &self.0 {
            picker.observe(subs, cx);
        }
    }
    pub(super) fn value(&self, cx: &App) -> Vec<OutputMapping> {
        self.0
            .iter()
            .filter_map(|(output, picker)| {
                picker.id(cx).map(|variable_id| OutputMapping {
                    output: *output,
                    variable_id,
                })
            })
            .collect()
    }
}

pub(super) fn suggested_output_variable_name(output: WorkflowOutput) -> &'static str {
    match output {
        WorkflowOutput::Success => "是否成功",
        WorkflowOutput::Content => "文本内容",
        WorkflowOutput::UrlEncodedContent => "编码文本",
        WorkflowOutput::SourceUrl => "来源网址",
        WorkflowOutput::ErrorMessage => "错误消息",
        WorkflowOutput::Items => "文本列表",
        WorkflowOutput::Count => "项数",
        WorkflowOutput::Found => "是否找到",
        WorkflowOutput::Index => "匹配位置",
        WorkflowOutput::ItemId => "记录ID",
        WorkflowOutput::Kind => "内容类型",
        WorkflowOutput::Paths => "文件路径",
        WorkflowOutput::Width => "图片宽度",
        WorkflowOutput::Height => "图片高度",
        WorkflowOutput::TaskId => "任务ID",
        WorkflowOutput::Status => "任务状态",
        WorkflowOutput::FileName => "文件名",
        WorkflowOutput::SaveDirectory => "保存目录",
    }
}
fn output_key(output: WorkflowOutput) -> &'static str {
    match output {
        WorkflowOutput::Success => "success",
        WorkflowOutput::Content => "content",
        WorkflowOutput::UrlEncodedContent => "url-encoded-content",
        WorkflowOutput::SourceUrl => "source-url",
        WorkflowOutput::ErrorMessage => "error-message",
        WorkflowOutput::Items => "items",
        WorkflowOutput::Count => "count",
        WorkflowOutput::Found => "found",
        WorkflowOutput::Index => "index",
        WorkflowOutput::ItemId => "item-id",
        WorkflowOutput::Kind => "kind",
        WorkflowOutput::Paths => "paths",
        WorkflowOutput::Width => "width",
        WorkflowOutput::Height => "height",
        WorkflowOutput::TaskId => "task-id",
        WorkflowOutput::Status => "status",
        WorkflowOutput::FileName => "file-name",
        WorkflowOutput::SaveDirectory => "save-directory",
    }
}
pub(super) fn output_label(output: WorkflowOutput) -> &'static str {
    match output {
        WorkflowOutput::Success => "是否成功 → 变量",
        WorkflowOutput::Content => "内容 → 变量",
        WorkflowOutput::UrlEncodedContent => "URL 编码的内容 → 变量",
        WorkflowOutput::SourceUrl => "来源网址 → 变量",
        WorkflowOutput::ErrorMessage => "错误消息 → 变量",
        WorkflowOutput::Items => "分割结果 → 变量",
        WorkflowOutput::Count => "项数 → 变量",
        WorkflowOutput::Found => "是否找到 → 变量",
        WorkflowOutput::Index => "字符位置 → 变量",
        WorkflowOutput::ItemId => "记录 ID",
        WorkflowOutput::Kind => "内容类型",
        WorkflowOutput::Paths => "文件路径列表",
        WorkflowOutput::Width => "图片宽度",
        WorkflowOutput::Height => "图片高度",
        WorkflowOutput::TaskId => "任务 ID",
        WorkflowOutput::Status => "当前任务状态",
        WorkflowOutput::FileName => "文件名",
        WorkflowOutput::SaveDirectory => "保存目录",
    }
}

pub(super) struct ExpansionFields {
    texts: Vec<(&'static str, Entity<TextareaState>)>,
    number: Option<Entity<InputState>>,
    select: Option<Choices>,
    variable: Option<VariablePicker>,
    value: Option<ValueFields>,
    other: Option<BindingForm>,
    _changed: Option<Subscription>,
}
impl ExpansionFields {
    pub(super) fn created(&self, cx: &App) -> Vec<WorkflowVariable> {
        self.other.iter().filter_map(|b| b.created(cx)).collect()
    }
    pub(super) fn has_pending_new_variable(&self, cx: &App) -> bool {
        self.other
            .as_ref()
            .is_some_and(|b| b.has_pending_new_variable(cx))
    }
    pub(super) fn observe(
        &self,
        subs: &mut Vec<Subscription>,
        cx: &mut gpui_kit::Context<super::WorkflowEditor>,
    ) {
        for (_, text) in &self.texts {
            super::dialogs::observe_inline(text, subs, cx);
        }
        if let Some(number) = &self.number {
            super::dialogs::observe_inline(number, subs, cx);
        }
        if let Some(select) = &self.select {
            super::dialogs::observe_inline(select, subs, cx);
        }
        if let Some(variable) = &self.variable {
            variable.observe(subs, cx);
        }
        if let Some(value) = &self.value {
            value.observe(subs, cx);
        }
        if let Some(other) = &self.other {
            other.observe(subs, cx);
        }
    }
    pub(super) fn new(
        action: &WorkflowAction,
        earlier: &[(Uuid, String)],
        variables: &[WorkflowVariable],
        role: nxtools_extensions::workflow::WorkflowRole,
        steps: &[nxtools_extensions::workflow::WorkflowStep],
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let mut this = Self {
            texts: Vec::new(),
            number: None,
            select: None,
            variable: None,
            value: None,
            other: None,
            _changed: None,
        };
        let mut texts: Vec<(&'static str, String)> = Vec::new();
        match action {
            WorkflowAction::Concat {
                other, separator, ..
            } => {
                this.other = Some(BindingForm::new_for(
                    other, earlier, variables, role, steps, window, cx,
                ));
                texts.push(("分隔文字", separator.clone()));
            }
            WorkflowAction::Split { separator, .. } => texts.push(("分隔符", separator.clone())),
            WorkflowAction::Join {
                variable_id,
                separator,
            } => {
                this.variable = Some(VariablePicker::new(
                    variables,
                    Some(WorkflowValueType::TextList),
                    Some(*variable_id).filter(|id| !id.is_nil()),
                    "请选择文本列表",
                    window,
                    cx,
                ));
                texts.push(("分隔符", separator.clone()));
            }
            WorkflowAction::Find { find, .. } => texts.push(("查找文字", find.clone())),
            WorkflowAction::Extract { start, end, .. } => {
                texts.push(("起始标记", start.clone()));
                texts.push(("结束标记", end.clone()));
            }
            WorkflowAction::GetText { source } => {
                this.select = Some(choices(
                    vec![
                        "功能输入／选中的历史文本".into(),
                        "当前系统剪贴板".into(),
                        "外部窗口选中文本（只读）".into(),
                    ],
                    match source {
                        WorkflowTextSource::InputHistory => 0,
                        WorkflowTextSource::CurrentClipboard => 1,
                        WorkflowTextSource::ForegroundSelection => 2,
                    },
                    window,
                    cx,
                ));
            }
            WorkflowAction::SetVariable { variable_id, value }
            | WorkflowAction::IfVariable {
                variable_id,
                equals: value,
            } => {
                this.variable = Some(VariablePicker::new(
                    variables,
                    None,
                    Some(*variable_id).filter(|id| !id.is_nil()),
                    "请选择变量",
                    window,
                    cx,
                ));
                this.value = Some(ValueFields::new(value, window, cx));
            }
            WorkflowAction::If {
                comparison, value, ..
            } => {
                this.select = Some(choices(
                    vec!["等于".into(), "不等于".into(), "包含".into(), "为空".into()],
                    match comparison {
                        TextComparison::Equals => 0,
                        TextComparison::NotEquals => 1,
                        TextComparison::Contains => 2,
                        TextComparison::IsEmpty => 3,
                    },
                    window,
                    cx,
                ));
                texts.push(("比较文字", value.clone()));
            }
            WorkflowAction::Repeat { count } => {
                this.number = Some(input(count.to_string(), window, cx))
            }
            _ => {}
        }
        this.texts = texts
            .into_iter()
            .map(|(label, value)| (label, textarea(value, window, cx)))
            .collect();
        this._changed = this
            .select
            .as_ref()
            .map(|select| refresh_selection(select, window, cx));
        this
    }
    pub(super) fn fields(&self, mut form: Form, action: &WorkflowAction, cx: &App) -> Form {
        if let Some(picker) = &self.variable {
            form = form.child(picker.field("变量", "workflow-action-variable".into()));
        }
        if let Some(value) = &self.value {
            form = value.fields(
                form,
                self.variable
                    .as_ref()
                    .map_or(WorkflowValueType::Text, |picker| picker.kind(cx)),
                "固定值",
            );
        }
        if let Some(select) = &self.select {
            form = form.child(
                Field::new()
                    .label(if matches!(action, WorkflowAction::GetText { .. }) {
                        "获取来源"
                    } else {
                        "判断方式"
                    })
                    .child(Select::new(select)),
            );
        }
        if let Some(other) = &self.other {
            form = other.add_fields(form, "第二份文本来源", cx);
        }
        for (label, text) in &self.texts {
            form = form.child(
                Field::new()
                    .label(*label)
                    .child(Textarea::new(text).h(px(60.))),
            );
        }
        if let Some(number) = &self.number {
            form = form.child(
                Field::new()
                    .label("重复次数（1–100）")
                    .child(Input::new(number)),
            );
        }
        form
    }
    pub(super) fn finish(&self, action: &mut WorkflowAction, cx: &App) -> Result<(), String> {
        let text = |index: usize| self.texts[index].1.read(cx).value().to_string();
        let index = self
            .select
            .as_ref()
            .map_or(0, |select| selected(select, cx));
        match action {
            WorkflowAction::Concat {
                other, separator, ..
            } => {
                *other = self.other.as_ref().expect("concat binding").value(cx);
                *separator = text(0);
            }
            WorkflowAction::Split { separator, .. } => *separator = text(0),
            WorkflowAction::Join {
                variable_id,
                separator,
            } => {
                *variable_id = self.variable.as_ref().expect("list picker").required(cx)?;
                *separator = text(0);
            }
            WorkflowAction::Find { find, .. } => *find = text(0),
            WorkflowAction::Extract { start, end, .. } => {
                *start = text(0);
                *end = text(1);
            }
            WorkflowAction::GetText { source } => {
                *source = match index {
                    1 => WorkflowTextSource::CurrentClipboard,
                    2 => WorkflowTextSource::ForegroundSelection,
                    _ => WorkflowTextSource::InputHistory,
                }
            }
            WorkflowAction::SetVariable { variable_id, value }
            | WorkflowAction::IfVariable {
                variable_id,
                equals: value,
            } => {
                let picker = self.variable.as_ref().expect("variable picker");
                *variable_id = picker.required(cx)?;
                *value = self
                    .value
                    .as_ref()
                    .expect("typed value")
                    .value(picker.kind(cx), cx)?;
            }
            WorkflowAction::If {
                comparison, value, ..
            } => {
                *comparison = match index {
                    1 => TextComparison::NotEquals,
                    2 => TextComparison::Contains,
                    3 => TextComparison::IsEmpty,
                    _ => TextComparison::Equals,
                };
                *value = text(0);
            }
            WorkflowAction::Repeat { count } => {
                *count = self
                    .number
                    .as_ref()
                    .expect("repeat count")
                    .read(cx)
                    .value()
                    .trim()
                    .parse()
                    .map_err(|_| "重复次数必须为 1–100 的整数。")?;
                if !(1..=100).contains(count) {
                    return Err("重复次数必须为 1–100 的整数。".into());
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::IndexPath;
    use nxtools_extensions::workflow::WorkflowValue;
    #[gpui_kit::test]
    fn workflow_output_picker_filters_types_and_commits_selected_variable(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (_, window) = super::super::tests::mount(cx);
        window.update(|window, cx| {
            let text = WorkflowVariable {
                id: Uuid::new_v4(),
                name: "内容".into(),
                default: WorkflowValue::Text(String::new()),
            };
            let flag = WorkflowVariable {
                id: Uuid::new_v4(),
                name: "成功".into(),
                default: WorkflowValue::Boolean(false),
            };
            let action = WorkflowAction::GetText {
                source: WorkflowTextSource::InputHistory,
            };
            let form = OutputFields::new(&action, &[], &[text.clone(), flag.clone()], window, cx);
            let (_, success) = form
                .0
                .iter()
                .find(|(output, _)| *output == WorkflowOutput::Success)
                .expect("success output");
            assert_eq!(success.ids, [None, Some(flag.id), Some(success.create_id)]);
            let (_, content) = form
                .0
                .iter()
                .find(|(output, _)| *output == WorkflowOutput::Content)
                .expect("content output");
            assert_eq!(content.ids, [None, Some(text.id), Some(content.create_id)]);
            success.select.update(cx, |select, cx| {
                select.set_selected_index(Some(IndexPath::default().row(1)), window, cx)
            });
            assert_eq!(
                form.value(cx),
                [OutputMapping {
                    output: WorkflowOutput::Success,
                    variable_id: flag.id
                }]
            );
        });
    }
}
