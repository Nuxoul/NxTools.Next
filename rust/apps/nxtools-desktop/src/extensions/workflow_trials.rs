//! Application-owned trial identity; authoring never installs or enables a package.
use super::ExtensionApplication;
use gpui_kit::Context;
use nxtools_extensions::{
    InstalledPackage, InvocationIdentity, InvokeOutcome,
    workflow::{
        StepProgress, WorkflowDefinition, WorkflowEffectErrorCode, WorkflowError,
        WorkflowErrorCode, WorkflowInput, WorkflowRole, WorkflowRunResult, WorkflowRunStatus,
    },
};
use tokio::sync::watch;
use uuid::Uuid;

const TRIAL_EVENT_CAPACITY: usize = 256;

pub(crate) struct TrialLease {
    pub(crate) identity: InvocationIdentity,
    pub(crate) base: Option<InstalledPackage>,
    pub(crate) cancel: watch::Sender<bool>,
    pub(crate) role: WorkflowRole,
}
impl Drop for TrialLease {
    fn drop(&mut self) {
        let _ = self.cancel.send(true);
    }
}

pub(crate) enum TrialEvent {
    Step(StepProgress),
    Finished(Box<WorkflowRunResult>),
}

pub(crate) struct TrialHandle {
    pub(crate) cancel: watch::Sender<bool>,
    pub(crate) events: async_channel::Receiver<TrialEvent>,
}

#[derive(Clone)]
pub(crate) struct WorkflowInputItem {
    pub(crate) item_id: i64,
    pub(crate) text: String,
}
pub(crate) type WorkflowInputTask =
    tokio::task::JoinHandle<Result<Vec<WorkflowInputItem>, &'static str>>;

impl ExtensionApplication {
    pub(crate) fn workflow_input_items(
        &self,
        query: String,
        cx: &gpui_kit::App,
    ) -> Result<WorkflowInputTask, &'static str> {
        let service = self.service.as_ref().ok_or("历史查询通道不可用")?;
        let clipboard = self
            .clipboard
            .as_ref()
            .and_then(|owner| owner.upgrade())
            .ok_or("剪贴板历史不可用")?;
        let adapter = clipboard.read(cx).extension_adapter();
        Ok(service.executor().spawn(async move {
            let items = adapter.query(&query, 32).await.map_err(|_| "未能读取历史，请缩小搜索范围后重试")?;
            Ok(items.into_iter().filter_map(|item| match item.content {
                crate::clipboard::extension_adapter::ClipboardExtensionSnapshotContent::Text(text) => Some(WorkflowInputItem { item_id: item.item_id, text }),
                _ => None,
            }).collect())
        }))
    }

    pub(crate) fn workflow_step_label(&self, id: Uuid) -> Option<String> {
        let service = self.service.as_ref()?;
        let (identity, step) = service.runtime.workflow_progress(id)?;
        if !self.pending_manual.contains_key(&id)
            || !service.manual_effects.accepts_progress(&identity)
        {
            return None;
        }
        let total = self
            .packages
            .packages
            .iter()
            .find(|package| package.manifest.id == identity.package_id)?
            .manifest
            .handlers
            .iter()
            .find(|handler| handler.id == identity.handler_id)
            .and_then(|handler| match &handler.action {
                nxtools_extensions::DeclarativeAction::Workflow { definition } => {
                    Some(definition.steps.len())
                }
                _ => None,
            })?;
        let state = match step.state {
            nxtools_extensions::workflow::StepState::Pending => "等待执行",
            nxtools_extensions::workflow::StepState::Running => "执行中",
            nxtools_extensions::workflow::StepState::CleanupPending => "等待效果回执",
            nxtools_extensions::workflow::StepState::Completed => "已完成",
            nxtools_extensions::workflow::StepState::Skipped => "已跳过",
            nxtools_extensions::workflow::StepState::Failed => "失败",
            nxtools_extensions::workflow::StepState::Cancelled => "已取消",
        };
        Some(format!("步骤 {} / {} · {state}", step.index + 1, total))
    }

    #[cfg(test)]
    pub(crate) fn start_workflow_trial(
        &mut self,
        definition: WorkflowDefinition,
        input: String,
        source_item_id: Option<i64>,
        revision: u64,
        base: Option<InstalledPackage>,
        cx: &mut Context<Self>,
    ) -> Result<TrialHandle, &'static str> {
        self.start_workflow_trial_typed(
            definition,
            WorkflowInput::legacy(&input, source_item_id),
            revision,
            base,
            cx,
        )
    }

    pub(crate) fn start_workflow_trial_typed(
        &mut self,
        definition: WorkflowDefinition,
        input: WorkflowInput,
        revision: u64,
        base: Option<InstalledPackage>,
        cx: &mut Context<Self>,
    ) -> Result<TrialHandle, &'static str> {
        input.validate().map_err(|_| "试运行输入与接入类型不一致")?;
        definition
            .compile_for(input.role)
            .map_err(|_| "流程参数或步骤引用无效，请先修正")?;
        if self.pending_manual.len() >= 4 {
            return Err("调用繁忙，请稍后重试");
        }
        if base
            .as_ref()
            .is_some_and(|base| !self.packages.packages.iter().any(|package| package == base))
        {
            return Err("流程已变更，请重新打开编辑器");
        }
        let service = self.service.clone().ok_or("扩展运行通道不可用")?;
        let id = Uuid::new_v4();
        let identity = InvocationIdentity {
            run_id: Uuid::new_v4(),
            correlation_id: id,
            generation: revision,
            package_id: format!("draft.{}", id.simple()),
            handler_id: "trial".into(),
            content_hash: format!("draft-revision-{revision}"),
        };
        let (cancel, cancellation) = watch::channel(false);
        self.workflow_trials.insert(
            id,
            TrialLease {
                identity: identity.clone(),
                base: base.clone(),
                cancel: cancel.clone(),
                role: input.role,
            },
        );
        self.pending_manual
            .insert(id, (identity.package_id.clone(), cancel.clone()));
        self.begin_manual_run(
            id,
            identity.package_id.clone(),
            "功能草稿".into(),
            "试运行".into(),
        );
        self.workflow_sources.freeze_target(id);
        service.manual_effects.begin(
            id,
            &identity.package_id,
            &identity.handler_id,
            &identity.content_hash,
        );
        service.workflow_access.begin_trial(
            identity.clone(),
            input.role,
            base.clone(),
            cancellation.clone(),
        );
        // Loop progress can fill the queue. Only the authoritative terminal may use its last slot.
        let (events, receiver) = async_channel::bounded(TRIAL_EVENT_CAPACITY);
        let progress = events.clone();
        let runtime = service.runtime.clone();
        let result_identity = identity.clone();
        let access = service.workflow_access.clone();
        let task = service.executor().spawn(async move {
            let result = runtime
                .run_workflow_draft_with_context(
                    identity,
                    definition,
                    input,
                    base,
                    cancellation,
                    move |step| {
                        if progress.len() < TRIAL_EVENT_CAPACITY - 1 {
                            let _ = progress.try_send(TrialEvent::Step(step));
                        }
                    },
                )
                .await;
            access.finish_trial(id);
            result
        });
        cx.spawn(async move |this, cx| {
            let result = task.await.unwrap_or(Err(nxtools_extensions::RuntimeError::NativeUnavailable));
            let result = result.unwrap_or_else(|_| WorkflowRunResult {
                status: WorkflowRunStatus::Failed, outputs: Default::default(), receipts: Vec::new(), steps: Default::default(),
                variables: Default::default(),
                failures: Vec::new(), field_outputs: Default::default(), outcome: None,
                error: Some(WorkflowError { code: WorkflowErrorCode::Effect(WorkflowEffectErrorCode::Unavailable), step_id: None, field: None, native_code: None }),
            });
            let outcome = InvokeOutcome {
                identity: result_identity,
                status: match result.status { WorkflowRunStatus::Completed => "success", WorkflowRunStatus::CompletedWithFailures | WorkflowRunStatus::Failed => "error", WorkflowRunStatus::Cancelled => "cancelled" }.into(),
                value: serde_json::json!({"success":result.status == WorkflowRunStatus::Completed,"handled":true,"completed_with_failures":result.status == WorkflowRunStatus::CompletedWithFailures,"failure_count":result.failures.len(),"message": match result.status { WorkflowRunStatus::Completed => "草稿试运行完成", WorkflowRunStatus::CompletedWithFailures => "草稿试运行完成但含失败，请查看步骤结果", WorkflowRunStatus::Failed => "草稿试运行失败，请查看步骤结果", WorkflowRunStatus::Cancelled => "草稿试运行已停止" }}),
            };
            let _ = this.update(cx, |app, cx| {
                app.workflow_trials.remove(&id);
                app.finish_manual_run(id, Ok(outcome), cx);
            });
            let _ = events.send(TrialEvent::Finished(Box::new(result))).await;
        }).detach();
        cx.notify();
        Ok(TrialHandle {
            cancel,
            events: receiver,
        })
    }

    pub(super) fn trial_accepts(&self, identity: &InvocationIdentity) -> bool {
        self.workflow_trials
            .get(&identity.correlation_id)
            .is_some_and(|lease| {
                lease.identity == *identity
                    && !*lease.cancel.borrow()
                    && lease.base.as_ref().is_none_or(|base| {
                        self.packages.packages.iter().any(|package| package == base)
                    })
            })
    }

    pub(super) fn retire_stale_trials(&self) {
        for lease in self.workflow_trials.values() {
            if lease
                .base
                .as_ref()
                .is_some_and(|base| !self.packages.packages.iter().any(|package| package == base))
            {
                let _ = lease.cancel.send(true);
            }
        }
    }
}
