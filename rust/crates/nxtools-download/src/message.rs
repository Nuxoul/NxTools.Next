use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    DownloadQueue, DownloadRequest, DownloadSchedule, DownloadStatus, DownloadTask, DownloadTaskId,
    RequestOrigin, ResourceValidator,
};

pub const DOWNLOAD_COMMAND_PROTOCOL_VERSION: u16 = 14;
pub const MAX_BROWSER_BATCH_ITEMS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserBlob {
    pub id: Uuid,
    pub file_name: String,
    pub media_type: Option<String>,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserDownloadSubmission {
    pub handoff_id: Uuid,
    pub request: DownloadRequest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserHandoffState {
    Pending,
    Held,
    Committed,
    Aborted,
    Expired,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserBatchSubmissionResult {
    pub handoff_id: Uuid,
    pub task_id: Option<DownloadTaskId>,
    pub duplicate: bool,
    pub fault: Option<DownloadFault>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadCommandEnvelope {
    pub protocol_version: u16,
    pub request_id: Uuid,
    pub origin: RequestOrigin,
    #[serde(flatten)]
    pub command: DownloadCommand,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadUrlRefreshContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<Vec<crate::DownloadRequestHeader>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookie: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referrer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadPausedUrlReplacement {
    pub task_id: DownloadTaskId,
    pub operation_id: Uuid,
    pub generation: u64,
    pub expected_revision: u64,
    pub expected_source_url: String,
    pub source_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refreshed_context: Option<DownloadUrlRefreshContext>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", content = "data", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum DownloadCommand {
    Probe {
        request: DownloadRequest,
    },
    ProbeRemoteZip {
        request: DownloadRequest,
        probe: DownloadProbe,
    },
    ProbeResolved {
        request: DownloadRequest,
        resolution: crate::DownloadResolutionOptions,
    },
    SubmitResolved {
        request: DownloadRequest,
        #[serde(default)]
        mode: DownloadSubmitMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        idempotency_key: Option<Uuid>,
        resolution: crate::DownloadResolutionOptions,
        #[serde(default, skip_serializing_if = "crate::is_false")]
        skip_probe: bool,
    },
    BrowserSubmitResolved {
        handoff_id: Uuid,
        request: DownloadRequest,
        #[serde(default)]
        mode: DownloadSubmitMode,
        resolution: crate::DownloadResolutionOptions,
    },
    BrowserPrepareHandoff {
        handoff_id: Uuid,
        request: DownloadRequest,
        open_dialog: bool,
        mode: DownloadSubmitMode,
    },
    BrowserAcceptHandoff {
        handoff_id: Uuid,
        request: DownloadRequest,
        mode: DownloadSubmitMode,
        resolution: crate::DownloadResolutionOptions,
    },
    BrowserHandoffStatus {
        handoff_id: Uuid,
    },
    BrowserCommitHandoff {
        handoff_id: Uuid,
        task_id: DownloadTaskId,
    },
    BrowserAbortHandoff {
        handoff_id: Uuid,
    },
    Submit {
        request: DownloadRequest,
        #[serde(default)]
        mode: DownloadSubmitMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        idempotency_key: Option<Uuid>,
    },
    SubmitWithBatch {
        request: DownloadRequest,
        #[serde(default)]
        mode: DownloadSubmitMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        idempotency_key: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        completion_batch_id: Option<Uuid>,
    },
    BrowserSubmit {
        handoff_id: Uuid,
        request: DownloadRequest,
        #[serde(default)]
        mode: DownloadSubmitMode,
    },
    BrowserBatchSubmit {
        submissions: Vec<BrowserDownloadSubmission>,
    },
    BrowserOpenDialog {
        handoff_id: Uuid,
        request: DownloadRequest,
    },
    BrowserOpenBlobDialog {
        handoff_id: Uuid,
        blob: BrowserBlob,
        save_directory: std::path::PathBuf,
    },
    BrowserImportBlob {
        handoff_id: Uuid,
        blob: BrowserBlob,
        save_directory: std::path::PathBuf,
        file_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        category_id: Option<String>,
        #[serde(default)]
        save_directory_explicit: bool,
    },
    BrowserDiscardBlob {
        handoff_id: Uuid,
        blob_id: Uuid,
    },
    ReplacePausedUrl(DownloadPausedUrlReplacement),
    CancelPausedUrlReplacement {
        task_id: DownloadTaskId,
        operation_id: Uuid,
    },
    Task {
        task_id: DownloadTaskId,
        action: DownloadTaskAction,
    },
    Batch {
        task_ids: Vec<DownloadTaskId>,
        action: DownloadBatchAction,
    },
    Queue {
        action: DownloadQueueAction,
    },
    SetGlobalSpeedLimit {
        bytes_per_second: Option<u64>,
    },
    Snapshot {
        query: DownloadQuery,
    },
    TaskDetail {
        task_id: DownloadTaskId,
    },
    Subscribe {
        after_sequence: Option<u64>,
        #[serde(default)]
        generation: Option<u64>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadSubmitMode {
    QueueOnly,
    #[default]
    StartNow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", content = "data", rename_all = "snake_case")]
pub enum DownloadTaskAction {
    Pause,
    Resume,
    Retry,
    Redownload,
    RetryWithAutoRename,
    Cancel,
    SetSpeedLimit {
        bytes_per_second: Option<u64>,
    },
    SetCompletionIntention {
        intention: crate::DownloadCompletionIntention,
    },
    MoveDirectory {
        target_directory: std::path::PathBuf,
    },
    RenameFile {
        file_name: String,
    },
    Remove {
        delete_artifact: bool,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadBatchAction {
    Pause,
    Resume,
    Retry,
    Redownload,
    Cancel,
    Remove,
    RemoveWithArtifact,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", content = "data", rename_all = "snake_case")]
pub enum DownloadQueueAction {
    Move {
        queue_id: String,
        task_ids: Vec<DownloadTaskId>,
        placement: DownloadQueuePlacement,
    },
    AssignTasks {
        queue_id: String,
        task_ids: Vec<DownloadTaskId>,
    },
    SetCompletionIntention {
        queue_id: String,
        intention: crate::DownloadCompletionIntention,
        #[serde(default)]
        baseline: Option<crate::DownloadCompletionIntention>,
    },
    SetMaxConcurrent {
        queue_id: String,
        max_concurrent_tasks: u16,
    },
    SetSchedule {
        queue_id: String,
        schedule: Option<DownloadSchedule>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadQueuePlacement {
    Top,
    Up,
    Down,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DownloadQuery {
    #[serde(default)]
    pub statuses: Vec<DownloadStatus>,
    pub search: Option<String>,
    pub limit: Option<u32>,
    #[serde(default)]
    pub compact: bool,
}

impl DownloadQuery {
    pub fn compact() -> Self {
        Self {
            compact: true,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadCommandResult {
    pub request_id: Uuid,
    #[serde(flatten)]
    pub outcome: DownloadCommandOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", content = "data", rename_all = "snake_case")]
pub enum DownloadCommandOutcome {
    Accepted {
        task_id: Option<DownloadTaskId>,
    },
    Subscribed {
        generation: u64,
        sequence: u64,
        snapshot_required: bool,
    },
    IdempotentAccepted {
        task_id: DownloadTaskId,
        duplicate: bool,
    },
    BrowserAccepted {
        task_id: DownloadTaskId,
        duplicate: bool,
    },
    BrowserBatchAccepted {
        results: Vec<BrowserBatchSubmissionResult>,
    },
    BrowserDialogAccepted {
        handoff_id: Uuid,
        duplicate: bool,
    },
    BrowserHandoff {
        handoff_id: Uuid,
        state: BrowserHandoffState,
        task_id: Option<DownloadTaskId>,
    },
    Batch {
        results: Vec<DownloadBatchItemResult>,
    },
    QueueChanged {
        queue: DownloadQueue,
    },
    Probe(DownloadProbe),
    RemoteZipPreview(Box<crate::RemoteZipPreview>),
    Snapshot(DownloadSnapshot),
    TaskDetail(Box<DownloadTaskDetail>),
    Rejected {
        fault: DownloadFault,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadBatchItemResult {
    pub task_id: DownloadTaskId,
    pub fault: Option<DownloadFault>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadProbe {
    pub final_url: String,
    pub file_name: Option<String>,
    pub total_bytes: Option<u64>,
    pub supports_ranges: bool,
    pub content_type: Option<String>,
    pub validator: ResourceValidator,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<DownloadMediaProbe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Box<crate::DownloadProbeResolution>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_observation: Option<DownloadServerObservation>,
}

/// One successful response's endpoint and time to headers, including connection setup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadServerObservation {
    pub host: String,
    pub peer_ip: Option<std::net::IpAddr>,
    pub route_kind: DownloadRouteKind,
    pub response_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadRouteKind {
    Direct,
    ManualProxy,
    SystemPolicy,
}

impl DownloadRouteKind {
    pub const fn diagnostic_name(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::ManualProxy => "manual_proxy",
            Self::SystemPolicy => "system_policy",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum DownloadMediaProbe {
    Hls(HlsProbe),
    Dash(DashProbe),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashProbe {
    pub video_tracks: Vec<DashTrackProbe>,
    pub audio_tracks: Vec<DashTrackProbe>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DashTrackProbe {
    pub representation_id: String,
    pub bandwidth: u64,
    pub resolution: Option<(u32, u32)>,
    pub codecs: String,
    pub mime_type: String,
    pub language: Option<String>,
    pub segment_count: u32,
    pub has_initialization: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HlsAudioTrackProbe {
    pub group_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist_url: Option<String>,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub autoselect: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HlsProbe {
    pub is_master: bool,
    pub variants: Vec<HlsVariantProbe>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub audio_tracks: Vec<HlsAudioTrackProbe>,
}

impl HlsProbe {
    pub fn default_audio_track_for_variant(
        &self,
        variant: &HlsVariantProbe,
    ) -> Option<&HlsAudioTrackProbe> {
        let group_id = variant.audio_group.as_deref()?;
        let mut fallback: Option<&HlsAudioTrackProbe> = None;
        let mut autoselect: Option<&HlsAudioTrackProbe> = None;
        for track in &self.audio_tracks {
            if track.group_id != group_id || track.playlist_url.is_none() {
                continue;
            }
            if track.is_default {
                return Some(track);
            }
            if track.autoselect && autoselect.is_none() {
                autoselect = Some(track);
            }
            if fallback.is_none() {
                fallback = Some(track);
            }
        }
        autoselect.or(fallback)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HlsVariantProbe {
    pub playlist_url: String,
    pub bandwidth: u64,
    pub average_bandwidth: Option<u64>,
    pub resolution: Option<(u32, u32)>,
    pub frame_rate_milli: Option<u32>,
    pub codecs: String,
    pub audio_group: Option<String>,
    pub subtitles_group: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadTaskSummary {
    pub task_id: DownloadTaskId,
    pub origin: RequestOrigin,
    pub status: DownloadStatus,
    pub created_at_unix_ms: i64,
    pub updated_at_unix_ms: i64,
    pub completed_at_unix_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer_statistics: Option<crate::DownloadTransferStatistics>,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub file_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_path: Option<std::path::PathBuf>,
    pub source_url: String,
    pub category_name: Option<String>,
    pub category_id: Option<String>,
    pub error: Option<DownloadFault>,
    pub queue_eligible: bool,
    pub has_final_artifact: bool,
    pub scheduled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_for_space_bytes: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadSnapshot {
    pub generation: u64,
    pub sequence: u64,
    pub tasks: Vec<DownloadTask>,
    pub queues: Vec<DownloadQueue>,
    pub aggregate_metrics: DownloadAggregateMetrics,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub task_details: Vec<crate::DownloadEngineTask>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub task_summaries: Vec<DownloadTaskSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadTaskDetail {
    pub task: crate::DownloadEngineTask,
    pub segments: Vec<crate::DownloadSegment>,
    pub timeline: Vec<DownloadTaskTimelineEntry>,
    #[serde(default)]
    pub paused_url_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadTaskTimelineEntry {
    pub sequence: u64,
    pub occurred_at_unix_ms: i64,
    pub event: DownloadTaskTimelineEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum DownloadTaskTimelineEvent {
    TaskCreated,
    StatusChanged { status: DownloadStatus },
    TransferPlanChanged { segment_count: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DownloadAggregateMetrics {
    pub active_tasks: u32,
    pub downloaded_bytes_per_second: u64,
    pub disk_write_bytes_per_second: u64,
    pub active_connections: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadEventEnvelope {
    #[serde(default)]
    pub generation: u64,
    pub sequence: u64,
    pub emitted_at_unix_ms: i64,
    #[serde(flatten)]
    pub event: DownloadEvent,
}

#[derive(Debug)]
pub struct DownloadEventSequencer {
    sequence: AtomicU64,
}

impl DownloadEventSequencer {
    pub const fn new(after_sequence: u64) -> Self {
        Self {
            sequence: AtomicU64::new(after_sequence),
        }
    }

    pub fn next(
        &self,
        emitted_at_unix_ms: i64,
        event: DownloadEvent,
    ) -> Result<DownloadEventEnvelope, DownloadEventSequenceError> {
        self.next_with_generation(0, emitted_at_unix_ms, event)
    }

    pub fn next_with_generation(
        &self,
        generation: u64,
        emitted_at_unix_ms: i64,
        event: DownloadEvent,
    ) -> Result<DownloadEventEnvelope, DownloadEventSequenceError> {
        let previous = self
            .sequence
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |sequence| {
                sequence.checked_add(1)
            })
            .map_err(|_| DownloadEventSequenceError::Exhausted)?;
        Ok(DownloadEventEnvelope {
            generation,
            sequence: previous + 1,
            emitted_at_unix_ms,
            event,
        })
    }

    pub fn current(&self) -> u64 {
        self.sequence.load(Ordering::Acquire)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum DownloadEventSequenceError {
    #[error("download event sequence is exhausted")]
    Exhausted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum DownloadEvent {
    TaskChanged {
        task: Box<DownloadTask>,
    },
    TaskRemoved {
        task_id: DownloadTaskId,
    },
    TaskProgress {
        progress: DownloadProgress,
    },
    CommandRejected {
        request_id: Uuid,
        fault: DownloadFault,
    },
    SnapshotRequired {
        expected_sequence: u64,
        observed_sequence: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_generation: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        observed_generation: Option<u64>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadProgress {
    pub task_id: DownloadTaskId,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub bytes_per_second: u64,
    pub active_connections: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segments: Vec<DownloadSegmentProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finishing: Option<DownloadFinishingProgress>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadFinishingStage {
    Concatenating,
    Muxing,
    Verifying,
    Publishing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadFinishingProgress {
    pub stage: DownloadFinishingStage,
    pub completed: u64,
    pub total: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadSegmentProgress {
    pub segment_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_byte: Option<u64>,
    pub downloaded_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadFault {
    pub code: DownloadFaultCode,
    pub message: String,
    pub retryable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadFaultCode {
    InvalidRequest,
    NotFound,
    InvalidState,
    Storage,
    DestinationExists,
    Network,
    Protocol,
    UnexpectedWebPage,
    Permission,
    DiskFull,
    FileInUse,
    StorageDisconnected,
    Cancelled,
    Unavailable,
    ResolutionRequired,
    Internal,
}
