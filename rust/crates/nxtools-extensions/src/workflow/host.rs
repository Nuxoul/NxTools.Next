//! Typed adapters for capabilities already published by the host.
use super::{
    WorkflowEffectError, WorkflowErrorCode as Code, WorkflowOutput as O, WorkflowValue as V,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, future::Future, pin::Pin};
use uuid::Uuid;

pub type WorkflowHostFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, WorkflowEffectError>> + Send + 'a>>;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowDownloadOperation {
    Pause,
    Resume,
    Cancel,
}
impl WorkflowDownloadOperation {
    pub const fn method(self) -> &'static str {
        match self {
            Self::Pause => "downloads.pause",
            Self::Resume => "downloads.resume",
            Self::Cancel => "downloads.cancel",
        }
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkflowClipboardContent {
    Text { text: String },
    Files { paths: Vec<String> },
    Image { width: u32, height: u32 },
}
#[derive(Clone, PartialEq, Eq)]
pub struct WorkflowClipboardItem {
    pub item_id: i64,
    pub content: WorkflowClipboardContent,
}
impl WorkflowClipboardItem {
    pub(super) fn outputs(self) -> Result<BTreeMap<O, V>, Code> {
        if self.item_id <= 0 {
            return Err(Code::InvalidResult);
        }
        let mut values = BTreeMap::from([(O::ItemId, V::Number(self.item_id))]);
        match self.content {
            WorkflowClipboardContent::Text { text } => {
                super::check_size(&text, super::MAX_TEXT_BYTES)?;
                values.insert(O::Kind, V::Text("text".into()));
                values.insert(O::Content, V::Text(text));
            }
            WorkflowClipboardContent::Files { paths } => {
                let value = V::TextList(paths);
                super::compile::check_value(&value)?;
                values.insert(O::Kind, V::Text("files".into()));
                values.insert(O::Paths, value);
            }
            WorkflowClipboardContent::Image { width, height } => {
                values.insert(O::Kind, V::Text("image".into()));
                values.insert(O::Width, V::Number(i64::from(width)));
                values.insert(O::Height, V::Number(i64::from(height)));
            }
        }
        Ok(values)
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct WorkflowDownloadTask {
    pub task_id: Uuid,
    pub status: String,
    pub source_url: String,
    pub file_name: Option<String>,
    pub save_directory: String,
}
impl WorkflowDownloadTask {
    pub(super) fn outputs(self) -> Result<BTreeMap<O, V>, Code> {
        if self.task_id.is_nil() {
            return Err(Code::InvalidResult);
        }
        let mut values = BTreeMap::from([
            (O::TaskId, V::Text(self.task_id.to_string())),
            (O::Status, V::Text(self.status)),
            (O::SourceUrl, V::Text(self.source_url)),
            (O::SaveDirectory, V::Text(self.save_directory)),
        ]);
        if let Some(name) = self.file_name {
            values.insert(O::FileName, V::Text(name));
        }
        for value in values.values() {
            super::compile::check_value(value)?;
        }
        Ok(values)
    }
}
#[derive(Clone, PartialEq, Eq)]
pub enum WorkflowHostOperation {
    Download {
        task_id: Uuid,
        operation: WorkflowDownloadOperation,
    },
    Open {
        target: String,
    },
    Program {
        executable: String,
        arguments: Vec<String>,
        working_directory: String,
    },
}
