//! Finite invocation snapshots. Registration remains exclusively on the Manifest Handler.
use super::{
    WorkflowError, WorkflowErrorCode as Code, WorkflowValue, WorkflowValueType,
    compile::check_value,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowRole {
    ClipboardAction,
    ClipboardCommitted,
    DownloadResolve,
    DownloadAction,
    DownloadCreated,
    DownloadCompleted,
    DownloadFailed,
    QuickLaunchCommand,
    QuickLaunchProvider,
    ToolsAction,
}
impl WorkflowRole {
    pub const ALL: [Self; 10] = [
        Self::ClipboardAction,
        Self::ClipboardCommitted,
        Self::DownloadResolve,
        Self::DownloadAction,
        Self::DownloadCreated,
        Self::DownloadCompleted,
        Self::DownloadFailed,
        Self::QuickLaunchCommand,
        Self::QuickLaunchProvider,
        Self::ToolsAction,
    ];
    pub fn from_entry(feature: &str, entry: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|role| role.entry() == (feature, entry))
    }
    pub const fn entry(self) -> (&'static str, &'static str) {
        match self {
            Self::ClipboardAction => ("clipboard", "action"),
            Self::ClipboardCommitted => ("clipboard", "committed"),
            Self::DownloadResolve => ("downloads", "resolve"),
            Self::DownloadAction => ("downloads", "action"),
            Self::DownloadCreated => ("downloads", "created"),
            Self::DownloadCompleted => ("downloads", "completed"),
            Self::DownloadFailed => ("downloads", "failed"),
            Self::QuickLaunchCommand => ("quick_launch", "command"),
            Self::QuickLaunchProvider => ("quick_launch", "provider"),
            Self::ToolsAction => ("tools", "action"),
        }
    }
    pub const fn calculates(self) -> bool {
        matches!(
            self,
            Self::DownloadResolve | Self::QuickLaunchCommand | Self::QuickLaunchProvider
        )
    }
    pub const fn is_download_event(self) -> bool {
        matches!(
            self,
            Self::DownloadCreated | Self::DownloadCompleted | Self::DownloadFailed
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextField {
    ClipboardItemId,
    ClipboardKind,
    ClipboardText,
    ClipboardPaths,
    ClipboardWidth,
    ClipboardHeight,
    DownloadTaskIds,
    DownloadTaskId,
    DownloadStatus,
    EventGeneration,
    EventSequence,
    DownloadOriginalUrl,
    DownloadCurrentUrl,
    DownloadStage,
    DownloadFileName,
    DownloadSaveDirectory,
    DownloadHeaderNames,
    DownloadHeaderValues,
    DownloadCookie,
    DownloadReferrer,
    DownloadSourcePageUrl,
    DownloadSourcePageTitle,
    Query,
    KeywordMode,
    ManualText,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextReadTime {
    InvocationSnapshot,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextFieldSchema {
    pub field: ContextField,
    pub label: &'static str,
    pub value_type: WorkflowValueType,
    pub optional: bool,
    pub role: WorkflowRole,
    pub read_time: ContextReadTime,
}
impl ContextField {
    pub const ALL: [Self; 25] = [
        Self::ClipboardItemId,
        Self::ClipboardKind,
        Self::ClipboardText,
        Self::ClipboardPaths,
        Self::ClipboardWidth,
        Self::ClipboardHeight,
        Self::DownloadTaskIds,
        Self::DownloadTaskId,
        Self::DownloadStatus,
        Self::EventGeneration,
        Self::EventSequence,
        Self::DownloadOriginalUrl,
        Self::DownloadCurrentUrl,
        Self::DownloadStage,
        Self::DownloadFileName,
        Self::DownloadSaveDirectory,
        Self::DownloadHeaderNames,
        Self::DownloadHeaderValues,
        Self::DownloadCookie,
        Self::DownloadReferrer,
        Self::DownloadSourcePageUrl,
        Self::DownloadSourcePageTitle,
        Self::Query,
        Self::KeywordMode,
        Self::ManualText,
    ];
    pub fn schema(self, role: WorkflowRole) -> Option<ContextFieldSchema> {
        use ContextField::*;
        use WorkflowRole as R;
        use WorkflowValueType as T;
        let (label, value_type, optional, applies) = match self {
            ClipboardItemId => (
                "剪贴板·条目 ID",
                T::Number,
                false,
                matches!(role, R::ClipboardAction | R::ClipboardCommitted),
            ),
            ClipboardKind => (
                "剪贴板·内容类型",
                T::Text,
                false,
                matches!(role, R::ClipboardAction | R::ClipboardCommitted),
            ),
            ClipboardText => ("剪贴板·所选文本", T::Text, true, role == R::ClipboardAction),
            ClipboardPaths => (
                "剪贴板·所选文件",
                T::TextList,
                true,
                role == R::ClipboardAction,
            ),
            ClipboardWidth => (
                "剪贴板·图片宽度",
                T::Number,
                true,
                role == R::ClipboardAction,
            ),
            ClipboardHeight => (
                "剪贴板·图片高度",
                T::Number,
                true,
                role == R::ClipboardAction,
            ),
            DownloadTaskIds => (
                "下载·所选任务",
                T::TextList,
                false,
                role == R::DownloadAction,
            ),
            DownloadTaskId => ("下载·事件任务 ID", T::Text, false, role.is_download_event()),
            DownloadStatus => ("下载·触发时状态", T::Text, false, role.is_download_event()),
            EventGeneration => ("事件·触发序号", T::Number, false, role.is_download_event()),
            EventSequence => ("事件·序号", T::Number, false, role.is_download_event()),
            DownloadOriginalUrl => ("下载·原始链接", T::Text, false, role == R::DownloadResolve),
            DownloadCurrentUrl => ("下载·当前链接", T::Text, false, role == R::DownloadResolve),
            DownloadStage => (
                "下载·解析阶段",
                T::Number,
                false,
                role == R::DownloadResolve,
            ),
            DownloadFileName => ("下载·请求文件名", T::Text, true, role == R::DownloadResolve),
            DownloadSaveDirectory => ("下载·请求目录", T::Text, false, role == R::DownloadResolve),
            DownloadHeaderNames => (
                "下载·请求头名称",
                T::TextList,
                false,
                role == R::DownloadResolve,
            ),
            DownloadHeaderValues => (
                "下载·请求头值",
                T::TextList,
                false,
                role == R::DownloadResolve,
            ),
            DownloadCookie => (
                "下载·请求 Cookie",
                T::Text,
                true,
                role == R::DownloadResolve,
            ),
            DownloadReferrer => (
                "下载·请求 Referrer",
                T::Text,
                true,
                role == R::DownloadResolve,
            ),
            DownloadSourcePageUrl => (
                "下载·来源页面链接",
                T::Text,
                true,
                role == R::DownloadResolve,
            ),
            DownloadSourcePageTitle => (
                "下载·来源页面标题",
                T::Text,
                true,
                role == R::DownloadResolve,
            ),
            Query => (
                "速启·查询文本",
                T::Text,
                false,
                matches!(role, R::QuickLaunchCommand | R::QuickLaunchProvider),
            ),
            KeywordMode => (
                "速启·关键词模式",
                T::Boolean,
                false,
                matches!(role, R::QuickLaunchCommand | R::QuickLaunchProvider),
            ),
            ManualText => ("手动·输入文本", T::Text, false, role == R::ToolsAction),
        };
        applies.then_some(ContextFieldSchema {
            field: self,
            label,
            value_type,
            optional,
            role,
            read_time: ContextReadTime::InvocationSnapshot,
        })
    }
}
pub fn context_schema(role: WorkflowRole) -> Vec<ContextFieldSchema> {
    ContextField::ALL
        .into_iter()
        .filter_map(|field| field.schema(role))
        .collect()
}

/// Provenance of the legacy Input text; it is never a substitute for an active host read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowInputSource {
    SelectedHistory,
    ResolverRequest,
    SearchQuery,
    Manual,
    Event,
    ExplicitTrial,
}
#[derive(Clone, PartialEq, Eq)]
pub struct WorkflowInput {
    pub role: WorkflowRole,
    pub source: WorkflowInputSource,
    pub text: String,
    pub fields: BTreeMap<ContextField, WorkflowValue>,
}
impl fmt::Debug for WorkflowInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkflowInput")
            .field("role", &self.role)
            .field("source", &self.source)
            .field("text_bytes", &self.text.len())
            .field("field_count", &self.fields.len())
            .finish()
    }
}
impl WorkflowInput {
    pub fn legacy(text: &str, item_id: Option<i64>) -> Self {
        let mut fields = BTreeMap::new();
        if let Some(id) = item_id {
            fields.insert(ContextField::ClipboardItemId, WorkflowValue::Number(id));
        }
        fields.insert(
            ContextField::ClipboardKind,
            WorkflowValue::Text("text".into()),
        );
        fields.insert(
            ContextField::ClipboardText,
            WorkflowValue::Text(text.into()),
        );
        Self {
            role: WorkflowRole::ClipboardAction,
            source: WorkflowInputSource::ExplicitTrial,
            text: text.into(),
            fields,
        }
    }
    pub fn source_item_id(&self) -> Option<i64> {
        match self.fields.get(&ContextField::ClipboardItemId) {
            Some(WorkflowValue::Number(id)) if *id > 0 => Some(*id),
            _ => None,
        }
    }
    pub fn validate(&self) -> Result<(), WorkflowError> {
        let invalid = |code| WorkflowError::new(code, None, "context");
        let (source, text_field) = match self.role {
            WorkflowRole::ClipboardAction => (
                WorkflowInputSource::SelectedHistory,
                Some(ContextField::ClipboardText),
            ),
            WorkflowRole::ClipboardCommitted
            | WorkflowRole::DownloadCreated
            | WorkflowRole::DownloadCompleted
            | WorkflowRole::DownloadFailed => (WorkflowInputSource::Event, None),
            WorkflowRole::DownloadResolve => (
                WorkflowInputSource::ResolverRequest,
                Some(ContextField::DownloadCurrentUrl),
            ),
            WorkflowRole::QuickLaunchCommand | WorkflowRole::QuickLaunchProvider => {
                (WorkflowInputSource::SearchQuery, Some(ContextField::Query))
            }
            WorkflowRole::DownloadAction => (WorkflowInputSource::Manual, None),
            WorkflowRole::ToolsAction => {
                (WorkflowInputSource::Manual, Some(ContextField::ManualText))
            }
        };
        if self.source != source
            && !(self.source == WorkflowInputSource::ExplicitTrial
                && self.role == WorkflowRole::ClipboardAction)
        {
            return Err(invalid(Code::IncompatibleContext));
        }
        if self.role == WorkflowRole::DownloadResolve {
            let count = |field| match self.fields.get(&field) {
                Some(WorkflowValue::TextList(items)) => items.len(),
                _ => 0,
            };
            if count(ContextField::DownloadHeaderNames) != count(ContextField::DownloadHeaderValues)
            {
                return Err(invalid(Code::InvalidResult));
            }
        }
        super::check_size(&self.text, super::MAX_TEXT_BYTES).map_err(invalid)?;
        for (&field, value) in &self.fields {
            let schema = field
                .schema(self.role)
                .ok_or_else(|| invalid(Code::IncompatibleContext))?;
            if value.value_type() != schema.value_type {
                return Err(invalid(Code::VariableTypeMismatch));
            }
            check_value(value).map_err(invalid)?;
        }
        if matches!(
            self.role,
            WorkflowRole::ClipboardAction | WorkflowRole::ClipboardCommitted
        ) {
            let kind = match self.fields.get(&ContextField::ClipboardKind) {
                Some(WorkflowValue::Text(kind)) => kind.as_str(),
                _ => return Err(invalid(Code::MissingContext)),
            };
            let required = match kind {
                "text" => ContextField::ClipboardText,
                "files" => ContextField::ClipboardPaths,
                "image" => ContextField::ClipboardWidth,
                _ => return Err(invalid(Code::InvalidResult)),
            };
            if self.role == WorkflowRole::ClipboardAction && !self.fields.contains_key(&required) {
                return Err(invalid(Code::MissingContext));
            }
            if self.role == WorkflowRole::ClipboardAction
                && kind == "image"
                && !self.fields.contains_key(&ContextField::ClipboardHeight)
            {
                return Err(invalid(Code::MissingContext));
            }
        }
        for schema in context_schema(self.role) {
            if !schema.optional && !self.fields.contains_key(&schema.field) {
                // Legacy custom-text trials have no source record, but never fabricate its identity.
                if self.source == WorkflowInputSource::ExplicitTrial
                    && schema.field == ContextField::ClipboardItemId
                {
                    continue;
                }
                return Err(invalid(Code::MissingContext));
            }
        }
        if self.source != WorkflowInputSource::ExplicitTrial {
            let expected = text_field
                .and_then(|field| self.fields.get(&field))
                .and_then(|value| match value {
                    WorkflowValue::Text(text) => Some(text.as_str()),
                    _ => None,
                })
                .unwrap_or_default();
            if self.text != expected {
                return Err(invalid(Code::IncompatibleContext));
            }
        }
        if matches!(
            self.role,
            WorkflowRole::ClipboardAction | WorkflowRole::ClipboardCommitted
        ) && self.source != WorkflowInputSource::ExplicitTrial
            && self.source_item_id().is_none()
        {
            return Err(invalid(Code::MissingContext));
        }
        if let Some(WorkflowValue::Number(stage)) = self.fields.get(&ContextField::DownloadStage)
            && !(0..8).contains(stage)
        {
            return Err(invalid(Code::InvalidResult));
        }
        Ok(())
    }
    /// Decode only the existing feature-adapter wire fields. No arbitrary paths are exposed to authors.
    pub fn from_host(
        role: WorkflowRole,
        context: &serde_json::Value,
    ) -> Result<Self, WorkflowError> {
        if serde_json::to_vec(context).map_or(true, |bytes| bytes.len() > crate::MAX_MANIFEST_BYTES)
        {
            return Err(WorkflowError::new(Code::TextTooLarge, None, "context"));
        }
        use ContextField as F;
        use WorkflowRole as R;
        let mut fields = BTreeMap::new();
        let mut invalid_type = false;
        let mut put = |field, value: &serde_json::Value, ty| {
            let parsed = match ty {
                WorkflowValueType::Text => value.as_str().map(|s| WorkflowValue::Text(s.into())),
                WorkflowValueType::Number => value.as_i64().map(WorkflowValue::Number),
                WorkflowValueType::Boolean => value.as_bool().map(WorkflowValue::Boolean),
                WorkflowValueType::TextList => value
                    .as_array()
                    .and_then(|items| {
                        items
                            .iter()
                            .map(|v| v.as_str().map(String::from))
                            .collect::<Option<Vec<_>>>()
                    })
                    .map(WorkflowValue::TextList),
            };
            if let Some(value) = parsed {
                fields.insert(field, value);
            } else if !value.is_null() {
                invalid_type = true;
            }
        };
        use WorkflowValueType as T;
        let (text, source) = match role {
            R::ClipboardAction | R::ClipboardCommitted => {
                let item = if role == R::ClipboardAction {
                    &context["selection"]
                } else {
                    context
                };
                put(F::ClipboardItemId, &item["item_id"], T::Number);
                // Old Clipboard callers omitted kind for selected text.
                put(
                    F::ClipboardKind,
                    item.get("kind")
                        .unwrap_or(&serde_json::Value::String("text".into())),
                    T::Text,
                );
                if role == R::ClipboardAction {
                    for (field, key, ty) in [
                        (F::ClipboardText, "text", T::Text),
                        (F::ClipboardPaths, "paths", T::TextList),
                        (F::ClipboardWidth, "width", T::Number),
                        (F::ClipboardHeight, "height", T::Number),
                    ] {
                        put(field, &item[key], ty);
                    }
                }
                (
                    item["text"].as_str().unwrap_or_default().to_owned(),
                    if role == R::ClipboardAction {
                        WorkflowInputSource::SelectedHistory
                    } else {
                        WorkflowInputSource::Event
                    },
                )
            }
            R::DownloadResolve => {
                let request = &context["request"];
                for (field, value, ty) in [
                    (F::DownloadOriginalUrl, &context["original_url"], T::Text),
                    (F::DownloadCurrentUrl, &request["source_url"], T::Text),
                    (F::DownloadStage, &context["stage"], T::Number),
                    (F::DownloadFileName, &request["file_name"], T::Text),
                    (
                        F::DownloadSaveDirectory,
                        &request["save_directory"],
                        T::Text,
                    ),
                    (F::DownloadCookie, &request["cookie"], T::Text),
                    (F::DownloadReferrer, &request["referrer"], T::Text),
                    (
                        F::DownloadSourcePageUrl,
                        &request["source_page"]["url"],
                        T::Text,
                    ),
                    (
                        F::DownloadSourcePageTitle,
                        &request["source_page"]["title"],
                        T::Text,
                    ),
                ] {
                    put(field, value, ty);
                }
                let headers = request["headers"].as_array().cloned().unwrap_or_default();
                for (field, key) in [
                    (F::DownloadHeaderNames, "name"),
                    (F::DownloadHeaderValues, "value"),
                ] {
                    put(
                        field,
                        &serde_json::Value::Array(headers.iter().map(|h| h[key].clone()).collect()),
                        T::TextList,
                    );
                }
                (
                    request["source_url"].as_str().unwrap_or_default().into(),
                    WorkflowInputSource::ResolverRequest,
                )
            }
            R::DownloadAction => {
                put(F::DownloadTaskIds, &context["task_ids"], T::TextList);
                (String::new(), WorkflowInputSource::Manual)
            }
            R::DownloadCreated | R::DownloadCompleted | R::DownloadFailed => {
                for (field, key, ty) in [
                    (F::DownloadTaskId, "task_id", T::Text),
                    (F::DownloadStatus, "status", T::Text),
                    (F::EventGeneration, "generation", T::Number),
                    (F::EventSequence, "sequence", T::Number),
                ] {
                    put(field, &context[key], ty);
                }
                (String::new(), WorkflowInputSource::Event)
            }
            R::QuickLaunchCommand | R::QuickLaunchProvider => {
                put(F::Query, &context["query"], T::Text);
                put(F::KeywordMode, &context["keyword"], T::Boolean);
                (
                    context["query"].as_str().unwrap_or_default().into(),
                    WorkflowInputSource::SearchQuery,
                )
            }
            R::ToolsAction => {
                let value = context
                    .get("input")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                put(
                    F::ManualText,
                    &serde_json::Value::String(value.into()),
                    T::Text,
                );
                (value.into(), WorkflowInputSource::Manual)
            }
        };
        if invalid_type {
            return Err(WorkflowError::new(
                Code::VariableTypeMismatch,
                None,
                "context",
            ));
        }
        let input = Self {
            role,
            source,
            text,
            fields,
        };
        input.validate()?;
        if matches!(role, R::ClipboardAction | R::ClipboardCommitted)
            && input.source_item_id().is_none()
        {
            return Err(WorkflowError::new(Code::MissingContext, None, "item_id"));
        }
        Ok(input)
    }
}

impl WorkflowInput {
    /// Convert the finite snapshot into the existing feature invocation envelope.
    pub fn host_context(&self) -> Result<serde_json::Value, WorkflowError> {
        self.validate()?;
        use ContextField as F;
        use WorkflowRole as R;
        use serde_json::{Value as J, json};
        let field = |field| match self.fields.get(&field) {
            Some(WorkflowValue::Text(value)) => json!(value),
            Some(WorkflowValue::Number(value)) => json!(value),
            Some(WorkflowValue::Boolean(value)) => json!(value),
            Some(WorkflowValue::TextList(value)) => json!(value),
            None => J::Null,
        };
        Ok(match self.role {
            R::ClipboardAction => {
                json!({"selection":{"item_id":field(F::ClipboardItemId),"kind":field(F::ClipboardKind),"text":field(F::ClipboardText),"paths":field(F::ClipboardPaths),"width":field(F::ClipboardWidth),"height":field(F::ClipboardHeight)}})
            }
            R::ClipboardCommitted => {
                json!({"item_id":field(F::ClipboardItemId),"kind":field(F::ClipboardKind)})
            }
            R::DownloadAction => json!({"task_ids":field(F::DownloadTaskIds)}),
            R::DownloadCreated | R::DownloadCompleted | R::DownloadFailed => {
                json!({"task_id":field(F::DownloadTaskId),"status":field(F::DownloadStatus),"generation":field(F::EventGeneration),"sequence":field(F::EventSequence)})
            }
            R::DownloadResolve => {
                let names = field(F::DownloadHeaderNames);
                let values = field(F::DownloadHeaderValues);
                let headers = names
                    .as_array()
                    .into_iter()
                    .flatten()
                    .zip(values.as_array().into_iter().flatten())
                    .map(|(name, value)| json!({"name":name,"value":value}))
                    .collect::<Vec<_>>();
                json!({"original_url":field(F::DownloadOriginalUrl),"stage":field(F::DownloadStage),"request":{"source_url":field(F::DownloadCurrentUrl),"save_directory":field(F::DownloadSaveDirectory),"file_name":field(F::DownloadFileName),"headers":headers,"cookie":field(F::DownloadCookie),"referrer":field(F::DownloadReferrer),"source_page":{"url":field(F::DownloadSourcePageUrl),"title":field(F::DownloadSourcePageTitle)}}})
            }
            R::QuickLaunchCommand | R::QuickLaunchProvider => {
                json!({"query":field(F::Query),"keyword":field(F::KeywordMode)})
            }
            R::ToolsAction => json!({"input":field(F::ManualText)}),
        })
    }
}
