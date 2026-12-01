//! Saved and draft built-in Workflows share execution slots and the production effect boundary.
use super::*;
use crate::workflow::{
    MAX_TEXT_BYTES, StepProgress, WorkflowDefinition, WorkflowEffect, WorkflowEffectError,
    WorkflowEffectErrorCode, WorkflowEffectFuture, WorkflowEffects, WorkflowPlan, WorkflowReceipt,
    WorkflowRunResult, WorkflowRunStatus, WorkflowTextFuture, WorkflowTextResult,
    WorkflowTextSource,
};
use crate::workflow::{
    WorkflowClipboardContent, WorkflowClipboardItem, WorkflowDownloadTask, WorkflowHostFuture,
    WorkflowHostOperation, WorkflowInput, WorkflowOutcome, WorkflowRole,
};
use serde_json::json;

pub(super) fn is_builtin_workflow(package: &InstalledPackage, handler: &crate::Handler) -> bool {
    package.manifest.runtime.is_none()
        && WorkflowRole::from_entry(&handler.feature, &handler.entry).is_some()
        && matches!(handler.action, DeclarativeAction::Workflow { .. })
}

// Not a legal manifest ID; fresh drafts share one per-package slot without colliding with saved IDs.
const DRAFT_SLOT: &str = "workflow:draft";

enum WorkflowOrigin {
    Saved(InstalledPackage),
    Draft(Option<InstalledPackage>),
}
impl WorkflowOrigin {
    fn check_current(&self, runtime: &ExtensionRuntime) -> Result<(), RuntimeError> {
        match self {
            Self::Saved(package) => runtime.registered_current(package),
            Self::Draft(Some(base)) => {
                let registry = runtime
                    .0
                    .registry
                    .read()
                    .map_err(|_| RuntimeError::NativeUnavailable)?;
                ExtensionRuntime::check_package_snapshot(&registry, base)
            }
            Self::Draft(None) => Ok(()),
        }
    }

    fn slot_key(&self) -> &str {
        match self {
            Self::Saved(package) | Self::Draft(Some(package)) => &package.manifest.id,
            Self::Draft(None) => DRAFT_SLOT,
        }
    }
}

struct WorkflowInvocation {
    identity: InvocationIdentity,
    origin: WorkflowOrigin,
    causality: Causality,
    plan: WorkflowPlan,
    input: WorkflowInput,
    source_item_id: Option<i64>,
    caller_cancel: watch::Receiver<bool>,
    accepted: Instant,
}

// Only runs holding an execution slot can publish. Script frames never enter this hub.
pub(super) struct WorkflowProgressHub {
    steps: Mutex<HashMap<Uuid, (InvocationIdentity, StepProgress)>>,
    changed: watch::Sender<u64>,
}
impl Default for WorkflowProgressHub {
    fn default() -> Self {
        Self {
            steps: Default::default(),
            changed: watch::channel(0).0,
        }
    }
}
impl WorkflowProgressHub {
    fn report(&self, identity: &InvocationIdentity, step: StepProgress) {
        if let Ok(mut steps) = self.steps.lock() {
            steps.insert(identity.run_id, (identity.clone(), step));
        }
        self.changed
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    pub(super) fn retire(&self, run: Uuid) {
        if self
            .steps
            .lock()
            .is_ok_and(|mut steps| steps.remove(&run).is_some())
        {
            self.changed
                .send_modify(|revision| *revision = revision.wrapping_add(1));
        }
    }
}

impl ExtensionRuntime {
    /// Typed saved invocation; the Handler remains authoritative for role and registration.
    /// Reuses the checked saved path and its existing admission/cancellation/cleanup lane.
    pub async fn invoke_current_workflow_with_context(
        &self,
        mut request: InvokeRequest,
        expected_content_hash: &str,
        input: WorkflowInput,
    ) -> Result<InvokeOutcome, RuntimeError> {
        let package = self.package(&request)?;
        let handler = package
            .manifest
            .handlers
            .iter()
            .find(|handler| handler.id == request.handler_id)
            .ok_or(RuntimeError::HandlerUnavailable)?;
        if WorkflowRole::from_entry(&handler.feature, &handler.entry) != Some(input.role)
            || input.source == crate::workflow::WorkflowInputSource::ExplicitTrial
        {
            return Err(RuntimeError::HandlerUnavailable);
        }
        request.context = input
            .host_context()
            .map_err(|_| RuntimeError::HandlerUnavailable)?;
        self.invoke_current_workflow(request, expected_content_hash)
            .await
    }
    pub fn subscribe_workflow_progress(&self) -> watch::Receiver<u64> {
        self.0.workflow_progress.changed.subscribe()
    }

    /// Latest typed step state for an active, still-current saved invocation.
    pub fn workflow_progress(
        &self,
        correlation_id: Uuid,
    ) -> Option<(InvocationIdentity, StepProgress)> {
        let progress = self
            .0
            .workflow_progress
            .steps
            .lock()
            .ok()?
            .values()
            .find(|(identity, _)| identity.correlation_id == correlation_id)?
            .clone();
        let registry = self.0.registry.read().ok()?;
        let active = self.0.active.lock().ok()?;
        let package = active
            .get(&progress.0.run_id)?
            .snapshot
            .as_ref()?
            .snapshot()
            .ok()?;
        Self::check_registered_package(&registry, &package).ok()?;
        Some(progress)
    }

    pub(super) async fn invoke_workflow(
        &self,
        request: InvokeRequest,
        package: InstalledPackage,
        handler: crate::Handler,
        plan: WorkflowPlan,
        accepted: Instant,
    ) -> Result<InvokeOutcome, RuntimeError> {
        let role = WorkflowRole::from_entry(&handler.feature, &handler.entry)
            .ok_or(RuntimeError::HandlerUnavailable)?;
        let input = WorkflowInput::from_host(role, &request.context)
            .map_err(|_| RuntimeError::HandlerUnavailable)?;
        // Preserve legacy selected-text eligibility; richer selections use direct context fields.
        if role == WorkflowRole::ClipboardAction
            && request.context["selection"]["kind"]
                .as_str()
                .unwrap_or("text")
                == "text"
            && (input.text.trim().is_empty() || input.text.contains('\0'))
        {
            return Err(RuntimeError::HandlerUnavailable);
        }
        self.invoke_workflow_input(request, package, handler, plan, input, accepted)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn invoke_workflow_input(
        &self,
        request: InvokeRequest,
        package: InstalledPackage,
        handler: crate::Handler,
        plan: WorkflowPlan,
        input: WorkflowInput,
        accepted: Instant,
    ) -> Result<InvokeOutcome, RuntimeError> {
        let batches = request.batches.clone();
        let source_item_id = input.source_item_id();
        let identity = Self::invocation_identity(&request, &package, &handler);
        let causality = request
            .causality
            .enter(&package.manifest.id, &handler.id)
            .map_err(|_| RuntimeError::HandlerUnavailable)?;
        let run = WorkflowInvocation {
            identity: identity.clone(),
            origin: WorkflowOrigin::Saved(package),
            causality,
            plan,
            input,
            source_item_id,
            caller_cancel: request.cancellation,
            accepted,
        };
        let result = self.execute_workflow(run, |_| {}).await?;
        if result.status == WorkflowRunStatus::Completed
            && let (Some(sender), Some(WorkflowOutcome::Candidates(items))) =
                (batches, result.outcome.as_ref())
        {
            sender
                .try_send((
                    identity.clone(),
                    InvocationNotice::ResultBatch {
                        sequence: 1,
                        replace: true,
                        items: items.clone(),
                    },
                ))
                .map_err(|_| RuntimeError::QueueFull)?;
        }
        Ok(workflow_outcome(identity, result))
    }

    /// Run an explicit editor trial without installing or enabling a package. The application
    /// owns effect authorization for this exact trial identity and receives the full typed result.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_workflow_draft(
        &self,
        identity: InvocationIdentity,
        definition: WorkflowDefinition,
        input: String,
        source_item_id: Option<i64>,
        base: Option<InstalledPackage>,
        cancellation: watch::Receiver<bool>,
        progress: impl Fn(StepProgress) + Send + Sync + 'static,
    ) -> Result<WorkflowRunResult, RuntimeError> {
        self.run_workflow_draft_with_context(
            identity,
            definition,
            WorkflowInput::legacy(&input, source_item_id),
            base,
            cancellation,
            progress,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn run_workflow_draft_with_context(
        &self,
        identity: InvocationIdentity,
        definition: WorkflowDefinition,
        input: WorkflowInput,
        base: Option<InstalledPackage>,
        cancellation: watch::Receiver<bool>,
        progress: impl Fn(StepProgress) + Send + Sync + 'static,
    ) -> Result<WorkflowRunResult, RuntimeError> {
        let accepted = Instant::now();
        if identity.handler_id != "trial"
            || identity.run_id.is_nil()
            || identity
                .package_id
                .strip_prefix("draft.")
                .and_then(|id| Uuid::parse_str(id).ok())
                .is_none_or(|id| id.is_nil())
            || identity.content_hash != format!("draft-revision-{}", identity.generation)
            || input.validate().is_err()
        {
            return Err(RuntimeError::HandlerUnavailable);
        }
        let causality = Causality::root(identity.correlation_id)
            .enter(&identity.package_id, &identity.handler_id)
            .map_err(|_| RuntimeError::HandlerUnavailable)?;
        let plan = definition
            .compile_for(input.role)
            .map_err(|_| RuntimeError::HandlerUnavailable)?;
        let step_ids: Vec<_> = definition.steps.into_iter().map(|step| step.id).collect();
        let run = WorkflowInvocation {
            identity,
            origin: WorkflowOrigin::Draft(base),
            causality,
            plan,
            input: input.clone(),
            source_item_id: input.source_item_id(),
            caller_cancel: cancellation,
            accepted,
        };
        match self.execute_workflow(run, progress).await {
            Err(RuntimeError::Cancelled) => Ok(WorkflowRunResult {
                status: WorkflowRunStatus::Cancelled,
                outputs: Default::default(),
                variables: Default::default(),
                receipts: Vec::new(),
                steps: step_ids
                    .into_iter()
                    .map(|id| (id, crate::workflow::StepState::Pending))
                    .collect(),
                error: None,
                failures: Vec::new(),
                field_outputs: Default::default(),
                outcome: None,
            }),
            result => result,
        }
    }

    async fn execute_workflow(
        &self,
        run: WorkflowInvocation,
        progress: impl Fn(StepProgress) + Send + Sync + 'static,
    ) -> Result<WorkflowRunResult, RuntimeError> {
        let WorkflowInvocation {
            identity,
            origin,
            causality,
            plan,
            input,
            source_item_id,
            mut caller_cancel,
            accepted,
        } = run;
        let (cancel, mut local_cancel) = watch::channel(false);
        let context = HostContext {
            identity,
            feature: input.role.entry().0.into(),
            entry: input.role.entry().1.into(),
            causality,
            cancellation: local_cancel.clone(),
            blobs: None,
        };
        let saved = matches!(&origin, WorkflowOrigin::Saved(_));
        if let WorkflowOrigin::Saved(package) = &origin {
            if !package.manifest.settings_ready(&package.settings) {
                return Err(RuntimeError::InvalidSettings);
            }
            self.check_required_methods(package, &context)?;
        }
        let semaphore = self.package_slots(origin.slot_key())?;
        let identity = &context.identity;
        let root_id = context.causality.root_id;
        let run_id = identity.run_id;
        match &origin {
            WorkflowOrigin::Saved(package) => {
                self.register_run(run_id, RunPackage::new(package.clone()), cancel.clone())?
            }
            WorkflowOrigin::Draft(base) => {
                self.register_workflow_draft(run_id, base.as_ref(), cancel.clone())?
            }
        }
        let active = ActiveGuard {
            runtime: self.clone(),
            run_id,
        };
        tracing::info!(event = "extension.workflow.accepted", correlation_id = %identity.correlation_id, %root_id, %run_id, generation = identity.generation, draft = !saved);

        let mut terminal = WorkflowTerminal {
            correlation_id: identity.correlation_id,
            root_id,
            run_id,
            accepted,
            status: WorkflowRunStatus::Cancelled,
        };
        if self.0.stopped.load(Ordering::Acquire) {
            return Err(RuntimeError::Cancelled);
        }
        let slots = tokio::select! {
            biased;
            () = wait_for_cancel(&mut caller_cancel) => return Err(RuntimeError::Cancelled),
            () = wait_for_cancel(&mut local_cancel) => return Err(RuntimeError::Cancelled),
            slots = self.execution_slots(semaphore) => slots,
        }
        .inspect_err(|_| terminal.status = WorkflowRunStatus::Failed)?;
        origin.check_current(self).map_err(|error| {
            if *local_cancel.borrow() {
                RuntimeError::Cancelled
            } else {
                error
            }
        })?;

        // Once running, the task owns both permits and active registration through actual
        // effect completion, including when its caller stops awaiting the result.
        let _cancel_on_drop = CancelOnDrop(cancel.clone());
        let runtime = self.clone();
        let task = tokio::spawn(async move {
            let _slots = slots;
            let _active = active;
            let mut terminal = terminal;
            terminal.status = WorkflowRunStatus::Failed;
            tracing::info!(event = "extension.workflow.started", correlation_id = %context.identity.correlation_id, %root_id, %run_id, elapsed_ms = accepted.elapsed().as_millis());
            let effects = RuntimeEffects {
                runtime: &runtime,
                origin: &origin,
                context: &context,
                source_item_id,
            };
            let mut result = {
                let logged_states = Mutex::new(std::collections::HashSet::new());
                let run = plan.run_with_context(&input, &effects, local_cancel.clone(), |step| {
                    if logged_states.lock().is_ok_and(|mut logged| logged.insert((step.step_id, step.state as u8))) {
                        tracing::debug!(event = "extension.workflow.step", correlation_id = %context.identity.correlation_id, %root_id, %run_id, step_id = %step.step_id, kind = step.kind.as_str(), state = ?step.state, elapsed_ms = step.elapsed.as_millis());
                    }
                    if saved {
                        runtime.0.workflow_progress.report(&context.identity, step);
                    }
                    progress(step);
                });
                tokio::pin!(run);
                tokio::select! {
                    biased;
                    () = wait_for_cancel(&mut caller_cancel) => {
                        let _ = cancel.send(true);
                        run.await
                    }
                    result = &mut run => result,
                }
            };
            // Publication may invalidate a run after an admitted effect commits. Retire its
            // success, not the durable/applied receipt.
            if origin.check_current(&runtime).is_err()
                || runtime.0.stopped.load(Ordering::Acquire)
                || *local_cancel.borrow()
                || *caller_cancel.borrow()
            {
                result.status = WorkflowRunStatus::Cancelled;
                result.outcome = None;
            }
            terminal.status = result.status;
            result
        });
        task.await.map_err(|_| RuntimeError::NativeUnavailable)
    }

    fn register_workflow_draft(
        &self,
        run_id: Uuid,
        base: Option<&InstalledPackage>,
        cancel: watch::Sender<bool>,
    ) -> Result<(), RuntimeError> {
        // Keep the original publication lock order, and register against the base rather than
        // the ephemeral trial ID. A disabled base is valid for an explicit editor trial.
        let registry = self
            .0
            .registry
            .read()
            .map_err(|_| RuntimeError::NativeUnavailable)?;
        if let Some(base) = base {
            Self::check_package_snapshot(&registry, base)?;
        }
        let mut active = self
            .0
            .active
            .lock()
            .map_err(|_| RuntimeError::NativeUnavailable)?;
        if active.contains_key(&run_id) {
            return Err(RuntimeError::Stale);
        }
        active.insert(
            run_id,
            ActiveRun {
                package: base
                    .map_or(DRAFT_SLOT, |package| package.manifest.id.as_str())
                    .to_owned(),
                cancel,
                snapshot: base.cloned().map(RunPackage::new),
            },
        );
        Ok(())
    }
}

struct WorkflowTerminal {
    correlation_id: Uuid,
    root_id: Uuid,
    run_id: Uuid,
    accepted: Instant,
    status: WorkflowRunStatus,
}
impl Drop for WorkflowTerminal {
    fn drop(&mut self) {
        tracing::info!(event = "extension.workflow.terminal", correlation_id = %self.correlation_id,
            root_id = %self.root_id, run_id = %self.run_id, status = ?self.status,
            elapsed_ms = self.accepted.elapsed().as_millis());
    }
}

struct CancelOnDrop(watch::Sender<bool>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        let _ = self.0.send(true);
    }
}

async fn wait_for_cancel(signal: &mut watch::Receiver<bool>) {
    if signal.wait_for(|value| *value).await.is_err() {
        std::future::pending::<()>().await;
    }
}

struct RuntimeEffects<'a> {
    runtime: &'a ExtensionRuntime,
    origin: &'a WorkflowOrigin,
    context: &'a HostContext,
    source_item_id: Option<i64>,
}
impl WorkflowEffects for RuntimeEffects<'_> {
    fn apply(&self, effect: WorkflowEffect) -> WorkflowEffectFuture<'_> {
        Box::pin(async move {
            match effect {
                WorkflowEffect::Copy { text } => {
                    self.applied("common.copy", json!({"text": text})).await
                }
                WorkflowEffect::DerivedHistory { text } => self.create_derived(text).await,
                WorkflowEffect::Notify {
                    level,
                    title,
                    message,
                } => {
                    self.applied(
                        "workflow.notify",
                        json!({"level": level, "title": title, "message": message}),
                    )
                    .await
                }
            }
        })
    }

    fn read_text(&self, source: WorkflowTextSource) -> WorkflowTextFuture<'_> {
        Box::pin(async move {
            let result = self
                .call(
                    "workflow.read_text",
                    json!({"source": source}),
                    |mut value| {
                        let invalid = || effect_error(WorkflowEffectErrorCode::Rejected);
                        let object = value.as_object_mut().ok_or_else(invalid)?;
                        let Some(Value::String(text)) = object.remove("text") else {
                            return Err(invalid());
                        };
                        let source_url = match object.remove("source_url").unwrap_or(Value::Null) {
                            Value::Null => None,
                            Value::String(url) if url.len() <= MAX_TEXT_BYTES => Some(url),
                            _ => return Err(invalid()),
                        };
                        if text.len() > MAX_TEXT_BYTES {
                            return Err(invalid());
                        }
                        Ok(WorkflowTextResult { text, source_url })
                    },
                )
                .await;
            // Stop and publication retire reads, unlike writes with an applied receipt.
            if result.is_ok() {
                self.check_current()?;
            }
            result
        })
    }

    fn read_clipboard_item(&self, item_id: i64) -> WorkflowHostFuture<'_, WorkflowClipboardItem> {
        Box::pin(async move {
            let result = self
                .call("clipboard.get", json!({"item_id":item_id}), |value| {
                    let invalid = || effect_error(WorkflowEffectErrorCode::Rejected);
                    if value["item_id"].as_i64() != Some(item_id) {
                        return Err(effect_error(WorkflowEffectErrorCode::SourceUnavailable));
                    }
                    let content = match value["kind"].as_str() {
                        Some("text") => WorkflowClipboardContent::Text {
                            text: value["text"].as_str().ok_or_else(invalid)?.into(),
                        },
                        Some("files") => WorkflowClipboardContent::Files {
                            paths: serde_json::from_value(value["paths"].clone())
                                .map_err(|_| invalid())?,
                        },
                        Some("image") => WorkflowClipboardContent::Image {
                            width: value["width"]
                                .as_u64()
                                .and_then(|v| u32::try_from(v).ok())
                                .ok_or_else(invalid)?,
                            height: value["height"]
                                .as_u64()
                                .and_then(|v| u32::try_from(v).ok())
                                .ok_or_else(invalid)?,
                        },
                        _ => return Err(invalid()),
                    };
                    Ok(WorkflowClipboardItem { item_id, content })
                })
                .await;
            if result.is_ok() {
                self.check_current()?;
            }
            result
        })
    }
    fn read_download_task(&self, task_id: Uuid) -> WorkflowHostFuture<'_, WorkflowDownloadTask> {
        Box::pin(async move {
            let result = self
                .call("downloads.get", json!({"task_id":task_id}), |value| {
                    let invalid = || effect_error(WorkflowEffectErrorCode::Rejected);
                    if value["task_id"].as_str() != Some(task_id.to_string().as_str()) {
                        return Err(effect_error(WorkflowEffectErrorCode::SourceUnavailable));
                    }
                    Ok(WorkflowDownloadTask {
                        task_id,
                        status: value["status"].as_str().ok_or_else(invalid)?.into(),
                        source_url: value["request"]["source_url"]
                            .as_str()
                            .ok_or_else(invalid)?
                            .into(),
                        file_name: value["request"]["file_name"].as_str().map(String::from),
                        save_directory: value["request"]["save_directory"]
                            .as_str()
                            .ok_or_else(invalid)?
                            .into(),
                    })
                })
                .await;
            if result.is_ok() {
                self.check_current()?;
            }
            result
        })
    }
    fn operate(&self, operation: WorkflowHostOperation) -> WorkflowEffectFuture<'_> {
        Box::pin(async move {
            match operation {
            WorkflowHostOperation::Download {task_id,operation} => self.call(operation.method(),json!({"task_id":task_id}),|value| {
                if value["outcome"]!="accepted" || value["data"]["task_id"].as_str()!=Some(task_id.to_string().as_str()) { return Err(effect_error(WorkflowEffectErrorCode::Rejected)); }
                Ok(WorkflowReceipt::Accepted)
            }).await,
            WorkflowHostOperation::Open {target} => self.applied("common.open",json!({"target":target})).await,
            WorkflowHostOperation::Program {executable,arguments,working_directory} => self.applied("common.program",json!({"executable":executable,"arguments":arguments,"working_directory":working_directory})).await,
        }
        })
    }
}
impl RuntimeEffects<'_> {
    async fn create_derived(&self, text: String) -> Result<WorkflowReceipt, WorkflowEffectError> {
        use WorkflowEffectErrorCode as Code;
        let source_item_id = self
            .source_item_id
            .filter(|id| *id > 0)
            .ok_or_else(|| effect_error(Code::SourceUnavailable))?;
        // Compare with the active, actual source, not the invocation input (which an editor
        // trial may override). The write owner rechecks source presence at commit.
        let unchanged = self
            .call(
                "clipboard.get",
                json!({"item_id": source_item_id}),
                |value| {
                    if value["item_id"].as_i64() != Some(source_item_id) {
                        return Err(effect_error(Code::SourceUnavailable));
                    }
                    match value["kind"].as_str() {
                        Some("text") => value["text"]
                            .as_str()
                            .map(|actual| actual == text)
                            .ok_or_else(|| effect_error(Code::SourceUnavailable)),
                        Some("files" | "image") => Ok(false),
                        _ => Err(effect_error(Code::SourceUnavailable)),
                    }
                },
            )
            .await?;
        if unchanged {
            self.check_current()?;
            return Ok(WorkflowReceipt::NoChange);
        }
        self.call(
            "clipboard.create_derived",
            json!({"source_item_id": source_item_id, "text": text}),
            |value| {
                value["item_id"]
                    .as_i64()
                    .filter(|id| *id > 0)
                    .map(|item_id| WorkflowReceipt::Committed { item_id })
                    .ok_or_else(|| effect_error(Code::Failed))
            },
        )
        .await
    }

    async fn applied(
        &self,
        method: &str,
        params: Value,
    ) -> Result<WorkflowReceipt, WorkflowEffectError> {
        self.call(method, params, |_| Ok(WorkflowReceipt::Applied))
            .await
    }

    async fn call<T>(
        &self,
        method: &str,
        params: Value,
        parse: impl FnOnce(Value) -> Result<T, WorkflowEffectError>,
    ) -> Result<T, WorkflowEffectError> {
        self.check_current()?;
        let started = Instant::now();
        let identity = &self.context.identity;
        tracing::info!(event = "extension.workflow.effect.accepted", correlation_id = %identity.correlation_id,
            root_id = %self.context.causality.root_id, run_id = %identity.run_id, method);
        let reply = self
            .runtime
            .0
            .adapter
            .call(self.context, method, params)
            .await;
        let result = if reply.success {
            parse(reply.value)
        } else {
            Err(host_error(&reply))
        };
        tracing::info!(event = "extension.workflow.effect.terminal", correlation_id = %identity.correlation_id,
            root_id = %self.context.causality.root_id, run_id = %identity.run_id, method,
            success = result.is_ok(), reason = ?result.as_ref().err().map(|error| error.code),
            native_error_code = ?result.as_ref().err().and_then(|error| error.native_code),
            elapsed_ms = started.elapsed().as_millis());
        result
    }

    fn check_current(&self) -> Result<(), WorkflowEffectError> {
        if self.origin.check_current(self.runtime).is_err()
            || self.runtime.0.stopped.load(Ordering::Acquire)
            || *self.context.cancellation.borrow()
        {
            return Err(effect_error(WorkflowEffectErrorCode::Cancelled));
        }
        Ok(())
    }
}

fn effect_error(code: WorkflowEffectErrorCode) -> WorkflowEffectError {
    WorkflowEffectError {
        code,
        native_code: None,
    }
}

fn host_error(reply: &HostReply) -> WorkflowEffectError {
    use WorkflowEffectErrorCode as Code;
    let code = match reply.value["code"].as_str() {
        Some("busy" | "ui_queue_full" | "clipboard_busy" | "selection_busy") => Code::Busy,
        Some("ui_unavailable" | "unsupported" | "disconnected" | "selection_unsupported") => {
            Code::Unavailable
        }
        Some("native_timeout" | "selection_timed_out") => Code::TimedOut,
        Some("cancelled" | "stale_or_cancelled") => Code::Cancelled,
        Some("selection_empty") => Code::EmptySelection,
        Some(
            "invalid_params" | "clipboard_text_too_large" | "invalid_state" | "invalid_request",
        ) => Code::Rejected,
        Some(
            "clipboard_unavailable"
            | "clipboard_source_unavailable"
            | "target_unavailable"
            | "task_unavailable",
        ) => Code::SourceUnavailable,
        Some(
            "native_failed" | "clipboard_copy_failed" | "clipboard_failed" | "selection_failed",
        ) => Code::NativeFailed,
        Some("clipboard_write_failed") => Code::StorageFailed,
        _ => Code::Failed,
    };
    let native_code = reply.value["native_error_code"]
        .as_i64()
        .and_then(|code| i32::try_from(code).ok());
    WorkflowEffectError { code, native_code }
}

fn workflow_outcome(identity: InvocationIdentity, result: WorkflowRunResult) -> InvokeOutcome {
    let (status, message) = match result.status {
        WorkflowRunStatus::Completed => ("success", "Workflow completed".into()),
        WorkflowRunStatus::Cancelled => ("cancelled", "Workflow stopped".into()),
        WorkflowRunStatus::CompletedWithFailures => {
            ("error", "Workflow completed with failures".into())
        }
        WorkflowRunStatus::Failed => (
            "error",
            result
                .error
                .map_or_else(|| "Workflow failed".into(), |error| error.to_string()),
        ),
    };
    let mut applied_count = 0;
    let mut no_change_count = 0;
    let mut accepted_count = 0;
    let mut committed_count = 0;
    let mut committed_item_ids = Vec::new();
    for entry in result.receipts {
        match entry.receipt {
            WorkflowReceipt::Applied => applied_count += 1,
            WorkflowReceipt::NoChange => no_change_count += 1,
            WorkflowReceipt::Accepted => accepted_count += 1,
            WorkflowReceipt::Committed { item_id } => {
                committed_count += 1;
                if committed_item_ids.len() < 64 && !committed_item_ids.contains(&item_id) {
                    committed_item_ids.push(item_id);
                }
            }
        }
    }
    if result.status == WorkflowRunStatus::Completed {
        match result.outcome {
            Some(WorkflowOutcome::NotHandled) => {
                return InvokeOutcome {
                    identity,
                    status: "not_handled".into(),
                    value: Value::Null,
                };
            }
            Some(WorkflowOutcome::Resolved(result)) => {
                return InvokeOutcome {
                    identity,
                    status: "handled".into(),
                    value: serde_json::to_value(result).unwrap_or(Value::Null),
                };
            }
            Some(WorkflowOutcome::Candidates(items)) => {
                return InvokeOutcome {
                    identity,
                    status: "success".into(),
                    value: json!({"success":true,"handled":true,"candidate_count":items.len()}),
                };
            }
            _ => {}
        }
    }
    InvokeOutcome {
        identity,
        status: status.into(),
        value: json!({
            "success": status == "success", "handled": true, "message": message,
            "accepted_count":accepted_count,"failure_count":result.failures.len(),"completed_with_failures":result.status==WorkflowRunStatus::CompletedWithFailures,
            "native_error_code":result.error.and_then(|error| error.native_code),
            "output_count": result.outputs.len(), "applied_count": applied_count,
            "committed_count": committed_count, "no_change_count": no_change_count,
            "committed_item_ids": committed_item_ids,
        }),
    }
}

#[cfg(test)]
mod outcome_tests {
    use super::*;
    #[test]
    fn workflow_loop_outcome_keeps_total_receipts_but_bounds_result_ids() {
        let identity = InvocationIdentity {
            run_id: Uuid::new_v4(),
            correlation_id: Uuid::new_v4(),
            generation: 1,
            package_id: "fixture.workflow".into(),
            handler_id: "run".into(),
            content_hash: String::new(),
        };
        let result = WorkflowRunResult {
            status: WorkflowRunStatus::Completed,
            outputs: Default::default(),
            variables: Default::default(),
            steps: Default::default(),
            error: None,
            failures: Vec::new(),
            field_outputs: Default::default(),
            outcome: None,
            receipts: (1..=100)
                .map(|item_id| crate::workflow::WorkflowRunReceipt {
                    step_id: Uuid::nil(),
                    receipt: WorkflowReceipt::Committed { item_id },
                })
                .collect(),
        };
        let outcome = workflow_outcome(identity, result);
        assert_eq!(outcome.value["committed_count"], 100);
        assert_eq!(
            outcome.value["committed_item_ids"]
                .as_array()
                .expect("result ids")
                .len(),
            64
        );
        assert!(outcome.value.get("variables").is_none());
    }
}
