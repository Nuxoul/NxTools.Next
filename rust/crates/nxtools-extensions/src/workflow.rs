//! Host-neutral, bounded extension workflows. Registration and effects retain their existing owners.

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt};
use uuid::Uuid;

mod binding;
mod compile;
mod context;
mod host;
mod result;
pub use context::*;
pub use host::*;
pub use result::*;
pub mod editor;
mod run;
mod text;
pub use editor::{MAX_UNDO_EDITS, StepClipboard, WorkflowDraft, WorkflowEditError};
pub use run::{
    StepProgress, StepState, WorkflowEffect, WorkflowEffectError, WorkflowEffectErrorCode,
    WorkflowEffectFuture, WorkflowEffects, WorkflowReceipt, WorkflowRunReceipt, WorkflowRunResult,
    WorkflowRunStatus, WorkflowTextFuture, WorkflowTextResult,
};

pub const WORKFLOW_VERSION: u16 = 1;
pub const MAX_STEPS: usize = 64;
pub const MAX_TEXT_BYTES: usize = 128 * 1024;
pub const MAX_VARIABLES: usize = 64;
pub const MAX_VARIABLE_NAME_BYTES: usize = 256;
pub const MAX_LIST_ITEMS: usize = 1024;
pub const MAX_NOTIFICATION_TITLE_BYTES: usize = 256;
pub const MAX_NOTIFICATION_MESSAGE_BYTES: usize = 4096;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowDefinition {
    pub version: u16,
    pub steps: Vec<WorkflowStep>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<WorkflowVariable>,
    #[serde(default, skip_serializing_if = "WorkflowResultBinding::is_action")]
    pub result: WorkflowResultBinding,
}

impl Default for WorkflowDefinition {
    fn default() -> Self {
        Self {
            version: WORKFLOW_VERSION,
            steps: Vec::new(),
            variables: Vec::new(),
            result: WorkflowResultBinding::Action,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowStep {
    pub id: Uuid,
    pub name: String,
    pub comment: String,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    #[serde(default)]
    pub post_delay_ms: u64,
    pub action: WorkflowAction,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<OutputMapping>,
    #[serde(default, skip_serializing_if = "FailurePolicy::is_stop")]
    pub failure_policy: FailurePolicy,
}

const fn enabled_by_default() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailurePolicy {
    #[default]
    Stop,
    Continue,
}
impl FailurePolicy {
    pub const fn is_stop(&self) -> bool {
        matches!(self, Self::Stop)
    }
}

/// Finite typed sources for non-text parameters. Missing optional fields fail explicitly.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum ValueBinding {
    Literal {
        value: WorkflowValue,
    },
    Context {
        field: ContextField,
    },
    StepOutput {
        step_id: Uuid,
        output: WorkflowOutput,
    },
    Variable {
        variable_id: Uuid,
    },
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowVariable {
    pub id: Uuid,
    pub name: String,
    pub default: WorkflowValue,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum WorkflowValue {
    Text(String),
    Boolean(bool),
    Number(i64),
    TextList(Vec<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowValueType {
    Text,
    Boolean,
    Number,
    TextList,
}

impl WorkflowValue {
    pub const fn value_type(&self) -> WorkflowValueType {
        match self {
            Self::Text(_) => WorkflowValueType::Text,
            Self::Boolean(_) => WorkflowValueType::Boolean,
            Self::Number(_) => WorkflowValueType::Number,
            Self::TextList(_) => WorkflowValueType::TextList,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputMapping {
    pub output: WorkflowOutput,
    pub variable_id: Uuid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowOutput {
    Success,
    Content,
    UrlEncodedContent,
    SourceUrl,
    ErrorMessage,
    Items,
    Count,
    Found,
    Index,
    ItemId,
    Kind,
    Paths,
    Width,
    Height,
    TaskId,
    Status,
    FileName,
    SaveDirectory,
}

impl WorkflowOutput {
    pub const fn value_type(self) -> WorkflowValueType {
        match self {
            Self::Success | Self::Found => WorkflowValueType::Boolean,
            Self::Content
            | Self::UrlEncodedContent
            | Self::SourceUrl
            | Self::ErrorMessage
            | Self::Kind
            | Self::TaskId
            | Self::Status
            | Self::FileName
            | Self::SaveDirectory => WorkflowValueType::Text,
            Self::Items | Self::Paths => WorkflowValueType::TextList,
            Self::Count | Self::Index | Self::ItemId | Self::Width | Self::Height => {
                WorkflowValueType::Number
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", from = "TextBindingWire")]
pub enum TextBinding {
    Literal {
        value: String,
    },
    Input,
    Step {
        step_id: Uuid,
    },
    Variable {
        variable_id: Uuid,
    },
    Context {
        field: ContextField,
    },
    StepOutput {
        step_id: Uuid,
        output: WorkflowOutput,
    },
}

// An internally tagged unit variant would otherwise accept fields after the tag.
#[derive(Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
enum TextBindingWire {
    Literal {
        value: String,
    },
    Input {},
    Step {
        step_id: Uuid,
    },
    Variable {
        variable_id: Uuid,
    },
    Context {
        field: ContextField,
    },
    StepOutput {
        step_id: Uuid,
        output: WorkflowOutput,
    },
}

impl From<TextBindingWire> for TextBinding {
    fn from(wire: TextBindingWire) -> Self {
        match wire {
            TextBindingWire::Literal { value } => Self::Literal { value },
            TextBindingWire::Input {} => Self::Input,
            TextBindingWire::Step { step_id } => Self::Step { step_id },
            TextBindingWire::Variable { variable_id } => Self::Variable { variable_id },
            TextBindingWire::Context { field } => Self::Context { field },
            TextBindingWire::StepOutput { step_id, output } => Self::StepOutput { step_id, output },
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkflowAction {
    Trim {
        text: TextBinding,
    },
    Replace {
        text: TextBinding,
        find: String,
        replace: String,
    },
    UniqueLines {
        text: TextBinding,
    },
    Uppercase {
        text: TextBinding,
    },
    Lowercase {
        text: TextBinding,
    },
    Copy {
        text: TextBinding,
    },
    DerivedHistory {
        text: TextBinding,
    },
    Notify {
        level: NotificationLevel,
        title: String,
        message: TextBinding,
    },
    Delay {
        milliseconds: u64,
    },
    Concat {
        text: TextBinding,
        other: TextBinding,
        separator: String,
    },
    Split {
        text: TextBinding,
        separator: String,
    },
    Join {
        variable_id: Uuid,
        separator: String,
    },
    Find {
        text: TextBinding,
        find: String,
    },
    Extract {
        text: TextBinding,
        start: String,
        end: String,
    },
    UrlEncode {
        text: TextBinding,
    },
    UrlDecode {
        text: TextBinding,
    },
    GetText {
        source: WorkflowTextSource,
    },
    SetVariable {
        variable_id: Uuid,
        value: WorkflowValue,
    },
    If {
        text: TextBinding,
        comparison: TextComparison,
        value: String,
    },
    IfVariable {
        variable_id: Uuid,
        equals: WorkflowValue,
    },
    Else {},
    EndIf {},
    Repeat {
        count: u32,
    },
    EndRepeat {},
    ReadClipboard {
        item_id: ValueBinding,
    },
    ReadDownload {
        task_id: TextBinding,
    },
    DownloadOperation {
        task_id: TextBinding,
        operation: WorkflowDownloadOperation,
    },
    Open {
        target: TextBinding,
    },
    Program {
        executable: TextBinding,
        arguments: Vec<String>,
        working_directory: String,
    },
    BindVariable {
        variable_id: Uuid,
        binding: ValueBinding,
    },
    IfValue {
        binding: ValueBinding,
        equals: WorkflowValue,
    },
    JoinValues {
        items: ValueBinding,
        separator: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowTextSource {
    InputHistory,
    CurrentClipboard,
    ForegroundSelection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextComparison {
    Equals,
    NotEquals,
    Contains,
    IsEmpty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationLevel {
    Info,
    Success,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowActionKind {
    Trim,
    Replace,
    UniqueLines,
    Uppercase,
    Lowercase,
    Copy,
    DerivedHistory,
    Notify,
    Delay,
    Concat,
    Split,
    Join,
    Find,
    Extract,
    UrlEncode,
    UrlDecode,
    GetText,
    SetVariable,
    If,
    IfVariable,
    Else,
    EndIf,
    Repeat,
    EndRepeat,
    ReadClipboard,
    ReadDownload,
    DownloadOperation,
    Open,
    Program,
    BindVariable,
    IfValue,
    JoinValues,
}

impl WorkflowActionKind {
    pub const ALL: [Self; 32] = [
        Self::Trim,
        Self::Replace,
        Self::UniqueLines,
        Self::Uppercase,
        Self::Lowercase,
        Self::Copy,
        Self::DerivedHistory,
        Self::Notify,
        Self::Delay,
        Self::Concat,
        Self::Split,
        Self::Join,
        Self::Find,
        Self::Extract,
        Self::UrlEncode,
        Self::UrlDecode,
        Self::GetText,
        Self::SetVariable,
        Self::If,
        Self::IfVariable,
        Self::Else,
        Self::EndIf,
        Self::Repeat,
        Self::EndRepeat,
        Self::ReadClipboard,
        Self::ReadDownload,
        Self::DownloadOperation,
        Self::Open,
        Self::Program,
        Self::BindVariable,
        Self::IfValue,
        Self::JoinValues,
    ];

    pub const fn yields_text(self) -> bool {
        !self.is_control()
            && !matches!(
                self,
                Self::Notify
                    | Self::Delay
                    | Self::Split
                    | Self::SetVariable
                    | Self::ReadClipboard
                    | Self::ReadDownload
                    | Self::DownloadOperation
                    | Self::Open
                    | Self::Program
                    | Self::BindVariable
            )
    }

    pub const fn is_control(self) -> bool {
        matches!(
            self,
            Self::If
                | Self::IfVariable
                | Self::IfValue
                | Self::Else
                | Self::EndIf
                | Self::Repeat
                | Self::EndRepeat
        )
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Trim => "trim",
            Self::Replace => "replace",
            Self::UniqueLines => "unique_lines",
            Self::Uppercase => "uppercase",
            Self::Lowercase => "lowercase",
            Self::Copy => "copy",
            Self::DerivedHistory => "derived_history",
            Self::Notify => "notify",
            Self::Delay => "delay",
            Self::Concat => "concat",
            Self::Split => "split",
            Self::Join => "join",
            Self::Find => "find",
            Self::Extract => "extract",
            Self::UrlEncode => "url_encode",
            Self::UrlDecode => "url_decode",
            Self::GetText => "get_text",
            Self::SetVariable => "set_variable",
            Self::If => "if",
            Self::IfVariable => "if_variable",
            Self::Else => "else",
            Self::EndIf => "end_if",
            Self::Repeat => "repeat",
            Self::EndRepeat => "end_repeat",
            Self::ReadClipboard => "read_clipboard",
            Self::ReadDownload => "read_download",
            Self::DownloadOperation => "download_operation",
            Self::Open => "open",
            Self::Program => "program",
            Self::BindVariable => "bind_variable",
            Self::IfValue => "if_value",
            Self::JoinValues => "join_values",
        }
    }
}

impl WorkflowAction {
    pub const fn kind(&self) -> WorkflowActionKind {
        match self {
            Self::Trim { .. } => WorkflowActionKind::Trim,
            Self::Replace { .. } => WorkflowActionKind::Replace,
            Self::UniqueLines { .. } => WorkflowActionKind::UniqueLines,
            Self::Uppercase { .. } => WorkflowActionKind::Uppercase,
            Self::Lowercase { .. } => WorkflowActionKind::Lowercase,
            Self::Copy { .. } => WorkflowActionKind::Copy,
            Self::DerivedHistory { .. } => WorkflowActionKind::DerivedHistory,
            Self::Notify { .. } => WorkflowActionKind::Notify,
            Self::Delay { .. } => WorkflowActionKind::Delay,
            Self::Concat { .. } => WorkflowActionKind::Concat,
            Self::Split { .. } => WorkflowActionKind::Split,
            Self::Join { .. } => WorkflowActionKind::Join,
            Self::Find { .. } => WorkflowActionKind::Find,
            Self::Extract { .. } => WorkflowActionKind::Extract,
            Self::UrlEncode { .. } => WorkflowActionKind::UrlEncode,
            Self::UrlDecode { .. } => WorkflowActionKind::UrlDecode,
            Self::GetText { .. } => WorkflowActionKind::GetText,
            Self::SetVariable { .. } => WorkflowActionKind::SetVariable,
            Self::If { .. } => WorkflowActionKind::If,
            Self::IfVariable { .. } => WorkflowActionKind::IfVariable,
            Self::Else { .. } => WorkflowActionKind::Else,
            Self::EndIf { .. } => WorkflowActionKind::EndIf,
            Self::Repeat { .. } => WorkflowActionKind::Repeat,
            Self::EndRepeat { .. } => WorkflowActionKind::EndRepeat,
            Self::ReadClipboard { .. } => WorkflowActionKind::ReadClipboard,
            Self::ReadDownload { .. } => WorkflowActionKind::ReadDownload,
            Self::DownloadOperation { .. } => WorkflowActionKind::DownloadOperation,
            Self::Open { .. } => WorkflowActionKind::Open,
            Self::Program { .. } => WorkflowActionKind::Program,
            Self::BindVariable { .. } => WorkflowActionKind::BindVariable,
            Self::IfValue { .. } => WorkflowActionKind::IfValue,
            Self::JoinValues { .. } => WorkflowActionKind::JoinValues,
        }
    }

    pub const fn yields_text(&self) -> bool {
        self.kind().yields_text()
    }

    /// The primary editable text field and binding.
    pub fn binding(&self) -> Option<(&'static str, &TextBinding)> {
        match self {
            Self::Trim { text }
            | Self::Replace { text, .. }
            | Self::UniqueLines { text }
            | Self::Uppercase { text }
            | Self::Lowercase { text }
            | Self::Copy { text }
            | Self::DerivedHistory { text }
            | Self::Concat { text, .. }
            | Self::Split { text, .. }
            | Self::Find { text, .. }
            | Self::Extract { text, .. }
            | Self::UrlEncode { text }
            | Self::UrlDecode { text }
            | Self::If { text, .. } => Some(("text", text)),
            Self::Notify { message, .. } => Some(("message", message)),
            Self::ReadDownload { task_id } | Self::DownloadOperation { task_id, .. } => {
                Some(("task_id", task_id))
            }
            Self::Open { target } => Some(("target", target)),
            Self::Program { executable, .. } => Some(("executable", executable)),
            _ => None,
        }
    }

    pub fn binding_mut(&mut self) -> Option<&mut TextBinding> {
        self.bindings_mut().next()
    }

    /// All editable text bindings in primary-first order.
    pub fn bindings(&self) -> impl Iterator<Item = (&'static str, &TextBinding)> {
        self.binding().into_iter().chain(match self {
            Self::Concat { other, .. } => Some(("other", other)),
            _ => None,
        })
    }

    pub fn bindings_mut(&mut self) -> impl Iterator<Item = &mut TextBinding> {
        let bindings = match self {
            Self::Concat { text, other, .. } => [Some(text), Some(other)],
            Self::Trim { text }
            | Self::Replace { text, .. }
            | Self::UniqueLines { text }
            | Self::Uppercase { text }
            | Self::Lowercase { text }
            | Self::Copy { text }
            | Self::DerivedHistory { text }
            | Self::Split { text, .. }
            | Self::Find { text, .. }
            | Self::Extract { text, .. }
            | Self::UrlEncode { text }
            | Self::UrlDecode { text }
            | Self::If { text, .. } => [Some(text), None],
            Self::Notify { message, .. } => [Some(message), None],
            Self::ReadDownload { task_id } | Self::DownloadOperation { task_id, .. } => {
                [Some(task_id), None]
            }
            Self::Open { target } => [Some(target), None],
            Self::Program { executable, .. } => [Some(executable), None],
            _ => [None, None],
        };
        bindings.into_iter().flatten()
    }

    /// Typed outputs supported by this action. Control markers do not write variables.
    pub fn outputs(&self) -> Vec<WorkflowOutput> {
        use WorkflowOutput as Output;
        if self.kind().is_control() {
            return Vec::new();
        }
        let mut outputs = vec![Output::Success];
        if self.yields_text() {
            outputs.push(Output::Content);
        }
        match self {
            Self::GetText { .. } => outputs.extend([Output::UrlEncodedContent, Output::SourceUrl]),
            Self::Split { .. } => outputs.extend([Output::Items, Output::Count]),
            Self::Find { .. } => outputs.extend([Output::Found, Output::Index]),
            Self::Extract { .. } => outputs.push(Output::Found),
            Self::ReadClipboard { .. } => outputs.extend([
                Output::Content,
                Output::ItemId,
                Output::Kind,
                Output::Paths,
                Output::Width,
                Output::Height,
            ]),
            Self::ReadDownload { .. } => outputs.extend([
                Output::TaskId,
                Output::Status,
                Output::SourceUrl,
                Output::FileName,
                Output::SaveDirectory,
            ]),
            _ => {}
        }
        outputs.push(Output::ErrorMessage);
        outputs
    }

    const fn typed_variable(&self) -> Option<(Uuid, WorkflowValueType)> {
        match self {
            Self::Join { variable_id, .. } => Some((*variable_id, WorkflowValueType::TextList)),
            Self::SetVariable { variable_id, value }
            | Self::IfVariable {
                variable_id,
                equals: value,
            } => Some((*variable_id, value.value_type())),
            _ => None,
        }
    }

    pub fn value_binding(&self) -> Option<&ValueBinding> {
        match self {
            Self::ReadClipboard { item_id } => Some(item_id),
            Self::BindVariable { binding, .. } | Self::IfValue { binding, .. } => Some(binding),
            Self::JoinValues { items, .. } => Some(items),
            _ => None,
        }
    }
    pub fn value_binding_mut(&mut self) -> Option<&mut ValueBinding> {
        match self {
            Self::ReadClipboard { item_id } => Some(item_id),
            Self::BindVariable { binding, .. } | Self::IfValue { binding, .. } => Some(binding),
            Self::JoinValues { items, .. } => Some(items),
            _ => None,
        }
    }
    pub fn available_for(&self, role: WorkflowRole) -> bool {
        if role.calculates()
            && matches!(
                self,
                Self::Copy { .. }
                    | Self::DerivedHistory { .. }
                    | Self::Notify { .. }
                    | Self::Open { .. }
                    | Self::Program { .. }
                    | Self::DownloadOperation { .. }
                    | Self::GetText {
                        source: WorkflowTextSource::CurrentClipboard
                            | WorkflowTextSource::ForegroundSelection
                    }
            )
        {
            return false;
        }
        match self {
            Self::DerivedHistory { .. } => matches!(
                role,
                WorkflowRole::ClipboardAction | WorkflowRole::ClipboardCommitted
            ),
            Self::GetText {
                source: WorkflowTextSource::InputHistory,
            } => role == WorkflowRole::ClipboardAction,
            Self::DownloadOperation { .. } => {
                role == WorkflowRole::DownloadAction
                    || role.is_download_event()
                    || role == WorkflowRole::ToolsAction
            }
            _ => true,
        }
    }

    fn check_binding_text(&self, value: &str) -> Result<(), WorkflowErrorCode> {
        match self {
            Self::Copy { .. } | Self::DerivedHistory { .. } => {
                check_destination(value, MAX_TEXT_BYTES)
            }
            Self::Notify { .. } => check_destination(value, MAX_NOTIFICATION_MESSAGE_BYTES),
            _ => check_size(value, MAX_TEXT_BYTES),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WorkflowErrorCode {
    #[error("unsupported workflow version")]
    UnsupportedVersion,
    #[error("workflow exceeds the step limit")]
    TooManySteps,
    #[error("step identity is duplicated")]
    DuplicateStepId,
    #[error("referenced step does not exist")]
    MissingProducer,
    #[error("referenced step was not executed")]
    ProducerNotExecuted,
    #[error("requested step output is absent")]
    MissingOutput,
    #[error("referenced step must occur earlier")]
    ForwardProducer,
    #[error("referenced step is disabled")]
    DisabledProducer,
    #[error("referenced step does not produce text")]
    NonTextProducer,
    #[error("find must not be empty")]
    EmptyFind,
    #[error("separator must not be empty")]
    EmptySeparator,
    #[error("delimiter must not be empty")]
    EmptyDelimiter,
    #[error("workflow exceeds the variable limit")]
    TooManyVariables,
    #[error("variable identity is duplicated")]
    DuplicateVariableId,
    #[error("variable name must not be blank")]
    BlankVariableName,
    #[error("variable name is duplicated")]
    DuplicateVariableName,
    #[error("referenced variable does not exist")]
    MissingVariable,
    #[error("variable type does not match the reference")]
    VariableTypeMismatch,
    #[error("list exceeds the item limit")]
    TooManyListItems,
    #[error("output is not supported by this action")]
    UnsupportedOutput,
    #[error("output destination is duplicated")]
    DuplicateOutputDestination,
    #[error("control steps cannot be disabled")]
    DisabledControl,
    #[error("control steps are not paired")]
    InvalidControl,
    #[error("control nesting exceeds the limit")]
    NestingLimit,
    #[error("repeat count must be between 1 and 100")]
    InvalidRepeatCount,
    #[error("workflow exceeds the execution step limit")]
    VisitLimit,
    #[error("invalid URL component encoding")]
    InvalidUrlEncoding,
    #[error("text exceeds the byte limit")]
    TextTooLarge,
    #[error("destination text must not be blank")]
    BlankText,
    #[error("destination text must not contain NUL")]
    NulText,
    #[error("context field is unavailable for this entry")]
    IncompatibleContext,
    #[error("required context field is absent")]
    MissingContext,
    #[error("operation is unavailable for this entry")]
    IncompatibleAction,
    #[error("result is incompatible with this entry")]
    IncompatibleResult,
    #[error("result is invalid")]
    InvalidResult,
    #[error("{0}")]
    Effect(WorkflowEffectErrorCode),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkflowError {
    pub code: WorkflowErrorCode,
    pub step_id: Option<Uuid>,
    pub field: Option<&'static str>,
    pub native_code: Option<i32>,
}

impl WorkflowError {
    fn new(code: WorkflowErrorCode, step_id: Option<Uuid>, field: &'static str) -> Self {
        Self {
            code,
            step_id,
            field: Some(field),
            native_code: None,
        }
    }
}

impl fmt::Display for WorkflowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(id) = self.step_id {
            write!(f, "step {id}: ")?;
        }
        if let Some(field) = self.field {
            write!(f, "{field}: ")?;
        }
        fmt::Display::fmt(&self.code, f)
    }
}

impl std::error::Error for WorkflowError {}

/// Immutable snapshot with validated stable step identities and finite output types.
#[derive(Clone)]
pub struct WorkflowPlan {
    steps: Vec<PlannedStep>,
    variables: BTreeMap<Uuid, WorkflowValue>,
    role: WorkflowRole,
    result: WorkflowResultBinding,
}

impl fmt::Debug for WorkflowPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkflowPlan")
            .field("step_count", &self.steps.len())
            .field("variable_count", &self.variables.len())
            .finish()
    }
}

#[derive(Clone)]
struct PlannedStep {
    id: Uuid,
    kind: WorkflowActionKind,
    action: Option<WorkflowAction>,
    mappings: Vec<OutputMapping>,
    control: Control,
    post_delay_ms: u64,
    failure_policy: FailurePolicy,
    encode_source: bool,
}

#[derive(Clone, Copy, Default)]
enum Control {
    #[default]
    Next,
    If {
        alternative: usize,
        has_else: bool,
    },
    Else {
        end: usize,
    },
    EndRepeat {
        start: usize,
    },
}

fn check_size(value: &str, limit: usize) -> Result<(), WorkflowErrorCode> {
    if value.len() > limit {
        return Err(WorkflowErrorCode::TextTooLarge);
    }
    Ok(())
}

fn check_destination(value: &str, limit: usize) -> Result<(), WorkflowErrorCode> {
    check_size(value, limit)?;
    if value.contains('\0') {
        return Err(WorkflowErrorCode::NulText);
    }
    if value.trim().is_empty() {
        return Err(WorkflowErrorCode::BlankText);
    }
    Ok(())
}

// Public diagnostic formatting never includes user text, paths, candidate actions or credentials.
macro_rules! private_debug {
    ($($ty:ty),+ $(,)?) => { $(impl fmt::Debug for $ty {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.debug_struct(stringify!($ty)).finish_non_exhaustive() }
    })+ };
}
private_debug!(
    WorkflowDefinition,
    WorkflowStep,
    WorkflowVariable,
    WorkflowValue,
    TextBinding,
    ValueBinding,
    WorkflowAction,
    WorkflowResultBinding,
    WorkflowHeader,
    WorkflowRequestContext,
    WorkflowCandidate,
    WorkflowCandidateAction,
    WorkflowResolvedRequest,
    WorkflowOutcome,
    WorkflowClipboardContent,
    WorkflowClipboardItem,
    WorkflowDownloadTask,
    WorkflowHostOperation
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkflowOutputSchema {
    pub output: WorkflowOutput,
    pub label: &'static str,
    pub value_type: WorkflowValueType,
    /// May be absent even after a successful read (for example a file name or image metadata).
    pub optional: bool,
}
impl WorkflowAction {
    pub fn output_schema(&self) -> Vec<WorkflowOutputSchema> {
        use WorkflowOutput as O;
        self.outputs()
            .into_iter()
            .map(|output| {
                let label = match output {
                    O::Success => "成功",
                    O::Content => "正文",
                    O::UrlEncodedContent => "URL 编码正文",
                    O::SourceUrl => "来源链接",
                    O::ErrorMessage => "错误信息",
                    O::Items => "列表",
                    O::Count => "数量",
                    O::Found => "已找到",
                    O::Index => "位置",
                    O::ItemId => "剪贴板条目 ID",
                    O::Kind => "内容类型",
                    O::Paths => "文件路径",
                    O::Width => "图片宽度",
                    O::Height => "图片高度",
                    O::TaskId => "下载任务 ID",
                    O::Status => "当前任务状态",
                    O::FileName => "请求文件名",
                    O::SaveDirectory => "请求目录",
                };
                let optional = matches!(
                    (self, output),
                    (
                        Self::ReadClipboard { .. },
                        O::Content | O::Paths | O::Width | O::Height
                    ) | (Self::ReadDownload { .. }, O::FileName)
                );
                WorkflowOutputSchema {
                    output,
                    label,
                    value_type: output.value_type(),
                    optional,
                }
            })
            .collect()
    }
}
