#[path = "workflow_editor/bindings.rs"]
mod bindings;
#[path = "workflow_editor/catalog.rs"]
mod catalog;
#[path = "workflow_editor/context_trial.rs"]
mod context_trial;
#[path = "workflow_editor/dialogs.rs"]
pub(super) mod dialogs;
#[path = "workflow_editor/expansion_parameters.rs"]
mod expansion_parameters;
#[path = "workflow_editor/history.rs"]
mod history;
#[path = "workflow_editor/host_parameters.rs"]
mod host_parameters;
#[path = "workflow_editor/procedure.rs"]
mod procedure;
#[path = "workflow_editor/registration.rs"]
pub(super) mod registration;
#[path = "workflow_editor/results.rs"]
mod results;
#[cfg(test)]
#[path = "workflow_editor/tests.rs"]
mod tests;
#[path = "workflow_editor/trial.rs"]
mod trial;
#[path = "workflow_editor/variables.rs"]
mod variables;
#[path = "workflow_editor/workbench.rs"]
mod workbench;

use gpui_kit::component::{
    Disableable as _, Sizable, Size, StyledExt as _,
    alert::Alert,
    button::Button,
    form::{Field, Form},
    input::{Input, InputState, Textarea, TextareaState},
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, SharedString, Styled as _, Subscription,
    Window, div, px,
};
use nxtools_extensions::{
    DeclarativeAction, Handler, InstalledPackage,
    workflow::{WorkflowDefinition, WorkflowDraft, WorkflowError, WorkflowInput, WorkflowRole},
};
use std::collections::HashSet;
use tokio::sync::watch;
use uuid::Uuid;

use crate::extensions::ExtensionApplication;
use procedure::ProcedureMenu;
use trial::Trial;

#[derive(Clone)]
pub(super) struct StarterSeed {
    pub(super) handler: Handler,
    pub(super) name: String,
    pub(super) description: String,
}

#[derive(Clone)]
pub(super) struct EditorRunRequest {
    pub definition: WorkflowDefinition,
    pub input: WorkflowInput,
    pub revision: u64,
}

pub(super) enum EditorEvent {
    Close,
    Run(EditorRunRequest),
    ActivateCandidate {
        item: nxtools_extensions::ProviderItem,
        revision: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InspectorMode {
    Entry,
    Step(Uuid),
    Result,
    #[cfg(debug_assertions)]
    Variables,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    definition: WorkflowDefinition,
    name: String,
    description: String,
    handler: Handler,
    selection: Vec<Uuid>,
}

pub(in crate::main_window) struct WorkflowEditor {
    application: Entity<ExtensionApplication>,
    package_id: String,
    expected_hash: Option<String>,
    draft: WorkflowDraft,
    registration: Handler,
    history: Vec<Snapshot>,
    future: Vec<Snapshot>,
    checkpoint: Snapshot,
    revision: u64,
    name: Entity<InputState>,
    description: Entity<TextareaState>,
    search: Entity<InputState>,
    step_filter: Entity<InputState>,
    variable_search: Entity<InputState>,
    palette_category: Option<&'static str>,
    inspector_mode: InspectorMode,
    highlighted_variable: Option<Uuid>,
    collapsed_blocks: HashSet<Uuid>,
    inline_step: Option<dialogs::InlineStep>,
    inline_undo_step: Option<Uuid>,
    inline_apply_scheduled: bool,
    trial_panel_open: bool,
    variable_selection: Option<Uuid>,
    variable_dialog: bool,
    close_after_run: Option<gpui_kit::AnyWindowHandle>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    anchor: Option<Uuid>,
    menu: Option<ProcedureMenu>,
    pub(super) dialog_open: bool,
    trial: Option<Trial>,
    saved: Snapshot,
    seeded_unpersisted: bool,
    pending_save: Option<(u64, Snapshot)>,
    operation_error: Option<String>,
    validation_error: Option<String>,
    _observers: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for WorkflowEditor {}

impl Drop for WorkflowEditor {
    fn drop(&mut self) {
        if let Some(cancel) = self.trial.as_ref().and_then(|trial| trial.cancel.as_ref()) {
            let _ = cancel.send(true);
        }
    }
}

impl WorkflowEditor {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn new(
        application: Entity<ExtensionApplication>,
        package: Option<InstalledPackage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_for_handler(application, package, None, window, cx)
    }

    pub(super) fn new_for_handler(
        application: Entity<ExtensionApplication>,
        package: Option<InstalledPackage>,
        handler_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_seed(application, package, handler_id, None, window, cx)
    }

    pub(super) fn new_with_seed(
        application: Entity<ExtensionApplication>,
        package: Option<InstalledPackage>,
        handler_id: Option<String>,
        starter: Option<StarterSeed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let seeded_unpersisted = package.is_none() && starter.is_some();
        let (package_id, expected_hash, saved) = if let Some(package) = package {
            let manifest = package.manifest;
            let handler = manifest
                .handlers
                .iter()
                .find(|handler| {
                    handler_id.as_ref().is_none_or(|id| handler.id == *id)
                        && workflow(&handler.action).is_some()
                })
                .cloned()
                .expect("validated workflow handler target");
            let definition = workflow(&handler.action).cloned().unwrap_or_default();
            (
                manifest.id,
                Some(package.content_hash),
                Snapshot {
                    definition,
                    name: manifest.name,
                    description: manifest.description,
                    handler,
                    selection: Vec::new(),
                },
            )
        } else if let Some(seed) = starter {
            let mut handler = seed.handler;
            handler.id = format!("starter-{}", Uuid::new_v4().simple());
            let definition = workflow(&handler.action).cloned().unwrap_or_default();
            (
                format!("workflow.{}", Uuid::new_v4().simple()),
                None,
                Snapshot {
                    definition,
                    name: seed.name,
                    description: seed.description,
                    handler,
                    selection: Vec::new(),
                },
            )
        } else {
            let handler = registration::default_handler(WorkflowRole::ClipboardAction);
            (
                format!("workflow.{}", Uuid::new_v4().simple()),
                None,
                Snapshot {
                    definition: WorkflowDefinition::default(),
                    name: "新功能".into(),
                    description: String::new(),
                    handler,
                    selection: Vec::new(),
                },
            )
        };
        let name = input(saved.name.clone(), window, cx);
        let description = dialogs::textarea(saved.description.clone(), window, cx);
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索组件（跨全部分类）…"));
        let step_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("筛选步骤或高亮关键字…"));
        let variable_search = cx.new(|cx| InputState::new(window, cx).placeholder("筛选变量…"));
        let validation_error = validate_for(&saved.definition, registration::role(&saved.handler));
        let observers = vec![
            cx.observe_in(&application, window, |editor, application, _, cx| {
                editor.observe_commit(application.read(cx));
                cx.notify();
            }),
            cx.observe(&name, |_, _, cx| cx.notify()),
            cx.observe(&description, |_, _, cx| cx.notify()),
            cx.observe(&search, |_, _, cx| cx.notify()),
            cx.observe(&step_filter, |_, _, cx| cx.notify()),
            cx.observe(&variable_search, |_, _, cx| cx.notify()),
        ];
        Self {
            application,
            package_id,
            expected_hash,
            draft: WorkflowDraft::new(saved.definition.clone()),
            registration: saved.handler.clone(),
            history: Vec::new(),
            future: Vec::new(),
            checkpoint: saved.clone(),
            revision: 0,
            name,
            description,
            search,
            step_filter,
            variable_search,
            palette_category: None,
            inspector_mode: InspectorMode::Entry,
            highlighted_variable: None,
            collapsed_blocks: HashSet::new(),
            inline_step: None,
            inline_undo_step: None,
            inline_apply_scheduled: false,
            trial_panel_open: false,
            variable_selection: None,
            focus: cx.focus_handle().tab_stop(true),
            scroll: ScrollHandle::new(),
            variable_dialog: false,
            close_after_run: None,
            anchor: None,
            menu: None,
            dialog_open: false,
            trial: None,
            saved,
            seeded_unpersisted,
            pending_save: None,
            operation_error: None,
            validation_error,
            _observers: observers,
        }
    }

    #[cfg(debug_assertions)]
    pub(in crate::main_window) fn initialize_visual_scene(
        &mut self,
        scene: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_visual_scene(scene, window, cx);
    }

    pub(super) fn package_id(&self) -> &str {
        &self.package_id
    }

    pub(super) fn handler_id(&self) -> &str {
        &self.registration.id
    }
    pub(super) fn authoring_revision(&self) -> u64 {
        (self.revision << 32).wrapping_add(self.draft.revision())
    }

    fn role(&self) -> WorkflowRole {
        registration::role(&self.registration)
    }

    pub(super) fn expected_hash(&self) -> Option<&str> {
        self.expected_hash.as_deref()
    }

    fn definition(&self) -> &WorkflowDefinition {
        self.draft.definition()
    }

    fn snapshot(&self, cx: &App) -> Snapshot {
        Snapshot {
            definition: self.definition().clone(),
            name: self.name.read(cx).value().trim().into(),
            description: self.description.read(cx).value().to_string(),
            selection: self.draft.selection().to_vec(),
            handler: self.current_handler(),
        }
    }

    pub(super) fn running(&self) -> bool {
        self.trial.as_ref().is_some_and(|trial| trial.active)
    }

    pub(super) fn locked(&self) -> bool {
        self.running() || self.pending_save.is_some()
    }

    fn dirty(&self, cx: &App) -> bool {
        self.seeded_unpersisted
            || self.definition() != &self.saved.definition
            || self.name.read(cx).value().trim() != self.saved.name
            || self.description.read(cx).value().as_ref() != self.saved.description
            || self.current_handler() != self.saved.handler
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.snapshot(cx);
        if snapshot != self.checkpoint {
            self.history.push(self.checkpoint.clone());
            if self.history.len() > 32 {
                self.history.remove(0);
            }
            self.future.clear();
            self.checkpoint = snapshot;
            self.revision = self.revision.wrapping_add(1);
        }
        self.operation_error = None;
        self.inline_undo_step = None;
        self.validation_error = validate_for(self.definition(), self.role());
        let steps = self.draft.definition();
        self.anchor = self
            .anchor
            .filter(|id| steps.steps.iter().any(|step| step.id == *id));
        self.variable_selection = self
            .variable_selection
            .filter(|id| steps.variables.iter().any(|variable| variable.id == *id));
        self.highlighted_variable = self
            .highlighted_variable
            .filter(|id| steps.variables.iter().any(|variable| variable.id == *id));
        self.collapsed_blocks
            .retain(|id| steps.steps.iter().any(|step| step.id == *id));
        if let InspectorMode::Step(id) = self.inspector_mode
            && !steps.steps.iter().any(|step| step.id == id)
        {
            self.inspector_mode = InspectorMode::Entry;
            self.inline_step = None;
        }
        cx.notify();
    }

    pub(super) fn step_uses_variable(
        step: &nxtools_extensions::workflow::WorkflowStep,
        variable_id: Uuid,
    ) -> (bool, bool) {
        use nxtools_extensions::workflow::{TextBinding, ValueBinding, WorkflowAction};
        let mut reads = step.action.bindings().any(|(_, binding)| {
            matches!(binding, TextBinding::Variable { variable_id: id } if *id == variable_id)
        });
        if let Some(ValueBinding::Variable { variable_id: id }) = step.action.value_binding()
            && *id == variable_id
        {
            reads = true;
        }
        let mut writes = step
            .outputs
            .iter()
            .any(|mapping| mapping.variable_id == variable_id);
        match &step.action {
            WorkflowAction::Join {
                variable_id: id, ..
            }
            | WorkflowAction::IfVariable {
                variable_id: id, ..
            } if *id == variable_id => reads = true,
            WorkflowAction::SetVariable {
                variable_id: id, ..
            }
            | WorkflowAction::BindVariable {
                variable_id: id, ..
            } if *id == variable_id => writes = true,
            _ => {}
        }
        (reads, writes)
    }

    pub(super) fn apply_starter_template(
        &mut self,
        mut template: Handler,
        name: String,
        description: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.locked() {
            return;
        }
        let Some(definition) = workflow(&template.action).cloned() else {
            return;
        };
        self.checkpoint = self.snapshot(cx);
        if self.expected_hash.is_some() {
            template.id = self.registration.id.clone();
        } else {
            template.id = format!("starter-{}", Uuid::new_v4().simple());
        }
        self.registration = template;
        self.draft = WorkflowDraft::new(definition);
        self.inline_step = None;
        self.inspector_mode = InspectorMode::Entry;
        self.name
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.description
            .update(cx, |input, cx| input.set_value(description, window, cx));
        self.changed(cx);
    }

    pub(super) fn variable_usage_counts(&self, variable_id: Uuid) -> (usize, usize) {
        use nxtools_extensions::workflow::{TextBinding, ValueBinding};
        let mut reads = 0;
        let mut writes = 0;
        let definition = self.definition();
        for step in &definition.steps {
            let (r, w) = Self::step_uses_variable(step, variable_id);
            reads += usize::from(r);
            writes += usize::from(w);
        }
        let result_reads = definition.result.bindings().into_iter().any(|binding| {
            matches!(binding, TextBinding::Variable { variable_id: id } if *id == variable_id)
        }) || definition
            .result
            .value_bindings()
            .into_iter()
            .any(|binding| {
                matches!(binding, ValueBinding::Variable { variable_id: id } if *id == variable_id)
            });
        reads += usize::from(result_reads);
        (reads, writes)
    }

    pub(super) fn clear_unused_variables(&mut self, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        let unused: Vec<Uuid> = self
            .definition()
            .variables
            .iter()
            .filter(|variable| self.variable_usage_counts(variable.id) == (0, 0))
            .map(|variable| variable.id)
            .collect();
        if unused.is_empty() {
            return;
        }
        self.checkpoint = self.snapshot(cx);
        let mut removed = false;
        for id in unused {
            if self.draft.delete_variable(id).is_ok() {
                removed = true;
            }
        }
        if removed {
            self.inline_step = None;
            self.changed(cx);
        }
    }

    pub(super) fn quick_create_and_bind_output(
        &mut self,
        step_id: Uuid,
        output: nxtools_extensions::workflow::WorkflowOutput,
        cx: &mut Context<Self>,
    ) {
        use nxtools_extensions::workflow::{OutputMapping, WorkflowValue, WorkflowVariable};
        if self.locked() || self.definition().variables.len() >= 64 {
            return;
        }
        let Some(mut step) = self
            .definition()
            .steps
            .iter()
            .find(|s| s.id == step_id)
            .cloned()
        else {
            return;
        };
        let base_name = expansion_parameters::suggested_output_variable_name(output);
        let mut candidate_name = base_name.to_owned();
        let mut suffix = 2_usize;
        while self
            .definition()
            .variables
            .iter()
            .any(|v| v.name.eq_ignore_ascii_case(&candidate_name))
        {
            candidate_name = format!("{base_name}{suffix}");
            suffix += 1;
        }
        let default = match output.value_type() {
            nxtools_extensions::workflow::WorkflowValueType::Text => {
                WorkflowValue::Text(String::new())
            }
            nxtools_extensions::workflow::WorkflowValueType::Boolean => {
                WorkflowValue::Boolean(false)
            }
            nxtools_extensions::workflow::WorkflowValueType::Number => WorkflowValue::Number(0),
            nxtools_extensions::workflow::WorkflowValueType::TextList => {
                WorkflowValue::TextList(Vec::new())
            }
        };
        let variable_id = Uuid::new_v4();
        let variable = WorkflowVariable {
            id: variable_id,
            name: candidate_name,
            default,
        };
        self.checkpoint = self.snapshot(cx);
        if self.draft.upsert_variable(variable).is_err() {
            return;
        }
        if let Some(existing) = step.outputs.iter_mut().find(|m| m.output == output) {
            existing.variable_id = variable_id;
        } else {
            step.outputs.push(OutputMapping {
                output,
                variable_id,
            });
        }
        if self.draft.update(step).is_ok() {
            self.variable_selection = Some(variable_id);
            self.inline_step = None;
            self.changed(cx);
        }
    }

    pub(super) fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_open {
            return;
        }
        if self.pending_save.is_some() {
            self.operation_error = Some("正在保存，请等待保存完成后关闭。".into());
            cx.notify();
            return;
        }
        if self.running() {
            if self.close_after_run.is_none() {
                self.confirm_stop_and_close(window, cx);
            }
        } else if self.dirty(cx) {
            self.confirm_discard(window, cx);
        } else {
            cx.emit(EditorEvent::Close);
        }
    }

    fn resume_close(&mut self, cx: &mut Context<Self>) {
        if self.running() || self.dialog_open {
            return;
        }
        let Some(handle) = self.close_after_run.take() else {
            return;
        };
        let editor = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = editor.update(cx, |editor, cx| editor.request_close(window, cx));
            });
        });
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.locked() || self.dialog_open || self.application.read(cx).busy {
            return;
        }
        self.apply_inline_step(false, cx);
        if let Some(error) = self
            .inline_step
            .as_ref()
            .and_then(|inline| inline.error.clone())
        {
            self.operation_error = Some(error);
            cx.notify();
            return;
        }
        let snapshot = self.snapshot(cx);
        let error = if snapshot.name.is_empty()
            || snapshot.name.len() > 256
            || snapshot.name.chars().any(char::is_control)
        {
            Some("功能名称必须为 1–256 字节，且不能包含控制字符。".into())
        } else if snapshot.description.len() > 4096 {
            Some("说明不能超过 4096 字节。".into())
        } else {
            self.validation_error.clone()
        };
        if let Some(error) = error {
            self.operation_error = Some(error);
            cx.notify();
            return;
        }
        self.operation_error = None;
        let application = self.application.clone();
        let package_id = self.package_id.clone();
        let expected_hash = self.expected_hash.clone();
        let expected_handler_id = expected_hash.as_ref().map(|_| self.handler_id().to_owned());
        let view = cx.weak_entity();
        self.pending_save = Some((application.read(cx).commit_revision, snapshot.clone()));
        cx.defer(move |cx| {
            if application.read(cx).busy {
                let _ = view.update(cx, |editor, cx| {
                    editor.pending_save = None;
                    editor.operation_error = Some("扩展正在处理另一项更改，请重试。".into());
                    cx.notify();
                });
                return;
            }
            application.update(cx, |app, cx| {
                app.save_workflow_handler(
                    package_id,
                    expected_hash,
                    expected_handler_id,
                    snapshot.name,
                    snapshot.description,
                    snapshot.handler,
                    cx,
                );
            });
        });
        cx.notify();
    }

    fn observe_commit(&mut self, app: &ExtensionApplication) {
        let Some((revision, _)) = self.pending_save.as_ref() else {
            return;
        };
        if app.busy || *revision == app.commit_revision {
            return;
        }
        let Some((_, submitted)) = self.pending_save.take() else {
            return;
        };
        let committed = app
            .last_commit
            .filter(|(operation, _, _)| *operation == "workflow");
        if let Some((_, true, applied)) = committed {
            let package = app.packages.packages.iter().find(|package| {
                let manifest = &package.manifest;
                manifest.id == self.package_id
                    && manifest.name == submitted.name
                    && manifest.description == submitted.description
                    && manifest
                        .handlers
                        .iter()
                        .any(|handler| handler == &submitted.handler)
            });
            if let Some(package) = package {
                self.expected_hash = Some(package.content_hash.clone());
                self.saved = submitted;
                self.seeded_unpersisted = false;
                self.operation_error =
                    (!applied).then(|| "已写入配置，但扩展运行时未能应用。".into());
                return;
            }
        }
        self.operation_error =
            Some("未确认已保存。草稿未丢失；如果原功能已更改，请返回并重新打开。".into());
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(trial) = self.trial.as_mut().filter(|trial| trial.active) {
            trial.stop_requested = true;
            if let Some(cancel) = &trial.cancel {
                let _ = cancel.send(true);
            }
            cx.notify();
        }
    }

    pub(super) fn begin_run(&mut self, cancel: watch::Sender<bool>, cx: &mut Context<Self>) {
        if let Some(trial) = self.trial.as_mut().filter(|trial| trial.active) {
            if trial.stop_requested {
                let _ = cancel.send(true);
            }
            trial.cancel = Some(cancel);
            cx.notify();
        } else {
            let _ = cancel.send(true);
        }
    }

    pub(super) fn reject_run(&mut self, reason: String, cx: &mut Context<Self>) {
        if let Some(trial) = self.trial.as_mut().filter(|trial| trial.active) {
            trial.active = false;
            self.trial_panel_open = true;
            trial.failure = Some(reason);
            cx.notify();
            self.resume_close(cx);
        }
    }
}

impl Render for WorkflowEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_inline_step(window, cx);
        self.render_workbench(window, cx)
    }
}

fn workflow(action: &DeclarativeAction) -> Option<&WorkflowDefinition> {
    match action {
        DeclarativeAction::Workflow { definition } => Some(definition),
        _ => None,
    }
}

fn button(id: impl Into<gpui_kit::ElementId>, label: &'static str) -> Button {
    Button::new(id)
        .label(label)
        .outline()
        .with_size(Size::Medium)
}

fn input(value: String, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).default_value(value))
}

fn effect_error_message(
    code: nxtools_extensions::workflow::WorkflowEffectErrorCode,
) -> &'static str {
    use nxtools_extensions::workflow::WorkflowEffectErrorCode as Effect;
    match code {
        Effect::Unavailable => "当前操作不可用，请检查对应功能是否已就绪",
        Effect::Busy => "操作正忙，请稍后重试",
        Effect::TimedOut => "操作超时，请稍后重试",
        Effect::Cancelled => "操作已取消",
        Effect::SourceUnavailable => "源记录或目标对象已不存在",
        Effect::EmptySelection => "未选择任何内容",
        Effect::Rejected => "输入内容不符合要求，已被拒绝",
        Effect::NativeFailed => "系统执行失败，请重试",
        Effect::StorageFailed => "保存结果失败，请检查存储后重试",
        Effect::Failed => "执行失败，请重试",
    }
}

pub(super) fn error_code_message(
    code: nxtools_extensions::workflow::WorkflowErrorCode,
) -> SharedString {
    use nxtools_extensions::workflow::WorkflowErrorCode as Code;
    match code {
        Code::UnsupportedVersion => "不支持此版本".into(),
        Code::TooManySteps => "最多可添加 64 个步骤".into(),
        Code::DuplicateStepId => "步骤标识重复".into(),
        Code::MissingProducer => "引用的步骤不存在".into(),
        Code::ForwardProducer => "只能引用前面的步骤".into(),
        Code::DisabledProducer => "引用的步骤已停用".into(),
        Code::NonTextProducer => "引用的步骤不输出文本".into(),
        Code::EmptyFind => "不能为空".into(),
        Code::TextTooLarge => "超出文本长度限制".into(),
        Code::BlankText => "不能只包含空白".into(),
        Code::NulText => "不能包含空字符".into(),
        Code::Effect(code) => effect_error_message(code).into(),
        Code::ProducerNotExecuted => {
            "引用的步骤在本次分支或循环中未执行，请改用有默认值的变量".into()
        }
        Code::EmptySeparator => "分隔符不能为空".into(),
        Code::EmptyDelimiter => "起始和结束标记不能为空".into(),
        Code::TooManyVariables => "最多可定义 64 个变量".into(),
        Code::DuplicateVariableId => "变量标识重复".into(),
        Code::BlankVariableName => "变量名称不能为空".into(),
        Code::DuplicateVariableName => "变量名称重复".into(),
        Code::MissingVariable => "引用的变量不存在".into(),
        Code::VariableTypeMismatch => "变量类型与输入或输出不匹配".into(),
        Code::TooManyListItems => "文本列表最多允许 1024 项".into(),
        Code::UnsupportedOutput => "此步骤不提供选定的输出".into(),
        Code::DuplicateOutputDestination => "一个步骤的每项输出和目标变量只能映射一次".into(),
        Code::DisabledControl => "结构节点不能单独停用".into(),
        Code::InvalidControl => "如果／否则／结束条件或重复／结束重复未正确配对".into(),
        Code::NestingLimit => "条件和循环最多嵌套 8 层".into(),
        Code::InvalidRepeatCount => "重复次数必须为 1–100".into(),
        Code::VisitLimit => "一次运行最多执行 4096 个步骤，请减少循环次数".into(),
        Code::InvalidUrlEncoding => "不是有效的 UTF-8 URL 编码".into(),
        Code::MissingOutput => "此步骤本次没有提供选定输出".into(),
        Code::IncompatibleContext => "上下文字段不适用于此入口或类型不匹配".into(),
        Code::MissingContext => "本次调用未提供此上下文字段".into(),
        Code::IncompatibleAction => "此操作不适用于当前入口".into(),
        Code::IncompatibleResult => "业务结果不适用于当前入口".into(),
        Code::InvalidResult => "业务结果无效，请检查必填项与类型".into(),
    }
}

fn error_message(definition: &WorkflowDefinition, error: WorkflowError) -> String {
    let step = error.step_id.and_then(|id| {
        definition
            .steps
            .iter()
            .enumerate()
            .find(|(_, step)| step.id == id)
    });
    let field = match error.field {
        Some("text") => "文本",
        Some("message") => "消息",
        Some("title") => "标题",
        Some("find") => "查找文字",
        Some("replace") => "替换文字",
        Some("name") => "步骤名称",
        Some("comment") => "备注",
        Some("steps") => "步骤",
        Some("version") => "版本",
        Some("id") => "步骤标识",
        Some(_) | None => "操作",
    };
    let reason = error_code_message(error.code);
    let native = error
        .native_code
        .map_or(String::new(), |code| format!("（系统错误 {code}）"));
    match step {
        Some((index, step)) => format!(
            "第 {} 步「{}」· {field}：{reason}{native}",
            index + 1,
            step.name
        ),
        None => format!("{field}：{reason}{native}"),
    }
}

fn validate_for(definition: &WorkflowDefinition, role: WorkflowRole) -> Option<String> {
    definition
        .compile_for(role)
        .err()
        .map(|error| error_message(definition, error))
}
