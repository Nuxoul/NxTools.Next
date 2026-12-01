use super::{
    Control, MAX_TEXT_BYTES, NotificationLevel, PlannedStep, TextComparison, WorkflowAction,
    WorkflowActionKind, WorkflowError, WorkflowErrorCode as Code, WorkflowOutput as Output,
    WorkflowPlan, WorkflowTextSource, WorkflowValue as Value, check_size, text,
};
use super::{
    FailurePolicy, WorkflowClipboardItem, WorkflowDownloadTask, WorkflowHostFuture,
    WorkflowHostOperation, WorkflowInput, WorkflowOutcome,
    binding::{self, FieldOutputs},
};
use std::{
    collections::{BTreeMap, HashSet},
    fmt,
    future::{Future, pending},
    pin::Pin,
    time::{Duration, Instant},
};
use tokio::sync::watch;
use uuid::Uuid;

const MAX_VISITS: usize = 4096;
type Variables = BTreeMap<Uuid, Value>;

#[derive(Clone, PartialEq, Eq)]
pub enum WorkflowEffect {
    Copy {
        text: String,
    },
    DerivedHistory {
        text: String,
    },
    Notify {
        level: NotificationLevel,
        title: String,
        message: String,
    },
}
impl fmt::Debug for WorkflowEffect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkflowEffect").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowReceipt {
    Applied,
    Committed {
        item_id: i64,
    },
    NoChange,
    /// The engine accepted the command; this is not a claim about the task's later state.
    Accepted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WorkflowEffectErrorCode {
    #[error("effect is unavailable")]
    Unavailable,
    #[error("effect capacity reached")]
    Busy,
    #[error("effect deadline exceeded")]
    TimedOut,
    #[error("effect was cancelled before completion")]
    Cancelled,
    #[error("source item is no longer available")]
    SourceUnavailable,
    #[error("selection is empty")]
    EmptySelection,
    #[error("effect input was rejected")]
    Rejected,
    #[error("native effect failed")]
    NativeFailed,
    #[error("effect failed to persist")]
    StorageFailed,
    #[error("effect failed")]
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{code}")]
pub struct WorkflowEffectError {
    pub code: WorkflowEffectErrorCode,
    pub native_code: Option<i32>,
}

pub type WorkflowEffectFuture<'a> =
    Pin<Box<dyn Future<Output = Result<WorkflowReceipt, WorkflowEffectError>> + Send + 'a>>;

#[derive(Clone, PartialEq, Eq)]
pub struct WorkflowTextResult {
    pub text: String,
    pub source_url: Option<String>,
}

impl fmt::Debug for WorkflowTextResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkflowTextResult")
            .field("text_bytes", &self.text.len())
            .field("has_source_url", &self.source_url.is_some())
            .finish()
    }
}

pub type WorkflowTextFuture<'a> =
    Pin<Box<dyn Future<Output = Result<WorkflowTextResult, WorkflowEffectError>> + Send + 'a>>;

pub trait WorkflowEffects: Send + Sync {
    /// Resolve after actual application, commit, no-change or terminal failure, not on dispatch.
    fn apply(&self, effect: WorkflowEffect) -> WorkflowEffectFuture<'_>;

    /// A live source read resolves only when the host no longer holds its operation slot.
    /// The immutable InputHistory snapshot is owned by the runner, not the host.
    fn read_text(&self, _source: WorkflowTextSource) -> WorkflowTextFuture<'_> {
        Box::pin(async {
            Err(WorkflowEffectError {
                code: WorkflowEffectErrorCode::Unavailable,
                native_code: None,
            })
        })
    }
    fn read_clipboard_item(&self, _item_id: i64) -> WorkflowHostFuture<'_, WorkflowClipboardItem> {
        unavailable()
    }
    fn read_download_task(&self, _task_id: Uuid) -> WorkflowHostFuture<'_, WorkflowDownloadTask> {
        unavailable()
    }
    fn operate(&self, _operation: WorkflowHostOperation) -> WorkflowEffectFuture<'_> {
        unavailable()
    }
}

fn unavailable<'a, T: Send + 'a>() -> WorkflowHostFuture<'a, T> {
    Box::pin(async {
        Err(WorkflowEffectError {
            code: WorkflowEffectErrorCode::Unavailable,
            native_code: None,
        })
    })
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    Pending,
    Running,
    CleanupPending,
    Completed,
    Skipped,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepProgress {
    pub step_id: Uuid,
    /// Zero-based position in the original definition, including disabled steps.
    pub index: usize,
    pub kind: WorkflowActionKind,
    pub state: StepState,
    pub elapsed: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowRunStatus {
    Completed,
    CompletedWithFailures,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkflowRunReceipt {
    pub step_id: Uuid,
    pub receipt: WorkflowReceipt,
}

#[derive(Clone, PartialEq, Eq)]
pub struct WorkflowRunResult {
    pub status: WorkflowRunStatus,
    pub outputs: BTreeMap<Uuid, String>,
    pub variables: BTreeMap<Uuid, super::WorkflowValue>,
    pub receipts: Vec<WorkflowRunReceipt>,
    pub steps: BTreeMap<Uuid, StepState>,
    /// A failure during cancellation cleanup remains available even when status is Cancelled.
    pub error: Option<WorkflowError>,
    pub failures: Vec<WorkflowError>,
    pub field_outputs: BTreeMap<Uuid, BTreeMap<Output, Value>>,
    pub outcome: Option<WorkflowOutcome>,
}

impl fmt::Debug for WorkflowRunResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkflowRunResult")
            .field("status", &self.status)
            .field("output_count", &self.outputs.len())
            .field("variable_count", &self.variables.len())
            .field("receipt_count", &self.receipts.len())
            .field("step_count", &self.steps.len())
            .field("error", &self.error)
            .finish()
    }
}

impl WorkflowPlan {
    /// Cancellation is a one-way `true` signal. A closed channel with a final `false` is not a
    /// cancellation. The owner must keep polling the run after Stop to collect real receipts.
    pub async fn run(
        &self,
        input: &str,
        effects: &dyn WorkflowEffects,
        cancellation: watch::Receiver<bool>,
        progress: impl Fn(StepProgress) + Send + Sync,
    ) -> WorkflowRunResult {
        self.run_with_context(
            &WorkflowInput::legacy(input, None),
            effects,
            cancellation,
            progress,
        )
        .await
    }

    pub async fn run_with_context(
        &self,
        input: &WorkflowInput,
        effects: &dyn WorkflowEffects,
        mut cancellation: watch::Receiver<bool>,
        progress: impl Fn(StepProgress) + Send + Sync,
    ) -> WorkflowRunResult {
        let mut status = WorkflowRunStatus::Completed;
        let mut steps = self
            .steps
            .iter()
            .map(|step| (step.id, StepState::Pending))
            .collect::<BTreeMap<_, _>>();
        let mut outputs = vec![None; self.steps.len()];
        let mut variables = self.variables.clone();
        let mut remaining = vec![0; self.steps.len()];
        let mut enter_else = false;
        let mut receipts = Vec::new();
        let mut error = None;
        let mut failures = Vec::new();
        let mut field_outputs = FieldOutputs::new();
        if let Err(failure) = input.validate().and_then(|()| {
            if input.role == self.role {
                Ok(())
            } else {
                Err(WorkflowError::new(
                    Code::IncompatibleContext,
                    None,
                    "context",
                ))
            }
        }) {
            return WorkflowRunResult {
                status: WorkflowRunStatus::Failed,
                outputs: Default::default(),
                variables,
                receipts,
                steps,
                error: Some(failure),
                failures: vec![failure],
                field_outputs,
                outcome: None,
            };
        }
        let mut pc = 0;
        let mut visited = 0usize;
        while let Some(step) = self.steps.get(pc) {
            // An all-pure loop must still let Stop reach this task on the same executor.
            if visited != 0 && visited.is_multiple_of(32) {
                tokio::task::yield_now().await;
            }
            if *cancellation.borrow() {
                status = WorkflowRunStatus::Cancelled;
                break;
            }
            let index = pc;
            let started = Instant::now();
            let mut transition = |state| {
                report(&mut steps, &progress, step, index, state, started.elapsed());
            };
            if visited == MAX_VISITS {
                error = Some(WorkflowError::new(
                    Code::VisitLimit,
                    Some(step.id),
                    "action",
                ));
                transition(StepState::Failed);
                status = WorkflowRunStatus::Failed;
                break;
            }
            visited += 1;
            pc += 1;
            outputs[index] = None;
            field_outputs.remove(&step.id);
            let Some(action) = &step.action else {
                transition(StepState::Skipped);
                continue;
            };
            transition(StepState::Running);
            if *cancellation.borrow() {
                transition(StepState::Cancelled);
                status = WorkflowRunStatus::Cancelled;
                break;
            }
            let prepared = match prepare(step, action, input, &field_outputs, &variables) {
                Ok(prepared) => prepared,
                Err(failure) => {
                    map_failure(step, failure.code, &mut variables);
                    field_outputs.insert(step.id, failure_outputs(failure.code));
                    failures.push(failure);
                    error = Some(failure);
                    transition(StepState::Failed);
                    if step.failure_policy == FailurePolicy::Continue {
                        continue;
                    }
                    status = WorkflowRunStatus::Failed;
                    break;
                }
            };
            let mut stopped = false;
            let mut condition = true;
            let is_read = matches!(
                &prepared,
                Prepared::Read(_) | Prepared::Clipboard(_) | Prepared::Download(_)
            );
            let is_write = matches!(&prepared, Prepared::Effect { .. } | Prepared::Host(_));
            if (is_read || is_write) && *cancellation.borrow() {
                transition(StepState::Cancelled);
                status = WorkflowRunStatus::Cancelled;
                break;
            }
            let outcome = match prepared {
                Prepared::Output(value) => Ok(value),
                Prepared::Delay(milliseconds) => {
                    stopped = wait(milliseconds, &mut cancellation).await;
                    Ok(StepOutputs::None)
                }
                Prepared::SetVariable(id, value) => {
                    variables.insert(id, value);
                    Ok(StepOutputs::None)
                }
                Prepared::Conditional(value) => {
                    condition = value;
                    Ok(StepOutputs::None)
                }
                Prepared::Repeat(count) => {
                    remaining[index] = count;
                    Ok(StepOutputs::None)
                }
                Prepared::Effect { request, output } => {
                    let (cancelled, outcome) =
                        settle(effects.apply(request), &mut cancellation, || {
                            transition(StepState::CleanupPending);
                        })
                        .await;
                    stopped = cancelled;
                    match outcome {
                        Ok(receipt) => {
                            receipts.push(WorkflowRunReceipt {
                                step_id: step.id,
                                receipt,
                            });
                            Ok(output.map_or(StepOutputs::None, |text| {
                                StepOutputs::Text(text.to_owned())
                            }))
                        }
                        Err(failure) => Err(effect_error(
                            step.id,
                            action.binding().map(|(field, _)| field),
                            failure,
                        )),
                    }
                }
                Prepared::Read(source) => {
                    let (cancelled, outcome) =
                        settle(effects.read_text(source), &mut cancellation, || {
                            transition(StepState::CleanupPending);
                        })
                        .await;
                    stopped = cancelled;
                    match outcome {
                        Ok(_) if stopped => Ok(StepOutputs::None),
                        Ok(result) => source_outputs(step, result.text, result.source_url),
                        Err(failure) => Err(effect_error(step.id, Some("source"), failure)),
                    }
                }
                Prepared::Clipboard(item_id) => {
                    let (cancelled, outcome) = settle(
                        effects.read_clipboard_item(item_id),
                        &mut cancellation,
                        || transition(StepState::CleanupPending),
                    )
                    .await;
                    stopped = cancelled;
                    match outcome {
                        Ok(_) if stopped => Ok(StepOutputs::None),
                        Ok(item) if item.item_id != item_id => Err(WorkflowError::new(
                            Code::InvalidResult,
                            Some(step.id),
                            "item_id",
                        )),
                        Ok(item) => item
                            .outputs()
                            .map(StepOutputs::Fields)
                            .map_err(|code| WorkflowError::new(code, Some(step.id), "result")),
                        Err(failure) => Err(effect_error(step.id, Some("item_id"), failure)),
                    }
                }
                Prepared::Download(task_id) => {
                    let (cancelled, outcome) = settle(
                        effects.read_download_task(task_id),
                        &mut cancellation,
                        || transition(StepState::CleanupPending),
                    )
                    .await;
                    stopped = cancelled;
                    match outcome {
                        Ok(_) if stopped => Ok(StepOutputs::None),
                        Ok(task) if task.task_id != task_id => Err(WorkflowError::new(
                            Code::InvalidResult,
                            Some(step.id),
                            "task_id",
                        )),
                        Ok(task) => task
                            .outputs()
                            .map(StepOutputs::Fields)
                            .map_err(|code| WorkflowError::new(code, Some(step.id), "result")),
                        Err(failure) => Err(effect_error(step.id, Some("task_id"), failure)),
                    }
                }
                Prepared::Host(operation) => {
                    let (cancelled, outcome) =
                        settle(effects.operate(operation), &mut cancellation, || {
                            transition(StepState::CleanupPending)
                        })
                        .await;
                    stopped = cancelled;
                    match outcome {
                        Ok(receipt) => {
                            receipts.push(WorkflowRunReceipt {
                                step_id: step.id,
                                receipt,
                            });
                            Ok(StepOutputs::None)
                        }
                        Err(failure) => Err(effect_error(step.id, Some("operation"), failure)),
                    }
                }
            };
            // A Stop retires a read, but cannot undo a write that already returned a receipt.
            // Hold the read guard through publication to order it against the Stop sender.
            let failed = {
                let read_stop = is_read.then(|| cancellation.borrow());
                stopped |= read_stop.as_deref().is_some_and(|stop| *stop);
                match outcome {
                    Ok(value) if !stopped || is_write => {
                        let values = action
                            .outputs()
                            .into_iter()
                            .filter_map(|output| {
                                value.mapped_value(output).map(|value| (output, value))
                            })
                            .collect();
                        field_outputs.insert(step.id, values);
                        for mapping in &step.mappings {
                            if let Some(value) = value.mapped_value(mapping.output) {
                                variables.insert(mapping.variable_id, value);
                            }
                        }
                        outputs[index] = value.into_content();
                        false
                    }
                    Ok(_) => false,
                    Err(failure) => {
                        stopped |= failure.code == Code::Effect(WorkflowEffectErrorCode::Cancelled);
                        if !is_read || !stopped {
                            map_failure(step, failure.code, &mut variables);
                        }
                        if !is_read || !stopped {
                            field_outputs.insert(step.id, failure_outputs(failure.code));
                        }
                        failures.push(failure);
                        error = Some(failure);
                        !stopped
                    }
                }
            };
            if failed {
                transition(StepState::Failed);
                if step.failure_policy == FailurePolicy::Continue {
                    continue;
                }
                status = WorkflowRunStatus::Failed;
                break;
            }
            if stopped || wait(step.post_delay_ms, &mut cancellation).await {
                transition(StepState::Cancelled);
                status = WorkflowRunStatus::Cancelled;
                break;
            }
            transition(StepState::Completed);
            let skip_to = match step.control {
                Control::If {
                    alternative,
                    has_else,
                } if !condition => {
                    enter_else = has_else;
                    Some(alternative)
                }
                Control::Else { end } if !std::mem::take(&mut enter_else) => Some(end),
                Control::EndRepeat { start } => {
                    remaining[start] -= 1;
                    if remaining[start] != 0 {
                        pc = start + 1;
                        outputs[pc..index].fill(None);
                        for step in &self.steps[pc..index] {
                            field_outputs.remove(&step.id);
                        }
                    }
                    None
                }
                _ => None,
            };
            if let Some(target) = skip_to {
                for (skipped, output) in outputs.iter_mut().enumerate().take(target).skip(pc) {
                    *output = None;
                    field_outputs.remove(&self.steps[skipped].id);
                    report(
                        &mut steps,
                        &progress,
                        &self.steps[skipped],
                        skipped,
                        StepState::Skipped,
                        Duration::ZERO,
                    );
                }
                pc = target;
            }
        }
        if status == WorkflowRunStatus::Completed && *cancellation.borrow() {
            status = WorkflowRunStatus::Cancelled;
        }
        let outcome = if matches!(status, WorkflowRunStatus::Completed) {
            match binding::outcome(&self.result, input, &field_outputs, &variables) {
                Ok(outcome) => Some(outcome),
                Err(code) => {
                    let failure = WorkflowError::new(code, None, "result");
                    failures.push(failure);
                    error = Some(failure);
                    status = WorkflowRunStatus::Failed;
                    None
                }
            }
        } else {
            None
        };
        if status == WorkflowRunStatus::Completed && !failures.is_empty() {
            status = WorkflowRunStatus::CompletedWithFailures;
        }
        WorkflowRunResult {
            status,
            outputs: self
                .steps
                .iter()
                .zip(outputs)
                .filter_map(|(step, text)| text.map(|text| (step.id, text)))
                .collect(),
            variables,
            receipts,
            steps,
            error,
            failures,
            field_outputs,
            outcome,
        }
    }
}

fn report(
    steps: &mut BTreeMap<Uuid, StepState>,
    progress: &impl Fn(StepProgress),
    step: &PlannedStep,
    index: usize,
    state: StepState,
    elapsed: Duration,
) {
    steps.insert(step.id, state);
    progress(StepProgress {
        step_id: step.id,
        index,
        kind: step.kind,
        state,
        elapsed,
    });
}

fn effect_error(
    id: Uuid,
    field: Option<&'static str>,
    failure: WorkflowEffectError,
) -> WorkflowError {
    WorkflowError {
        code: Code::Effect(failure.code),
        step_id: Some(id),
        field,
        native_code: failure.native_code,
    }
}

fn map_failure(step: &PlannedStep, code: Code, variables: &mut Variables) {
    for mapping in &step.mappings {
        let value = match mapping.output {
            Output::Success => Value::Boolean(false),
            // Only the fixed code's message, never step parameters, text or native error data.
            Output::ErrorMessage => Value::Text(code.to_string()),
            _ => continue,
        };
        variables.insert(mapping.variable_id, value);
    }
}

fn failure_outputs(code: Code) -> BTreeMap<Output, Value> {
    BTreeMap::from([
        (Output::Success, Value::Boolean(false)),
        (Output::ErrorMessage, Value::Text(code.to_string())),
    ])
}

async fn settle<T>(
    mut effect: impl Future<Output = Result<T, WorkflowEffectError>> + Unpin,
    cancellation: &mut watch::Receiver<bool>,
    cleanup: impl FnOnce(),
) -> (bool, Result<T, WorkflowEffectError>) {
    let mut stopped = false;
    let outcome = tokio::select! {
        biased;
        result = &mut effect => result,
        () = cancelled(cancellation) => {
            stopped = true;
            cleanup();
            effect.await
        }
    };
    (stopped || *cancellation.borrow(), outcome)
}

enum StepOutputs {
    None,
    Fields(BTreeMap<Output, Value>),
    Text(String),
    Split(Vec<String>),
    Find {
        content: String,
        index: i64,
    },
    Extract {
        content: String,
        found: bool,
    },
    Source {
        content: String,
        encoded: Option<String>,
        url: String,
    },
}

impl StepOutputs {
    fn into_content(self) -> Option<String> {
        match self {
            Self::Text(content)
            | Self::Find { content, .. }
            | Self::Extract { content, .. }
            | Self::Source { content, .. } => Some(content),
            Self::Fields(mut values) => match values.remove(&Output::Content) {
                Some(Value::Text(content)) => Some(content),
                _ => None,
            },
            Self::None | Self::Split(_) => None,
        }
    }

    fn mapped_value(&self, output: Output) -> Option<Value> {
        Some(match (output, self) {
            (Output::Success, _) => Value::Boolean(true),
            (Output::ErrorMessage, _) => Value::Text(String::new()),
            (
                Output::Content,
                Self::Text(content)
                | Self::Find { content, .. }
                | Self::Extract { content, .. }
                | Self::Source { content, .. },
            ) => Value::Text(content.clone()),
            (Output::Items, Self::Split(items)) => Value::TextList(items.clone()),
            (Output::Count, Self::Split(items)) => Value::Number(items.len() as i64),
            (Output::Found, Self::Find { index, .. }) => Value::Boolean(*index >= 0),
            (Output::Found, Self::Extract { found, .. }) => Value::Boolean(*found),
            (Output::Index, Self::Find { index, .. }) => Value::Number(*index),
            (
                Output::UrlEncodedContent,
                Self::Source {
                    encoded: Some(encoded),
                    ..
                },
            ) => Value::Text(encoded.clone()),
            (Output::SourceUrl, Self::Source { url, .. }) => Value::Text(url.clone()),
            (output, Self::Fields(values)) => return values.get(&output).cloned(),
            _ => return None,
        })
    }
}

fn source_outputs(
    step: &PlannedStep,
    content: String,
    url: Option<String>,
) -> Result<StepOutputs, WorkflowError> {
    let url = url.unwrap_or_default();
    check_size(&content, MAX_TEXT_BYTES)
        .map_err(|code| WorkflowError::new(code, Some(step.id), "source"))?;
    check_size(&url, MAX_TEXT_BYTES)
        .map_err(|code| WorkflowError::new(code, Some(step.id), "source_url"))?;
    let encoded = step
        .encode_source
        .then(|| text::encode(&content))
        .transpose()
        .map_err(|code| WorkflowError::new(code, Some(step.id), "url_encoded_content"))?;
    Ok(StepOutputs::Source {
        content,
        encoded,
        url,
    })
}

enum Prepared<'a> {
    Output(StepOutputs),
    Delay(u64),
    Effect {
        request: WorkflowEffect,
        output: Option<&'a str>,
    },
    Read(WorkflowTextSource),
    Clipboard(i64),
    Download(Uuid),
    Host(WorkflowHostOperation),
    SetVariable(Uuid, Value),
    Conditional(bool),
    Repeat(u32),
}

fn prepare<'a>(
    step: &PlannedStep,
    action: &'a WorkflowAction,
    input: &'a WorkflowInput,
    outputs: &'a FieldOutputs,
    variables: &'a Variables,
) -> Result<Prepared<'a>, WorkflowError> {
    let error = |field, code| WorkflowError::new(code, Some(step.id), field);
    let mut operands = [""; 2];
    for (position, (field, binding)) in action.bindings().enumerate() {
        let source =
            binding::text(binding, input, outputs, variables).map_err(|code| error(field, code))?;
        action
            .check_binding_text(source)
            .map_err(|code| error(field, code))?;
        operands[position] = source;
    }
    let [text, other] = operands;
    let output = match action {
        WorkflowAction::ReadClipboard { item_id } => {
            let Value::Number(id) = binding::value(item_id, input, outputs, variables)
                .map_err(|code| error("item_id", code))?
            else {
                return Err(error("item_id", Code::VariableTypeMismatch));
            };
            if *id <= 0 {
                return Err(error("item_id", Code::InvalidResult));
            }
            return Ok(Prepared::Clipboard(*id));
        }
        WorkflowAction::ReadDownload { .. } | WorkflowAction::DownloadOperation { .. } => {
            let task_id = Uuid::parse_str(text)
                .ok()
                .filter(|id| !id.is_nil())
                .ok_or_else(|| error("task_id", Code::InvalidResult))?;
            return Ok(match action {
                WorkflowAction::DownloadOperation { operation, .. } => {
                    Prepared::Host(WorkflowHostOperation::Download {
                        task_id,
                        operation: *operation,
                    })
                }
                _ => Prepared::Download(task_id),
            });
        }
        WorkflowAction::Open { .. } => {
            super::result::check_effect(&crate::ExtensionEffect::Open {
                target: text.into(),
            })
            .map_err(|code| error("target", code))?;
            return Ok(Prepared::Host(WorkflowHostOperation::Open {
                target: text.into(),
            }));
        }
        WorkflowAction::Program {
            arguments,
            working_directory,
            ..
        } => {
            super::result::check_effect(&crate::ExtensionEffect::Program {
                executable: text.into(),
                arguments: arguments.clone(),
                working_directory: working_directory.clone(),
            })
            .map_err(|code| error("executable", code))?;
            return Ok(Prepared::Host(WorkflowHostOperation::Program {
                executable: text.into(),
                arguments: arguments.clone(),
                working_directory: working_directory.clone(),
            }));
        }
        WorkflowAction::BindVariable {
            variable_id,
            binding,
        } => {
            return Ok(Prepared::SetVariable(
                *variable_id,
                binding::value(binding, input, outputs, variables)
                    .map_err(|code| error("binding", code))?
                    .clone(),
            ));
        }
        WorkflowAction::IfValue { binding, equals } => {
            return Ok(Prepared::Conditional(
                binding::value(binding, input, outputs, variables)
                    .map_err(|code| error("binding", code))?
                    == equals,
            ));
        }
        WorkflowAction::JoinValues { items, separator } => {
            let Value::TextList(items) = binding::value(items, input, outputs, variables)
                .map_err(|code| error("items", code))?
            else {
                return Err(error("items", Code::VariableTypeMismatch));
            };
            text::join(items, separator).map_err(|code| error("output", code))?
        }
        WorkflowAction::Trim { .. } => text.trim().to_owned(),
        WorkflowAction::Replace { find, replace, .. } => {
            replace_bounded(text, find, replace).map_err(|code| error("output", code))?
        }
        WorkflowAction::UniqueLines { .. } => unique_lines(text),
        WorkflowAction::Uppercase { .. } => text.to_uppercase(),
        WorkflowAction::Lowercase { .. } => text.to_lowercase(),
        WorkflowAction::Copy { .. } => {
            return Ok(Prepared::Effect {
                request: WorkflowEffect::Copy {
                    text: text.to_owned(),
                },
                output: Some(text),
            });
        }
        WorkflowAction::DerivedHistory { .. } => {
            return Ok(Prepared::Effect {
                request: WorkflowEffect::DerivedHistory {
                    text: text.to_owned(),
                },
                output: Some(text),
            });
        }
        WorkflowAction::Notify { level, title, .. } => {
            return Ok(Prepared::Effect {
                request: WorkflowEffect::Notify {
                    level: *level,
                    title: title.clone(),
                    message: text.to_owned(),
                },
                output: None,
            });
        }
        WorkflowAction::Delay { milliseconds } => return Ok(Prepared::Delay(*milliseconds)),
        WorkflowAction::Concat { separator, .. } => {
            text::concat(text, other, separator).map_err(|code| error("output", code))?
        }
        WorkflowAction::Split { separator, .. } => {
            let items = text::split(text, separator).map_err(|code| error("output", code))?;
            return Ok(Prepared::Output(StepOutputs::Split(items)));
        }
        WorkflowAction::Join {
            variable_id,
            separator,
        } => {
            let Some(Value::TextList(items)) = variables.get(variable_id) else {
                return Err(error("variable_id", Code::VariableTypeMismatch));
            };
            text::join(items, separator).map_err(|code| error("output", code))?
        }
        WorkflowAction::Find { find, .. } => {
            let first_match = text.find(find);
            let content = first_match.map_or_else(String::new, |_| find.clone());
            let index = first_match.map_or(-1, |at| text[..at].chars().count() as i64);
            return Ok(Prepared::Output(StepOutputs::Find { content, index }));
        }
        WorkflowAction::Extract { start, end, .. } => {
            let extracted = text
                .split_once(start)
                .and_then(|(_, rest)| rest.split_once(end).map(|(content, _)| content));
            return Ok(Prepared::Output(StepOutputs::Extract {
                content: extracted.unwrap_or_default().to_owned(),
                found: extracted.is_some(),
            }));
        }
        WorkflowAction::UrlEncode { .. } => {
            text::encode(text).map_err(|code| error("output", code))?
        }
        WorkflowAction::UrlDecode { .. } => {
            text::decode(text).map_err(|code| error("text", code))?
        }
        WorkflowAction::GetText {
            source: WorkflowTextSource::InputHistory,
        } => {
            if input.source != super::WorkflowInputSource::SelectedHistory
                && input.source != super::WorkflowInputSource::ExplicitTrial
            {
                return Err(error("source", Code::MissingContext));
            }
            check_size(&input.text, MAX_TEXT_BYTES).map_err(|code| error("source", code))?;
            return source_outputs(step, input.text.clone(), None).map(Prepared::Output);
        }
        WorkflowAction::GetText { source } => return Ok(Prepared::Read(*source)),
        WorkflowAction::SetVariable { variable_id, value } => {
            return Ok(Prepared::SetVariable(*variable_id, value.clone()));
        }
        WorkflowAction::If {
            comparison, value, ..
        } => {
            return Ok(Prepared::Conditional(match comparison {
                TextComparison::Equals => text == value,
                TextComparison::NotEquals => text != value,
                TextComparison::Contains => text.contains(value),
                TextComparison::IsEmpty => text.is_empty(),
            }));
        }
        WorkflowAction::IfVariable {
            variable_id,
            equals,
        } => {
            return Ok(Prepared::Conditional(
                variables.get(variable_id) == Some(equals),
            ));
        }
        WorkflowAction::Repeat { count } => return Ok(Prepared::Repeat(*count)),
        WorkflowAction::Else {} | WorkflowAction::EndIf {} | WorkflowAction::EndRepeat {} => {
            return Ok(Prepared::Output(StepOutputs::None));
        }
    };
    check_size(&output, MAX_TEXT_BYTES).map_err(|code| error("output", code))?;
    Ok(Prepared::Output(StepOutputs::Text(output)))
}

fn replace_bounded(text: &str, find: &str, replace: &str) -> Result<String, Code> {
    let mut output = String::with_capacity(text.len());
    let mut previous_end = 0;
    for (start, matched) in text.match_indices(find) {
        let prefix = &text[previous_end..start];
        if output.len() + prefix.len() + replace.len() > MAX_TEXT_BYTES {
            return Err(Code::TextTooLarge);
        }
        output.push_str(prefix);
        output.push_str(replace);
        previous_end = start + matched.len();
    }
    let suffix = &text[previous_end..];
    if output.len() + suffix.len() > MAX_TEXT_BYTES {
        return Err(Code::TextTooLarge);
    }
    output.push_str(suffix);
    Ok(output)
}

// Like str::lines, LF and CRLF delimit lines; keep the first exact match and join with LF.
fn unique_lines(text: &str) -> String {
    let mut seen = HashSet::new();
    let mut output = String::new();
    for line in text.lines() {
        if seen.insert(line) {
            if seen.len() > 1 {
                output.push('\n');
            }
            output.push_str(line);
        }
    }
    output
}

async fn cancelled(cancellation: &mut watch::Receiver<bool>) {
    if cancellation.wait_for(|stop| *stop).await.is_err() {
        pending::<()>().await;
    }
}

/// Returns true on Stop. Bounded timer intervals keep the full u64 range representable by Tokio.
async fn wait(mut milliseconds: u64, cancellation: &mut watch::Receiver<bool>) -> bool {
    const DAY_MS: u64 = 24 * 60 * 60 * 1000;
    while milliseconds != 0 {
        let interval = milliseconds.min(DAY_MS);
        tokio::select! {
            biased;
            () = cancelled(cancellation) => return true,
            () = tokio::time::sleep(Duration::from_millis(interval)) => {}
        }
        milliseconds -= interval;
    }
    *cancellation.borrow()
}
