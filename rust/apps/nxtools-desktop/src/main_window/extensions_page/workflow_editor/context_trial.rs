use super::{
    EditorRunRequest, WorkflowEditor,
    bindings::default_value,
    dialogs::{actions, scroll_body},
    variables::{ValueFields, type_label},
};
use gpui_kit::component::{
    Sizable as _,
    alert::Alert,
    checkbox::Checkbox,
    dialog::Dialog,
    form::{Field, Form},
};
use gpui_kit::{App, Context, ParentElement as _, Styled as _, Window, div};
use nxtools_extensions::workflow::{
    ContextField, ContextFieldSchema, TextBinding, ValueBinding, WorkflowDefinition, WorkflowInput,
    WorkflowResultBinding, WorkflowRole, WorkflowValue, WorkflowValueType, context_schema,
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};
use uuid::Uuid;
struct SampleField {
    schema: ContextFieldSchema,
    value: ValueFields,
    present: Rc<Cell<bool>>,
}
struct Dependency {
    label: String,
    kind: WorkflowValueType,
    value: ValueFields,
}
struct TrialForm {
    role: WorkflowRole,
    fields: Vec<SampleField>,
    dependencies: Vec<Dependency>,
    definition: WorkflowDefinition,
    single: bool,
}
impl TrialForm {
    fn new(
        role: WorkflowRole,
        definition: WorkflowDefinition,
        single: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let fields = context_schema(role)
            .into_iter()
            .map(|schema| {
                let default = match schema.field {
                    ContextField::ClipboardKind => WorkflowValue::Text("text".into()),
                    ContextField::KeywordMode => {
                        WorkflowValue::Boolean(role == WorkflowRole::QuickLaunchCommand)
                    }
                    _ => default_value(schema.value_type),
                };
                SampleField {
                    present: Rc::new(Cell::new(
                        !schema.optional || schema.field == ContextField::ClipboardText,
                    )),
                    value: ValueFields::new(&default, window, cx),
                    schema,
                }
            })
            .collect();
        let mut dependencies = Vec::new();
        if single && let Some(step) = definition.steps.first() {
            for (field, binding) in step.action.bindings() {
                if matches!(
                    binding,
                    TextBinding::Step { .. } | TextBinding::StepOutput { .. }
                ) {
                    dependencies.push(Dependency {
                        label: format!("{field} · 显式替代步骤输出"),
                        kind: WorkflowValueType::Text,
                        value: ValueFields::new(
                            &default_value(WorkflowValueType::Text),
                            window,
                            cx,
                        ),
                    });
                }
            }
            if let Some(ValueBinding::StepOutput { output, .. }) = step.action.value_binding() {
                let kind = output.value_type();
                dependencies.push(Dependency {
                    label: "类型化依赖 · 显式替代步骤输出".into(),
                    kind,
                    value: ValueFields::new(&default_value(kind), window, cx),
                });
            }
        }
        Self {
            role,
            definition,
            single,
            fields,
            dependencies,
        }
    }
    fn fields(&self) -> Form {
        let mut form = Form::new().child(Field::new().description("填写入口样本；使用正式入口的类型校验。不订阅事件、不安装功能、不创建下载任务。记录／任务 ID 请使用示例数据或明确选定对象。"));
        for (index, f) in self.fields.iter().enumerate() {
            if f.schema.optional {
                let present = f.present.clone();
                form = form.child(
                    Field::new().child(
                        Checkbox::new(("workflow-sample-present", index))
                            .label(format!("提供 {}", f.schema.label))
                            .checked(present.get())
                            .on_change(move |v, window, _| {
                                present.set(*v);
                                window.refresh();
                            }),
                    ),
                );
            }
            if f.present.get() {
                form = form.child(
                    Field::new()
                        .label(format!(
                            "{} · {}",
                            f.schema.label,
                            type_label(f.schema.value_type)
                        ))
                        .description(if f.schema.field == ContextField::ClipboardKind {
                            "类型填写 text、files 或 image；图片只提供尺寸。"
                        } else {
                            "本次调用的只读快照；当前状态查询由步骤显式执行。"
                        })
                        .child(f.value.fields(Form::new(), f.schema.value_type, "样本值")),
                );
            }
        }
        for d in &self.dependencies {
            form = form.child(
                Field::new()
                    .label(d.label.clone())
                    .description("只使用此处输入，不运行上游，不使用上次试运行值。")
                    .child(d.value.fields(Form::new(), d.kind, "依赖值")),
            );
        }
        form
    }
    fn finish(&self, revision: u64, cx: &App) -> Result<EditorRunRequest, String> {
        let fields = self
            .fields
            .iter()
            .filter(|f| f.present.get())
            .map(|f| {
                f.value
                    .value(f.schema.value_type, cx)
                    .map(|v| (f.schema.field, v))
            })
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        let input = input_from_fields(self.role, &fields)?;
        let mut definition = self.definition.clone();
        if self.single {
            let mut values = self.dependencies.iter();
            if let Some(step) = definition.steps.first_mut() {
                for binding in step.action.bindings_mut() {
                    if matches!(
                        binding,
                        TextBinding::Step { .. } | TextBinding::StepOutput { .. }
                    ) {
                        let d = values.next().ok_or("请提供每个步骤依赖的测试值。")?;
                        let WorkflowValue::Text(value) = d.value.value(d.kind, cx)? else {
                            return Err("文本依赖类型不匹配。".into());
                        };
                        *binding = TextBinding::Literal { value };
                    }
                }
                if let Some(binding @ ValueBinding::StepOutput { .. }) =
                    step.action.value_binding_mut()
                {
                    let d = values.next().ok_or("请提供类型化依赖值。")?;
                    *binding = ValueBinding::Literal {
                        value: d.value.value(d.kind, cx)?,
                    };
                }
            }
        }
        definition
            .compile_for(self.role)
            .map_err(|e| super::error_message(&definition, e))?;
        Ok(EditorRunRequest {
            definition,
            input,
            revision,
        })
    }
}
pub(super) fn input_from_fields(
    role: WorkflowRole,
    fields: &BTreeMap<ContextField, WorkflowValue>,
) -> Result<WorkflowInput, String> {
    use ContextField as F;
    let get = |field| {
        fields.get(&field).map_or(Value::Null, |v| match v {
            WorkflowValue::Text(v) => json!(v),
            WorkflowValue::Boolean(v) => json!(v),
            WorkflowValue::Number(v) => json!(v),
            WorkflowValue::TextList(v) => json!(v),
        })
    };
    let host = match role {
        WorkflowRole::ClipboardAction => {
            json!({"selection": {"item_id":get(F::ClipboardItemId), "kind":get(F::ClipboardKind), "text":get(F::ClipboardText), "paths":get(F::ClipboardPaths), "width":get(F::ClipboardWidth), "height":get(F::ClipboardHeight)}})
        }
        WorkflowRole::ClipboardCommitted => {
            json!({"item_id":get(F::ClipboardItemId), "kind":get(F::ClipboardKind)})
        }
        WorkflowRole::DownloadAction => json!({"task_ids":get(F::DownloadTaskIds)}),
        WorkflowRole::DownloadCreated
        | WorkflowRole::DownloadCompleted
        | WorkflowRole::DownloadFailed => {
            json!({"task_id":get(F::DownloadTaskId), "status":get(F::DownloadStatus), "generation":get(F::EventGeneration), "sequence":get(F::EventSequence)})
        }
        WorkflowRole::QuickLaunchCommand | WorkflowRole::QuickLaunchProvider => {
            json!({"query":get(F::Query), "keyword":get(F::KeywordMode)})
        }
        WorkflowRole::ToolsAction => json!({"input":get(F::ManualText)}),
        WorkflowRole::DownloadResolve => {
            let names = fields.get(&F::DownloadHeaderNames);
            let values = fields.get(&F::DownloadHeaderValues);
            let headers = match (names, values) {
                (Some(WorkflowValue::TextList(names)), Some(WorkflowValue::TextList(values)))
                    if names.len() == values.len() =>
                {
                    names
                        .iter()
                        .zip(values)
                        .map(|(name, value)| json!({"name":name,"value":value}))
                        .collect::<Vec<_>>()
                }
                _ => return Err("请求头名称和值必须是一一对应的文本列表。".into()),
            };
            json!({"original_url":get(F::DownloadOriginalUrl), "stage":get(F::DownloadStage), "request":{"source_url":get(F::DownloadCurrentUrl), "save_directory":get(F::DownloadSaveDirectory), "file_name":get(F::DownloadFileName), "headers":headers, "cookie":get(F::DownloadCookie), "referrer":get(F::DownloadReferrer), "source_page":if fields.contains_key(&F::DownloadSourcePageUrl) { json!({"url":get(F::DownloadSourcePageUrl),"title":get(F::DownloadSourcePageTitle)}) } else { Value::Null }}})
        }
    };
    WorkflowInput::from_host(role, &host)
        .map_err(|error| format!("入口样本无效：{}", super::error_code_message(error.code)))
}
impl WorkflowEditor {
    pub(super) fn open_context_test(
        &mut self,
        step_id: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.locked() || self.dialog_open {
            return;
        }
        let mut definition = self.definition().clone();
        let role = self.role();
        if let Some(id) = step_id {
            definition.steps.retain(|s| s.id == id && s.enabled);
            if definition.steps.is_empty() {
                return;
            }
            definition.result = match role {
                WorkflowRole::DownloadResolve => WorkflowResultBinding::NotHandled,
                WorkflowRole::QuickLaunchCommand | WorkflowRole::QuickLaunchProvider => {
                    WorkflowResultBinding::Candidates { items: Vec::new() }
                }
                _ => WorkflowResultBinding::Action,
            };
        }
        let revision = self.authoring_revision();
        self.open_dialog(window, cx, move |view, window, cx| { let fields = Rc::new(TrialForm::new(role, definition, step_id.is_some(), window, cx)); let error = Rc::new(RefCell::new(None::<String>)); move |dialog: Dialog, window: &mut Window, _: &mut App| {
            let accepted = fields.clone(); let view = view.clone(); let error_ok = error.clone();
            dialog.title(if step_id.is_some() { "测试单步 · 入口样本与显式依赖" } else { "测试流程 · 入口样本" }).child(scroll_body("workflow-context-trial", window).child(div().mb_2().child("操作步骤会实际执行；停止不撤回已应用的写入。候选仅计算，需另行显式激活动作。")).child(fields.fields())).footer(div().flex().flex_col().children(error.borrow().clone().map(|e| Alert::error("workflow-context-trial-error", e).small())).child(actions("workflow-context-trial-start", "开始测试", "workflow-context-trial-cancel", "取消"))).on_ok(move |_, window, cx| {
                match accepted.finish(revision, cx) { Ok(request) => view.update(cx, |editor, cx| editor.request_run(request, cx)).unwrap_or(false), Err(e) => { *error_ok.borrow_mut() = Some(e); window.refresh(); false } }
            })
        }});
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workflow_all_ten_samples_use_the_production_input_decoder() {
        for role in WorkflowRole::ALL {
            let mut fields = context_schema(role)
                .into_iter()
                .filter(|s| !s.optional)
                .map(|s| (s.field, default_value(s.value_type)))
                .collect::<BTreeMap<_, _>>();
            use ContextField as F;
            for field in [F::ClipboardItemId, F::EventGeneration, F::EventSequence] {
                if fields.contains_key(&field) {
                    fields.insert(field, WorkflowValue::Number(42));
                }
            }
            if fields.contains_key(&F::ClipboardKind) {
                fields.insert(F::ClipboardKind, WorkflowValue::Text("text".into()));
            }
            if role == WorkflowRole::ClipboardAction {
                fields.insert(
                    F::ClipboardText,
                    WorkflowValue::Text("isolated sample".into()),
                );
            }
            let task = "11111111-1111-4111-8111-111111111111";
            if fields.contains_key(&F::DownloadTaskId) {
                fields.insert(F::DownloadTaskId, WorkflowValue::Text(task.into()));
                fields.insert(F::DownloadStatus, WorkflowValue::Text("completed".into()));
            }
            if role == WorkflowRole::DownloadAction {
                fields.insert(
                    F::DownloadTaskIds,
                    WorkflowValue::TextList(vec![task.into()]),
                );
            }
            if role == WorkflowRole::DownloadResolve {
                fields.insert(
                    F::DownloadOriginalUrl,
                    WorkflowValue::Text("https://example.invalid/start".into()),
                );
                fields.insert(
                    F::DownloadCurrentUrl,
                    WorkflowValue::Text("https://example.invalid/current".into()),
                );
                fields.insert(
                    F::DownloadSaveDirectory,
                    WorkflowValue::Text("C:\\fixture".into()),
                );
            }
            let input = input_from_fields(role, &fields).expect("typed sample decodes");
            assert_eq!(input.role, role);
            input.validate().expect("production input validation");
            assert_eq!(input.fields, fields);
        }
    }
    #[test]
    fn workflow_resolver_sample_rejects_unpaired_header_values() {
        let fields = [
            (
                ContextField::DownloadHeaderNames,
                WorkflowValue::TextList(vec!["X-Fixture".into()]),
            ),
            (
                ContextField::DownloadHeaderValues,
                WorkflowValue::TextList(Vec::new()),
            ),
        ]
        .into_iter()
        .collect();
        assert!(input_from_fields(WorkflowRole::DownloadResolve, &fields).is_err());
    }
}

#[cfg(test)]
mod single_step_tests {
    use super::super::catalog::{Catalog as _, Kind};
    use super::*;
    #[gpui_kit::test]
    fn workflow_single_step_typed_dependency_uses_only_the_explicit_sample(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let (_, window) = super::super::tests::mount(cx);
        window.update(|window, cx| {
            let mut step = Kind::JoinValues.fresh();
            step.action = nxtools_extensions::workflow::WorkflowAction::JoinValues {
                items: ValueBinding::StepOutput {
                    step_id: Uuid::new_v4(),
                    output: nxtools_extensions::workflow::WorkflowOutput::Items,
                },
                separator: " / ".into(),
            };
            let definition = WorkflowDefinition {
                steps: vec![step],
                ..Default::default()
            };
            let mut form = TrialForm::new(
                WorkflowRole::ToolsAction,
                definition.clone(),
                true,
                window,
                cx,
            );
            assert_eq!(form.dependencies.len(), 1);
            form.dependencies[0].value = ValueFields::new(
                &WorkflowValue::TextList(vec!["one".into(), "two".into()]),
                window,
                cx,
            );
            let request = form.finish(7, cx).expect("explicit typed dependency");
            assert_eq!(request.definition.steps.len(), 1);
            assert_eq!(
                request.definition.steps[0].action.value_binding(),
                Some(&ValueBinding::Literal {
                    value: WorkflowValue::TextList(vec!["one".into(), "two".into()])
                })
            );
            assert!(matches!(
                definition.steps[0].action.value_binding(),
                Some(ValueBinding::StepOutput { .. })
            ));
            assert_eq!(request.input.role, WorkflowRole::ToolsAction);
        });
    }
}
