mod icon_colors;
pub(crate) type SourceIconColors = Vec<(PathBuf, Option<[u8; 3]>)>;
mod thumbnails;

use std::any::Any;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
    mpsc::{self, SyncSender},
};
use std::thread::{self, JoinHandle};

use anyhow::{Context, Result};
use async_channel::{Receiver, Sender};
#[cfg(test)]
use nxtools_clipboard::ClipboardHistoryPage;
use nxtools_clipboard::{
    CaptureOutcome, CaptureSource, ClipboardArchiveExportReport, ClipboardArchiveImportReport,
    ClipboardCategory, ClipboardDatabaseBackupReport, ClipboardDatabaseCompactionReport,
    ClipboardHistory, ClipboardHistoryCounts, ClipboardHistoryError, ClipboardNativeFormat,
    ClipboardPageCursor, ClipboardRetentionPolicy, ClipboardSearchScope,
    ClipboardStorageMigrationReport, FilesCapture, ImageCapture, TextCapture,
};
use nxtools_core::AppConfig;
use nxtools_protocol::ClipboardCapture;
use sha2::{Digest, Sha256};
use tracing::{error, info, warn};

const CHANNEL_CAPACITY: usize = 256;
const RETENTION_INTERVAL_MS: i64 = 60 * 60 * 1000;
const LEGACY_RESET_MARKER_FILE: &str = ".nxtools-clipboard-legacy-reset-v1";
const COMMIT_NOTIFICATION_CAPACITY: usize = 64;
const MAX_COMMIT_SUBSCRIPTIONS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClipboardCommitChange {
    Inserted,
    Updated,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClipboardCommitCausality {
    pub root_operation_id: uuid::Uuid,
    pub origin_plugin: Option<String>,
    pub invoked_handlers: Vec<String>,
    pub depth: u8,
    pub derived_from: Option<i64>,
}

impl ClipboardCommitCausality {
    pub(crate) fn capture() -> Self {
        Self {
            root_operation_id: uuid::Uuid::new_v4(),
            origin_plugin: None,
            invoked_handlers: Vec::new(),
            depth: 0,
            derived_from: None,
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            !self.root_operation_id.is_nil(),
            "invalid clipboard operation identity"
        );
        anyhow::ensure!(
            self.depth <= 4 && self.invoked_handlers.len() <= 4,
            "clipboard causality limit exceeded"
        );
        anyhow::ensure!(
            self.origin_plugin
                .as_ref()
                .is_none_or(|id| !id.is_empty() && id.len() <= 128),
            "invalid clipboard origin"
        );
        for (index, handler) in self.invoked_handlers.iter().enumerate() {
            anyhow::ensure!(
                !handler.is_empty() && handler.len() <= 256,
                "invalid clipboard handler identity"
            );
            anyhow::ensure!(
                !self.invoked_handlers[..index].contains(handler),
                "clipboard handler reentry"
            );
        }
        anyhow::ensure!(
            self.derived_from.is_none_or(|id| id > 0),
            "invalid source item identity"
        );
        Ok(())
    }
}

/// Metadata only: consuming this queue never consumes UI replies or exposes capture payloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClipboardCommitted {
    pub item_id: i64,
    pub kind: nxtools_clipboard::ClipboardKind,
    pub change: ClipboardCommitChange,
    pub causality: ClipboardCommitCausality,
}

pub(crate) struct ClipboardCommitSubscription {
    pub receiver: Receiver<ClipboardCommitted>,
    dropped: Arc<AtomicU64>,
    contended: Arc<AtomicU64>,
    contended_at_subscription: u64,
}

impl ClipboardCommitSubscription {
    pub(crate) fn dropped_count(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed).saturating_add(
            self.contended
                .load(Ordering::Relaxed)
                .saturating_sub(self.contended_at_subscription),
        )
    }
}

struct CommitSubscriber {
    sender: Sender<ClipboardCommitted>,
    dropped: Arc<AtomicU64>,
}

#[derive(Default)]
struct CommitNotifications {
    subscribers: Mutex<Vec<CommitSubscriber>>,
    contended: Arc<AtomicU64>,
}

impl CommitNotifications {
    fn publish(&self, committed: &ClipboardCommitted) {
        // Never wait for a subscriber or execute consumer code on the database worker.
        let Ok(mut subscribers) = self.subscribers.try_lock() else {
            self.contended.fetch_add(1, Ordering::Relaxed);
            return;
        };
        subscribers.retain(|subscriber| !subscriber.sender.is_closed());
        for subscriber in subscribers.iter() {
            if subscriber.sender.try_send(committed.clone()).is_err() {
                subscriber.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

// The actor owns this state for its entire lifetime. The handle only mirrors the
// paths needed by callers to label maintenance operations and update configuration.
struct ClipboardWorkerState {
    history: ClipboardHistory,
    asset_directory: PathBuf,
    retention: ClipboardRetentionPolicy,
    capacity_mib: u32,
    last_cleanup_at_unix_ms: i64,
    icon_colors: icon_colors::IconColorCache,
}

type HistoryOperation = Box<dyn FnOnce(&mut ClipboardWorkerState) -> Box<dyn Any + Send> + Send>;

#[derive(Clone)]
struct QueryCancellation {
    latest_generation: Arc<AtomicU64>,
    generation: u64,
}

/// Reply channel of a worker job. Blocking callers keep the `std::sync::mpsc` rendezvous while
/// async callers get an `async_channel` sender that the worker thread can fill without blocking.
enum JobReply {
    Blocking(SyncSender<Box<dyn Any + Send>>),
    Async(Sender<Box<dyn Any + Send>>),
}

impl JobReply {
    /// Delivers one job outcome from the worker thread. A closed receiver is not an error: the
    /// caller already gave up on the reply.
    fn deliver(self, reply: Box<dyn Any + Send>) {
        match self {
            Self::Blocking(sender) => {
                let _ = sender.send(reply);
            }
            Self::Async(sender) => {
                let _ = sender.try_send(reply);
            }
        }
    }
}

enum ClipboardWriteRequest {
    Job {
        operation: HistoryOperation,
        reply: JobReply,
        cancellation: Option<QueryCancellation>,
        cancelled_result: Option<Box<dyn FnOnce() -> Box<dyn Any + Send> + Send>>,
    },
    Capture {
        capture: Box<ClipboardCapture>,
        causality: ClipboardCommitCausality,
        reply: Option<JobReply>,
    },
    Cleanup {
        policy: ClipboardRetentionPolicy,
        now_unix_ms: i64,
    },
    SetRetention(ClipboardRetentionPolicy),
    Shutdown {
        reply: SyncSender<()>,
    },
}

#[derive(Debug, Clone)]
struct ClipboardStoragePaths {
    database_path: PathBuf,
    asset_directory: PathBuf,
}

#[derive(Clone)]
pub(crate) struct ClipboardCaptureWorkerHandle {
    sender: Sender<ClipboardWriteRequest>,
    paths: Arc<Mutex<ClipboardStoragePaths>>,
    query_generation: Arc<AtomicU64>,
    join: Arc<Mutex<Option<JoinHandle<()>>>>,
    commits: Arc<CommitNotifications>,
}

impl ClipboardCaptureWorkerHandle {
    #[cfg(any(test, debug_assertions))]
    pub(crate) fn spawn(
        database_path: impl AsRef<Path>,
        asset_directory: impl AsRef<Path>,
        retention: ClipboardRetentionPolicy,
        now_unix_ms: i64,
    ) -> Result<Self> {
        Self::spawn_with_capacity(database_path, asset_directory, retention, now_unix_ms, 0)
    }

    pub(crate) fn spawn_with_capacity(
        database_path: impl AsRef<Path>,
        asset_directory: impl AsRef<Path>,
        retention: ClipboardRetentionPolicy,
        now_unix_ms: i64,
        capacity_mib: u32,
    ) -> Result<Self> {
        Self::spawn_inner(
            database_path,
            asset_directory,
            retention,
            now_unix_ms,
            capacity_mib,
            #[cfg(test)]
            None,
        )
    }

    #[cfg(test)]
    fn spawn_with_maintenance_hook_for_test(
        database_path: impl AsRef<Path>,
        asset_directory: impl AsRef<Path>,
        retention: ClipboardRetentionPolicy,
        now_unix_ms: i64,
        before_maintenance: Box<dyn FnOnce() + Send>,
    ) -> Result<Self> {
        Self::spawn_inner(
            database_path,
            asset_directory,
            retention,
            now_unix_ms,
            0,
            Some(before_maintenance),
        )
    }

    fn spawn_inner(
        database_path: impl AsRef<Path>,
        asset_directory: impl AsRef<Path>,
        retention: ClipboardRetentionPolicy,
        now_unix_ms: i64,
        capacity_mib: u32,
        #[cfg(test)] before_maintenance: Option<Box<dyn FnOnce() + Send>>,
    ) -> Result<Self> {
        let database_path = database_path.as_ref().to_owned();
        let asset_directory = asset_directory.as_ref().to_owned();
        let storage_root = database_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_owned();
        let paths = Arc::new(Mutex::new(ClipboardStoragePaths {
            database_path: database_path.clone(),
            asset_directory: asset_directory.clone(),
        }));
        let (sender, receiver) = async_channel::bounded(CHANNEL_CAPACITY);
        let (startup_sender, startup_receiver) = mpsc::sync_channel(1);
        let commits = Arc::new(CommitNotifications::default());
        let worker_commits = Arc::clone(&commits);
        let worker_database_path = database_path.clone();
        let worker_asset_directory = asset_directory.clone();
        let worker_thread = thread::Builder::new()
            .name("clipboard-history-worker".into())
            .spawn(move || {
                let startup = (|| -> Result<ClipboardHistory> {
                    reset_legacy_clipboard_storage(&storage_root)?;
                    fs::create_dir_all(&worker_asset_directory)
                        .with_context(|| "failed to create clipboard asset directory")?;
                    ClipboardHistory::open(&worker_database_path)
                        .map_err(anyhow::Error::from)
                        .context("failed to open clipboard history")
                })();
                match startup {
                    Ok(mut history) => {
                        // Unblock DesktopRuntime::initialize and GPUI window creation as soon as
                        // the SQLite store is open; run retention cleanup and legacy image blob
                        // compaction off the startup critical path before draining worker commands.
                        let _ = startup_sender.send(Ok(()));
                        #[cfg(test)]
                        if let Some(hook) = before_maintenance {
                            hook();
                        }
                        let cleanup_started = std::time::Instant::now();
                        match history.cleanup(retention, now_unix_ms) {
                            Ok(report) => {
                                if !report.purged_asset_paths.is_empty() {
                                    purge_managed_assets(
                                        &worker_asset_directory,
                                        &report.purged_asset_paths,
                                        "startup_cleanup",
                                    );
                                }
                                if report.soft_deleted > 0 || report.purged > 0 {
                                    info!(
                                        event = "clipboard.startup_cleanup.completed",
                                        soft_deleted = report.soft_deleted,
                                        purged = report.purged,
                                        purged_assets = report.purged_asset_paths.len(),
                                        elapsed_ms = cleanup_started.elapsed().as_millis() as u64,
                                        "completed deferred clipboard startup retention cleanup"
                                    );
                                }
                            }
                            Err(_) => {
                                warn!(
                                    event = "clipboard.startup_cleanup.failed",
                                    "failed to run deferred clipboard retention cleanup on startup"
                                );
                            }
                        }
                        let compaction_started = std::time::Instant::now();
                        match history.prune_redundant_image_native_formats() {
                            Ok(purged) if !purged.is_empty() => {
                                let reclaimed = purged.len();
                                purge_managed_assets(
                                    &worker_asset_directory,
                                    &purged,
                                    "startup_image_native_format_compaction",
                                );
                                info!(
                                    event = "clipboard.image_native_formats.compacted",
                                    reclaimed_count = reclaimed,
                                    elapsed_ms = compaction_started.elapsed().as_millis() as u64,
                                    "reclaimed redundant image native format assets on startup"
                                );
                            }
                            Ok(_) => {}
                            Err(_) => {
                                warn!(
                                    event = "clipboard.image_native_formats.compaction_failed",
                                    "failed to prune redundant image native format rows on startup"
                                );
                            }
                        }
                        enforce_capacity(
                            &mut history,
                            &worker_asset_directory,
                            capacity_mib,
                            now_unix_ms,
                        );
                        run_worker(
                            ClipboardWorkerState {
                                history,
                                asset_directory: worker_asset_directory,
                                retention,
                                capacity_mib,
                                last_cleanup_at_unix_ms: now_unix_ms,
                                icon_colors: icon_colors::IconColorCache::default(),
                            },
                            receiver,
                            worker_commits,
                        );
                    }
                    Err(error) => {
                        let _ = startup_sender.send(Err(error.to_string()));
                    }
                }
            })
            .context("failed to start clipboard history worker")?;
        startup_receiver
            .recv()
            .context("clipboard history worker stopped during startup")?
            .map_err(anyhow::Error::msg)?;
        Ok(Self {
            sender,
            paths,
            query_generation: Arc::new(AtomicU64::new(0)),
            join: Arc::new(Mutex::new(Some(worker_thread))),
            commits,
        })
    }

    pub(crate) fn database_path(&self) -> PathBuf {
        self.paths
            .lock()
            .map(|paths| paths.database_path.clone())
            .unwrap_or_else(|poisoned| poisoned.into_inner().database_path.clone())
    }

    pub(crate) async fn source_icon_colors_async(
        &self,
        paths: Vec<PathBuf>,
    ) -> Result<SourceIconColors> {
        let (sender, receiver) = async_channel::bounded(1);
        self.sender.try_send(ClipboardWriteRequest::Job {
            operation: Box::new(move |state| {
                let started = std::time::Instant::now();
                let correlation_id = uuid::Uuid::new_v4();
                info!(event="clipboard.icon_palette.started", %correlation_id, count=paths.len().min(4));
                let mut results = SourceIconColors::new();
                let mut cache_hits = 0_usize;
                for path in paths.into_iter().take(4) {
                    let (color, cached) = state.icon_colors.get(&state.asset_directory, &path);
                    cache_hits += usize::from(cached);
                    results.push((path, color));
                }
                info!(event="clipboard.icon_palette.completed", %correlation_id, count=results.len(), cache_hits,
                    unavailable=results.iter().filter(|(_,color)| color.is_none()).count(), elapsed_ms=started.elapsed().as_millis());
                Box::new(results)
            }),
            reply: JobReply::Async(sender), cancellation: None, cancelled_result: None,
        }).map_err(|_| anyhow::anyhow!("icon palette worker unavailable"))?;
        receiver
            .recv()
            .await
            .context("icon palette reply unavailable")?
            .downcast::<SourceIconColors>()
            .map(|result| *result)
            .map_err(|_| anyhow::anyhow!("icon palette reply type mismatch"))
    }

    /// Disposable derivatives never supersede history queries or mutate original payloads.
    pub(crate) async fn list_thumbnails_async(
        &self,
        paths: Vec<PathBuf>,
    ) -> Result<Vec<(PathBuf, Option<PathBuf>)>> {
        let (reply_sender, reply_receiver) = async_channel::bounded(1);
        self.sender.try_send(ClipboardWriteRequest::Job {
            operation: Box::new(move |state| {
                let started = std::time::Instant::now();
                let correlation_id = uuid::Uuid::new_v4();
                let mut results = Vec::new();
                let mut failures = 0_usize;
                for path in paths.into_iter().take(4) {
                    let thumbnail = thumbnails::ensure_thumbnail(&state.asset_directory, &path).ok();
                    failures += usize::from(thumbnail.is_none());
                    results.push((path, thumbnail));
                }
                if failures > 0 {
                    warn!(event = "clipboard.thumbnail.batch_failed", %correlation_id,
                        requested = results.len(), failures, elapsed_ms = started.elapsed().as_millis(),
                        failure_kind = "source_or_cache", "list thumbnail batch completed with unavailable derivatives");
                }
                Box::new(results)
            }),
            reply: JobReply::Async(reply_sender), cancellation: None, cancelled_result: None,
        }).map_err(|_| anyhow::anyhow!("thumbnail worker unavailable"))?;
        let reply = reply_receiver
            .recv()
            .await
            .context("thumbnail reply unavailable")?;
        reply
            .downcast::<Vec<(PathBuf, Option<PathBuf>)>>()
            .map(|result| *result)
            .map_err(|_| anyhow::anyhow!("thumbnail reply type mismatch"))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn query_summary_page_async(
        &self,
        query: &str,
        category_id: &str,
        scope: ClipboardSearchScope,
        offset: usize,
        limit: usize,
        known_total: Option<usize>,
        cursor: Option<ClipboardPageCursor>,
        filters: nxtools_clipboard::ClipboardHistoryFilter,
    ) -> Result<nxtools_clipboard::ClipboardSummaryPage, ClipboardHistoryError> {
        let generation = self
            .query_generation
            .fetch_add(1, Ordering::AcqRel)
            .saturating_add(1);
        let cancellation = QueryCancellation {
            latest_generation: Arc::clone(&self.query_generation),
            generation,
        };
        let query = query.to_owned();
        let category_id = category_id.to_owned();
        self.async_request_inner(Some(cancellation), move |history| {
            history.filtered_summary_page(
                &query,
                &category_id,
                scope,
                offset,
                limit,
                cursor,
                known_total,
                &filters,
            )
        })
        .await
    }

    pub(crate) async fn active_item_async(
        &self,
        item_id: i64,
    ) -> Result<nxtools_clipboard::ClipboardItem, ClipboardHistoryError> {
        self.async_request_inner(None, move |history| history.active_item(item_id))
            .await
    }

    pub(crate) async fn open_targets_async(
        &self,
        item_ids: Vec<i64>,
    ) -> Result<Vec<(i64, Vec<nxtools_clipboard::ClipboardOpenTarget>)>, ClipboardHistoryError>
    {
        self.async_request_inner(None, move |history| {
            item_ids
                .into_iter()
                .take(4)
                .map(|id| {
                    history
                        .active_item(id)
                        .map(|item| (id, nxtools_clipboard::resolve_open_targets(&item)))
                })
                .collect()
        })
        .await
    }

    pub(crate) async fn action_item_async(
        &self,
        item_id: i64,
    ) -> Result<(nxtools_clipboard::ClipboardItem, Vec<ClipboardNativeFormat>), ClipboardHistoryError>
    {
        self.async_request_inner(None, move |history| {
            history.active_item_with_native_formats(item_id)
        })
        .await
    }

    pub(crate) async fn summary_page_containing_item_async(
        &self,
        item_id: i64,
        limit: usize,
    ) -> Result<(usize, nxtools_clipboard::ClipboardSummaryPage), ClipboardHistoryError> {
        self.async_request_inner(None, move |history| {
            history.summary_page_containing_item(item_id, limit)
        })
        .await
    }

    /// Queues a category page query and awaits the worker reply without blocking this thread.
    #[cfg(test)]
    pub(crate) async fn query_category_page_async(
        &self,
        query: &str,
        category_id: &str,
        scope: ClipboardSearchScope,
        offset: usize,
        limit: usize,
        known_total: Option<usize>,
    ) -> Result<ClipboardHistoryPage, ClipboardHistoryError> {
        self.query_category_page_async_with_cursor(
            query,
            category_id,
            scope,
            offset,
            limit,
            None,
            known_total,
        )
        .await
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    async fn query_category_page_async_with_cursor(
        &self,
        query: &str,
        category_id: &str,
        scope: ClipboardSearchScope,
        offset: usize,
        limit: usize,
        cursor: Option<ClipboardPageCursor>,
        known_total: Option<usize>,
    ) -> Result<ClipboardHistoryPage, ClipboardHistoryError> {
        let generation = self
            .query_generation
            .fetch_add(1, Ordering::AcqRel)
            .saturating_add(1);
        let cancellation = QueryCancellation {
            latest_generation: Arc::clone(&self.query_generation),
            generation,
        };
        let query = query.to_owned();
        let category_id = category_id.to_owned();
        self.async_request_inner(Some(cancellation), move |history| {
            if let Some(cursor) = cursor {
                history.query_category_page_after(
                    &query,
                    &category_id,
                    scope,
                    cursor,
                    limit,
                    known_total,
                )
            } else {
                history.query_category_page_with_total(
                    &query,
                    &category_id,
                    scope,
                    offset,
                    limit,
                    known_total,
                )
            }
        })
        .await
    }

    /// Queues a counts query and awaits the worker reply without blocking this thread.
    pub(crate) async fn counts_async(
        &self,
    ) -> Result<ClipboardHistoryCounts, ClipboardHistoryError> {
        self.async_request(|history| history.counts()).await
    }

    /// Queues a category listing and awaits the worker reply without blocking this thread.
    pub(crate) async fn categories_async(
        &self,
    ) -> Result<Vec<ClipboardCategory>, ClipboardHistoryError> {
        self.async_request(|history| history.categories()).await
    }

    /// Queues a category source listing and awaits the worker reply without blocking this thread.
    pub(crate) async fn category_sources_async(
        &self,
        category_id: &str,
    ) -> Result<Vec<String>, ClipboardHistoryError> {
        let category_id = category_id.to_owned();
        self.async_request(move |history| history.category_sources(&category_id))
            .await
    }
    pub(crate) async fn source_process_names_async(
        &self,
    ) -> Result<Vec<String>, ClipboardHistoryError> {
        self.async_request(|history| history.source_process_names())
            .await
    }

    pub(crate) async fn create_category_async(
        &self,
        name: &str,
    ) -> Result<ClipboardCategory, ClipboardHistoryError> {
        let name = name.to_owned();
        self.async_request(move |history| history.create_category(&name))
            .await
    }

    pub(crate) async fn rename_category_async(
        &self,
        category_id: &str,
        name: &str,
    ) -> Result<ClipboardCategory, ClipboardHistoryError> {
        let category_id = category_id.to_owned();
        let name = name.to_owned();
        self.async_request(move |history| history.rename_category(&category_id, &name))
            .await
    }

    pub(crate) async fn delete_category_async(
        &self,
        category_id: &str,
    ) -> Result<(), ClipboardHistoryError> {
        let category_id = category_id.to_owned();
        self.async_request(move |history| history.delete_category(&category_id))
            .await
    }

    pub(crate) async fn reorder_categories_async(
        &self,
        ordered_ids: &[String],
    ) -> Result<Vec<ClipboardCategory>, ClipboardHistoryError> {
        let ordered_ids = ordered_ids.to_vec();
        self.async_request(move |history| history.reorder_categories(&ordered_ids))
            .await
    }

    pub(crate) async fn add_category_source_async(
        &self,
        category_id: &str,
        process_name: &str,
    ) -> Result<Vec<String>, ClipboardHistoryError> {
        let category_id = category_id.to_owned();
        let process_name = process_name.to_owned();
        self.async_request(move |history| history.add_category_source(&category_id, &process_name))
            .await
    }

    pub(crate) async fn remove_category_source_async(
        &self,
        category_id: &str,
        process_name: &str,
    ) -> Result<Vec<String>, ClipboardHistoryError> {
        let category_id = category_id.to_owned();
        let process_name = process_name.to_owned();
        self.async_request(move |history| {
            history.remove_category_source(&category_id, &process_name)
        })
        .await
    }

    pub(crate) async fn replace_category_sources_async(
        &self,
        category_id: &str,
        process_names: &[String],
    ) -> Result<Vec<String>, ClipboardHistoryError> {
        let category_id = category_id.to_owned();
        let process_names = process_names.to_vec();
        self.async_request(move |history| {
            history.replace_category_sources(&category_id, &process_names)
        })
        .await
    }

    pub(crate) async fn set_favorite_async(
        &self,
        item_id: i64,
        value: bool,
    ) -> Result<nxtools_clipboard::ClipboardItem, ClipboardHistoryError> {
        self.async_request(move |history| history.set_favorite(item_id, value))
            .await
    }

    pub(crate) async fn set_pinned_async(
        &self,
        item_id: i64,
        value: bool,
    ) -> Result<nxtools_clipboard::ClipboardItem, ClipboardHistoryError> {
        self.async_request(move |history| history.set_pinned(item_id, value))
            .await
    }

    pub(crate) async fn soft_delete_async(
        &self,
        item_id: i64,
        deleted_at_unix_ms: i64,
    ) -> Result<(), ClipboardHistoryError> {
        self.async_request(move |history| history.soft_delete(item_id, deleted_at_unix_ms))
            .await
    }

    pub(crate) async fn restore_async(
        &self,
        item_id: i64,
    ) -> Result<nxtools_clipboard::ClipboardItem, ClipboardHistoryError> {
        self.async_request(move |history| history.restore(item_id))
            .await
    }

    pub(crate) async fn mark_used_async(
        &self,
        item_id: i64,
        used_at_unix_ms: i64,
    ) -> Result<nxtools_clipboard::ClipboardUsage, ClipboardHistoryError> {
        self.async_request(move |history| history.mark_used(item_id, used_at_unix_ms))
            .await
    }

    #[cfg(test)]
    pub(crate) async fn update_text_async(
        &self,
        item_id: i64,
        text: &str,
    ) -> Result<nxtools_clipboard::ClipboardItem, ClipboardHistoryError> {
        let text = text.to_owned();
        self.async_state_request(move |state| {
            let report = state
                .history
                .update_text_with_purged_assets(item_id, &text)?;
            purge_managed_assets(
                &state.asset_directory,
                &report.purged_asset_paths,
                "text_edit",
            );
            Ok(report.item)
        })
        .await
    }

    pub(crate) async fn set_edited_text_async(
        &self,
        item_id: i64,
        text: &str,
    ) -> Result<nxtools_clipboard::ClipboardItem, ClipboardHistoryError> {
        let text = text.to_owned();
        self.async_request(move |history| history.set_edited_text(item_id, &text))
            .await
    }

    pub(crate) async fn restore_original_text_async(
        &self,
        item_id: i64,
    ) -> Result<nxtools_clipboard::ClipboardItem, ClipboardHistoryError> {
        self.async_request(move |history| history.restore_original_text(item_id))
            .await
    }

    pub(crate) async fn preview_cleanup_rule_async(
        &self,
        spec: nxtools_clipboard::CleanupRuleSpec,
        now_unix_ms: i64,
    ) -> Result<nxtools_clipboard::CleanupPreviewReport, ClipboardHistoryError> {
        self.async_request_inner(None, move |history| {
            history.preview_cleanup_rule(&spec, now_unix_ms)
        })
        .await
    }

    pub(crate) async fn apply_cleanup_rule_async(
        &self,
        spec: nxtools_clipboard::CleanupRuleSpec,
        expected_ids: Vec<i64>,
        now_unix_ms: i64,
    ) -> Result<nxtools_clipboard::CustomCleanupApplyReport, ClipboardHistoryError> {
        self.async_request(move |history| {
            history.apply_cleanup_rule(&spec, &expected_ids, now_unix_ms)
        })
        .await
    }

    pub(crate) async fn preview_invalid_file_items_async(
        &self,
        keep_pinned: bool,
        keep_favorites: bool,
    ) -> Result<nxtools_clipboard::InvalidFileItemsPreview, ClipboardHistoryError> {
        self.async_request_inner(None, move |history| {
            history.preview_invalid_file_items(keep_pinned, keep_favorites)
        })
        .await
    }

    pub(crate) async fn cleanup_invalid_file_items_async(
        &self,
        expected_ids: Vec<i64>,
        keep_pinned: bool,
        keep_favorites: bool,
        now_unix_ms: i64,
    ) -> Result<nxtools_clipboard::CustomCleanupApplyReport, ClipboardHistoryError> {
        self.async_request(move |history| {
            history.cleanup_invalid_file_items(
                &expected_ids,
                keep_pinned,
                keep_favorites,
                now_unix_ms,
            )
        })
        .await
    }

    /// Returns the newest items together with the ids of those that were already pasted.
    pub(crate) async fn quick_paste_items_async(
        &self,
        favorites_only: bool,
        limit: usize,
    ) -> Result<(Vec<nxtools_clipboard::ClipboardItem>, HashSet<i64>), ClipboardHistoryError> {
        let category_id = if favorites_only {
            nxtools_clipboard::BUILTIN_FAVORITE_CATEGORY_ID
        } else {
            nxtools_clipboard::BUILTIN_ALL_CATEGORY_ID
        };
        self.async_request_inner(None, move |history| {
            let items = history.query_category("", category_id, limit.clamp(1, 32))?;
            let ids = items.iter().map(|item| item.id).collect::<Vec<_>>();
            let used_ids = history.used_item_ids(&ids)?;
            Ok((items, used_ids))
        })
        .await
    }

    pub(crate) async fn native_formats_async(
        &self,
        item_id: i64,
    ) -> Result<Vec<ClipboardNativeFormat>, ClipboardHistoryError> {
        self.async_request_inner(None, move |history| history.native_formats(item_id))
            .await
    }

    pub(crate) async fn html_format_payload_async(
        &self,
        item_id: i64,
        max_bytes: usize,
    ) -> Result<Option<String>, ClipboardHistoryError> {
        self.async_request_inner(None, move |history| {
            history.html_format_payload(item_id, max_bytes)
        })
        .await
    }

    /// Queries the split-pane Favorites summary page without bumping `query_generation`,
    /// so dual-pane refreshes never supersede the History pane's active summary query.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn query_favorites_summary_page_async(
        &self,
        query: &str,
        scope: ClipboardSearchScope,
        limit: usize,
        filters: nxtools_clipboard::ClipboardHistoryFilter,
    ) -> Result<nxtools_clipboard::ClipboardSummaryPage, ClipboardHistoryError> {
        let query = query.to_owned();
        self.async_request_inner(None, move |history| {
            history.filtered_summary_page(
                &query,
                nxtools_clipboard::BUILTIN_FAVORITE_CATEGORY_ID,
                scope,
                0,
                limit,
                None,
                None,
                &filters,
            )
        })
        .await
    }

    pub(crate) async fn reorder_item_async(
        &self,
        source_id: i64,
        target_id: i64,
    ) -> Result<bool, ClipboardHistoryError> {
        self.async_request(move |history| history.reorder_item(source_id, target_id))
            .await
    }

    pub(crate) async fn create_manual_favorite_async(
        &self,
        text: String,
        note: String,
        now_unix_ms: i64,
    ) -> Result<nxtools_clipboard::ClipboardItem, ClipboardHistoryError> {
        self.async_request(move |history| history.create_manual_favorite(&text, &note, now_unix_ms))
            .await
    }

    pub(crate) async fn tags_async(
        &self,
    ) -> Result<Vec<nxtools_clipboard::ClipboardTag>, ClipboardHistoryError> {
        self.async_request_inner(None, |history| history.tags())
            .await
    }

    pub(crate) async fn create_tag_async(
        &self,
        name: String,
        color: String,
        now_unix_ms: i64,
    ) -> Result<nxtools_clipboard::ClipboardTag, ClipboardHistoryError> {
        self.async_request(move |history| history.create_tag(&name, &color, now_unix_ms))
            .await
    }

    pub(crate) async fn delete_tag_async(
        &self,
        tag_id: String,
    ) -> Result<bool, ClipboardHistoryError> {
        self.async_request(move |history| history.delete_tag(&tag_id))
            .await
    }

    pub(crate) async fn toggle_item_tag_async(
        &self,
        item_id: i64,
        tag_id: String,
        now_unix_ms: i64,
    ) -> Result<bool, ClipboardHistoryError> {
        self.async_request(move |history| history.toggle_item_tag(item_id, &tag_id, now_unix_ms))
            .await
    }

    pub(crate) async fn batch_add_tag_async(
        &self,
        item_ids: Vec<i64>,
        tag_id: String,
        now_unix_ms: i64,
    ) -> Result<usize, ClipboardHistoryError> {
        self.async_request(move |history| history.batch_add_tag(&item_ids, &tag_id, now_unix_ms))
            .await
    }

    pub(crate) async fn set_item_note_async(
        &self,
        item_id: i64,
        note: String,
    ) -> Result<String, ClipboardHistoryError> {
        self.async_request(move |history| history.set_item_note(item_id, &note))
            .await
    }

    pub(crate) fn subscribe_committed(&self) -> Result<ClipboardCommitSubscription> {
        let mut subscribers = self
            .commits
            .subscribers
            .lock()
            .map_err(|_| anyhow::anyhow!("clipboard subscription state unavailable"))?;
        subscribers.retain(|subscriber| !subscriber.sender.is_closed());
        anyhow::ensure!(
            subscribers.len() < MAX_COMMIT_SUBSCRIPTIONS,
            "clipboard subscription limit reached"
        );
        let (sender, receiver) = async_channel::bounded(COMMIT_NOTIFICATION_CAPACITY);
        let dropped = Arc::new(AtomicU64::new(0));
        subscribers.push(CommitSubscriber {
            sender,
            dropped: Arc::clone(&dropped),
        });
        Ok(ClipboardCommitSubscription {
            receiver,
            dropped,
            contended: Arc::clone(&self.commits.contended),
            contended_at_subscription: self.commits.contended.load(Ordering::Relaxed),
        })
    }

    pub(crate) fn enqueue_capture(&self, capture: ClipboardCapture) -> Result<()> {
        self.send_capture(capture, ClipboardCommitCausality::capture(), None)
    }

    fn send_capture(
        &self,
        capture: ClipboardCapture,
        causality: ClipboardCommitCausality,
        reply: Option<JobReply>,
    ) -> Result<()> {
        if let Err(error) = causality.validate() {
            remove_staging_capture(capture);
            return Err(error);
        }
        self.sender
            .try_send(ClipboardWriteRequest::Capture {
                capture: Box::new(capture),
                causality,
                reply,
            })
            .map_err(|error| {
                let full = error.is_full();
                if let ClipboardWriteRequest::Capture { capture, .. } = error.into_inner() {
                    remove_staging_capture(*capture);
                }
                anyhow::anyhow!(if full {
                    "clipboard history worker queue is full"
                } else {
                    "clipboard history worker is closed"
                })
            })
    }

    /// Reply is the real committed identity, not queue admission. Notifications are independent.
    pub(crate) async fn capture_committed_async(
        &self,
        capture: ClipboardCapture,
        causality: ClipboardCommitCausality,
    ) -> Result<Option<ClipboardCommitted>> {
        let (sender, receiver) = async_channel::bounded(1);
        self.send_capture(capture, causality, Some(JobReply::Async(sender)))?;
        let reply = receiver
            .recv()
            .await
            .context("clipboard capture reply closed")?;
        *reply
            .downcast::<Result<Option<ClipboardCommitted>>>()
            .map_err(|_| anyhow::anyhow!("clipboard capture reply type mismatch"))?
    }

    /// Extension reads do not supersede the UI's generation-scoped paging requests.
    pub(crate) async fn extension_query_async(
        &self,
        query: String,
        limit: usize,
    ) -> Result<Vec<nxtools_clipboard::ClipboardItem>, ClipboardHistoryError> {
        self.async_request_inner(None, move |history| {
            history.search_extended(&query, limit.clamp(1, 32))
        })
        .await
    }

    pub(crate) async fn extension_page_async(
        &self,
        query: String,
        cursor: Option<ClipboardPageCursor>,
        revision: Option<String>,
        limit: usize,
    ) -> Result<Option<(nxtools_clipboard::ClipboardHistoryPage, String)>, ClipboardHistoryError>
    {
        self.async_request_inner(None, move |history| {
            if let Some(revision) = revision.as_ref()
                && history.mutation_revision()? != *revision
            {
                return Ok(None);
            }
            history.extension_page(&query, cursor, limit).map(Some)
        })
        .await
    }

    pub(crate) async fn extension_get_async(
        &self,
        item_id: i64,
    ) -> Result<nxtools_clipboard::ClipboardItem, ClipboardHistoryError> {
        self.active_item_async(item_id).await
    }

    pub(crate) fn enqueue_cleanup(
        &self,
        policy: ClipboardRetentionPolicy,
        now_unix_ms: i64,
    ) -> Result<()> {
        self.sender
            .try_send(ClipboardWriteRequest::Cleanup {
                policy,
                now_unix_ms,
            })
            .map_err(|error| {
                anyhow::anyhow!("clipboard history worker queue rejected cleanup: {error}")
            })
    }

    pub(crate) fn set_retention(&self, policy: ClipboardRetentionPolicy) -> Result<()> {
        self.sender
            .try_send(ClipboardWriteRequest::SetRetention(policy))
            .map_err(|error| {
                anyhow::anyhow!("clipboard history worker queue rejected retention: {error}")
            })
    }
    pub(crate) fn shutdown(self) -> Result<()> {
        let join_slot = Arc::clone(&self.join);
        let (reply_sender, reply_receiver) = mpsc::sync_channel(1);
        self.sender
            .send_blocking(ClipboardWriteRequest::Shutdown {
                reply: reply_sender,
            })
            .map_err(|error| {
                anyhow::anyhow!("clipboard history worker shutdown rejected: {error}")
            })?;
        reply_receiver.recv().map_err(|error| {
            anyhow::anyhow!("clipboard history worker shutdown reply closed: {error}")
        })?;
        let join = join_slot
            .lock()
            .map_err(|_| anyhow::anyhow!("clipboard history worker join state is poisoned"))?
            .take();
        if let Some(join) = join {
            join.join()
                .map_err(|_| anyhow::anyhow!("clipboard history worker thread panicked"))?;
        }
        Ok(())
    }

    /// Queues one history operation and awaits its reply on an `async_channel` receiver, so the
    /// caller never parks an executor thread on the worker's serialized database connection.
    async fn async_request<T, F>(&self, operation: F) -> Result<T, ClipboardHistoryError>
    where
        T: Send + 'static,
        F: FnOnce(&mut ClipboardHistory) -> Result<T, ClipboardHistoryError> + Send + 'static,
    {
        self.query_generation.fetch_add(1, Ordering::AcqRel);
        self.async_request_inner(None, operation).await
    }

    #[cfg(test)]
    async fn async_state_request<T, F>(&self, operation: F) -> Result<T, ClipboardHistoryError>
    where
        T: Send + 'static,
        F: FnOnce(&mut ClipboardWorkerState) -> Result<T, ClipboardHistoryError> + Send + 'static,
    {
        self.query_generation.fetch_add(1, Ordering::AcqRel);
        self.async_state_request_inner(None, operation).await
    }

    fn superseded_query_result<T: Send + 'static>() -> Box<dyn Any + Send> {
        Box::new(Err::<T, ClipboardHistoryError>(
            ClipboardHistoryError::QuerySuperseded,
        ))
    }

    async fn async_request_inner<T, F>(
        &self,
        cancellation: Option<QueryCancellation>,
        operation: F,
    ) -> Result<T, ClipboardHistoryError>
    where
        T: Send + 'static,
        F: FnOnce(&mut ClipboardHistory) -> Result<T, ClipboardHistoryError> + Send + 'static,
    {
        self.async_state_request_inner(cancellation, move |state| operation(&mut state.history))
            .await
    }

    async fn async_state_request_inner<T, F>(
        &self,
        cancellation: Option<QueryCancellation>,
        operation: F,
    ) -> Result<T, ClipboardHistoryError>
    where
        T: Send + 'static,
        F: FnOnce(&mut ClipboardWorkerState) -> Result<T, ClipboardHistoryError> + Send + 'static,
    {
        let (reply_sender, reply_receiver) = async_channel::bounded(1);
        self.sender
            .try_send(ClipboardWriteRequest::Job {
                operation: Box::new(move |state| Box::new(operation(state))),
                reply: JobReply::Async(reply_sender),
                cancelled_result: cancellation.as_ref().map(|_| {
                    Box::new(Self::superseded_query_result::<T>)
                        as Box<dyn FnOnce() -> Box<dyn Any + Send> + Send>
                }),
                cancellation,
            })
            .map_err(|error| {
                worker_boundary_history_error(if error.is_full() {
                    ClipboardWorkerBoundaryError::QueueRejected
                } else {
                    ClipboardWorkerBoundaryError::WorkerClosed
                })
            })?;
        let reply = reply_receiver.recv().await.map_err(|_| {
            worker_boundary_history_error(ClipboardWorkerBoundaryError::WorkerClosed)
        })?;
        *reply
            .downcast::<Result<T, ClipboardHistoryError>>()
            .map_err(|_| {
                worker_boundary_history_error(ClipboardWorkerBoundaryError::ReplyTypeMismatch)
            })?
    }

    fn request_message<T, F>(&self, operation: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&mut ClipboardHistory) -> Result<T, String> + Send + 'static,
    {
        self.request_state_message(move |state| operation(&mut state.history))
    }

    fn request_state_message<T, F>(&self, operation: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&mut ClipboardWorkerState) -> Result<T, String> + Send + 'static,
    {
        self.query_generation.fetch_add(1, Ordering::AcqRel);
        let (reply_sender, reply_receiver) = mpsc::sync_channel(1);
        self.sender
            .try_send(ClipboardWriteRequest::Job {
                operation: Box::new(move |state| Box::new(operation(state))),
                reply: JobReply::Blocking(reply_sender),
                cancelled_result: None,
                cancellation: None,
            })
            .map_err(|error| format!("clipboard history worker queue rejected request: {error}"))?;
        let reply = reply_receiver
            .recv()
            .map_err(|error| format!("clipboard history worker reply closed: {error}"))?;
        *reply
            .downcast::<Result<T, String>>()
            .map_err(|_| "clipboard history worker reply type mismatch".to_owned())?
    }

    pub(crate) async fn preview_capacity(
        &self,
        capacity_mib: u32,
    ) -> Result<nxtools_clipboard::ClipboardCapacityPreview, ClipboardHistoryError> {
        self.async_state_request_inner(None, move |state| {
            state
                .history
                .preview_capacity(&state.asset_directory, u64::from(capacity_mib) << 20)
        })
        .await
    }

    /// Returns whether the saved policy's initial cleanup succeeded.
    pub(crate) fn save_capacity(
        &self,
        config_path: PathBuf,
        preview: nxtools_clipboard::ClipboardCapacityPreview,
    ) -> Result<bool, String> {
        self.request_state_message(move |state| {
            if !state
                .history
                .capacity_preview_is_current(&preview)
                .unwrap_or(false)
            {
                return Err("历史已变化，请重新预览。".into());
            }
            let capacity_mib = (preview.limit_bytes >> 20) as u32;
            AppConfig::update_section(&config_path, |config| {
                config.clipboard.capacity_mib = capacity_mib;
            })
            .map_err(|_| "容量上限保存失败，原设置和记录已保留。".to_owned())?;
            state.capacity_mib = capacity_mib;
            Ok(state
                .history
                .apply_capacity(&preview, nxtools_ipc::unix_time_ms())
                .is_ok())
        })
    }

    pub(crate) fn export_archive(
        &self,
        path: PathBuf,
    ) -> Result<ClipboardArchiveExportReport, String> {
        self.request_message(move |history| {
            history
                .export_archive(&path)
                .map_err(|error| error.to_string())
        })
    }

    pub(crate) fn import_archive(
        &self,
        path: PathBuf,
    ) -> Result<ClipboardArchiveImportReport, String> {
        self.request_state_message(move |state| {
            let asset_root = state.asset_directory.clone();
            state
                .history
                .import_archive(&path, &asset_root)
                .map_err(|error| error.to_string())
        })
    }

    pub(crate) fn create_database_backup(
        &self,
        backup_directory: PathBuf,
    ) -> Result<ClipboardDatabaseBackupReport, String> {
        self.request_message(move |history| {
            history
                .create_database_backup(&backup_directory)
                .map_err(|error| error.to_string())
        })
    }

    pub(crate) fn compact_database(
        &self,
        backup_directory: PathBuf,
    ) -> Result<ClipboardDatabaseCompactionReport, String> {
        self.request_state_message(move |state| {
            if let Ok(purged) = state.history.prune_redundant_image_native_formats()
                && !purged.is_empty()
            {
                purge_managed_assets(
                    &state.asset_directory,
                    &purged,
                    "database_compaction_image_native_formats",
                );
            }
            state
                .history
                .compact_database(&backup_directory)
                .map_err(|error| error.to_string())
        })
    }

    /// Serializes the config commit with the worker's history switch, so captures
    /// cannot land in the destination until restart will also open that destination.
    pub(crate) fn migrate_storage(
        &self,
        destination_root: PathBuf,
        config_path: PathBuf,
    ) -> Result<(ClipboardStorageMigrationReport, AppConfig), String> {
        let paths = Arc::clone(&self.paths);
        self.request_state_message(move |state| {
            let source_asset_root = state.asset_directory.clone();
            let report = state
                .history
                .migrate_storage(&source_asset_root, &destination_root)
                .map_err(|error| error.to_string())?;
            write_reset_marker(&destination_root).map_err(|error| error.to_string())?;
            let replacement =
                ClipboardHistory::open(&report.database_path).map_err(|error| error.to_string())?;
            let mut paths = paths
                .lock()
                .map_err(|_| "clipboard worker path state is poisoned".to_owned())?;
            let storage_directory = destination_root.to_string_lossy().into_owned();
            let merged = AppConfig::update_section(&config_path, |config| {
                config.clipboard.storage_directory = storage_directory;
            })
            .map_err(|error| error.to_string())?;
            state.history = replacement;
            state.asset_directory = report.asset_root.clone();
            state.last_cleanup_at_unix_ms = 0;
            paths.database_path = report.database_path.clone();
            paths.asset_directory = report.asset_root.clone();
            Ok((report, merged))
        })
    }
}

/// Boundary outcome of handing a job to the worker, kept separate from the result of the history
/// operation itself. `ClipboardHistoryError` stays the caller-visible error type and its signature
/// is unchanged, so the boundary kind travels inside a synthetic SQLite API-misuse error and is
/// recovered with [`worker_boundary_error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClipboardWorkerBoundaryError {
    /// The bounded request queue is full; the worker never accepted the job.
    QueueRejected,
    /// The worker is gone, or its reply channel closed before the reply arrived.
    WorkerClosed,
    /// The worker replied with an unexpected payload type.
    ReplyTypeMismatch,
}

const WORKER_BOUNDARY_MARKER: &str = "nxtools-clipboard-worker-boundary";

impl ClipboardWorkerBoundaryError {
    fn marker(self) -> &'static str {
        match self {
            Self::QueueRejected => "queue-rejected",
            Self::WorkerClosed => "worker-closed",
            Self::ReplyTypeMismatch => "reply-type-mismatch",
        }
    }

    #[cfg(test)]
    fn from_marker(marker: &str) -> Option<Self> {
        match marker {
            "queue-rejected" => Some(Self::QueueRejected),
            "worker-closed" => Some(Self::WorkerClosed),
            "reply-type-mismatch" => Some(Self::ReplyTypeMismatch),
            _ => None,
        }
    }
}

fn worker_boundary_history_error(kind: ClipboardWorkerBoundaryError) -> ClipboardHistoryError {
    ClipboardHistoryError::Database(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_MISUSE),
        Some(format!("{WORKER_BOUNDARY_MARKER}:{}", kind.marker())),
    ))
}

/// Recovers the worker boundary kind from an error produced by the async request path. Failures
/// raised by the history operation itself return `None`.
#[cfg(test)]
pub(crate) fn worker_boundary_error(
    error: &ClipboardHistoryError,
) -> Option<ClipboardWorkerBoundaryError> {
    let ClipboardHistoryError::Database(rusqlite::Error::SqliteFailure(native, Some(message))) =
        error
    else {
        return None;
    };
    if native.code != rusqlite::ffi::ErrorCode::ApiMisuse {
        return None;
    }
    message
        .strip_prefix(WORKER_BOUNDARY_MARKER)?
        .strip_prefix(':')
        .and_then(ClipboardWorkerBoundaryError::from_marker)
}

fn run_worker(
    mut state: ClipboardWorkerState,
    receiver: Receiver<ClipboardWriteRequest>,
    commits: Arc<CommitNotifications>,
) {
    while let Ok(request) = receiver.recv_blocking() {
        let should_stop = match request {
            ClipboardWriteRequest::Job {
                operation,
                reply,
                cancellation,
                cancelled_result,
            } => {
                if cancellation.is_some_and(|cancellation| {
                    cancellation.latest_generation.load(Ordering::Acquire)
                        != cancellation.generation
                }) {
                    reply.deliver(cancelled_result
                        .expect("cancellable query supplies a superseded result")(
                    ));
                } else {
                    reply.deliver(operation(&mut state));
                }
                false
            }
            ClipboardWriteRequest::Capture {
                capture,
                causality,
                reply,
            } => {
                let captured_at = capture.captured_at_unix_ms;
                let started = std::time::Instant::now();
                info!(event = "clipboard.commit.started", operation_id = %causality.root_operation_id, "clipboard commit started");
                let result = (|| -> Result<Option<ClipboardCommitted>> {
                    if let Some(source_id) = causality.derived_from {
                        match state.history.active_item(source_id) {
                            Ok(source) => {
                                let same_payload = (source.kind
                                    == nxtools_clipboard::ClipboardKind::Text
                                    && capture.paths.is_empty()
                                    && capture.image.is_none()
                                    && capture.text.as_deref() == Some(source.text.as_str()))
                                    || (source.kind == nxtools_clipboard::ClipboardKind::Files
                                        && capture.paths == source.file_paths);
                                if same_payload {
                                    remove_staging_files(StagingFiles::from_capture(&capture));
                                    anyhow::bail!("derived content must not replace its source");
                                }
                            }
                            Err(error) => {
                                remove_staging_files(StagingFiles::from_capture(&capture));
                                return Err(error.into());
                            }
                        }
                    }
                    Ok(
                        persist_capture(&mut state.history, &state.asset_directory, *capture)?.map(
                            |(item_id, kind, change)| ClipboardCommitted {
                                item_id,
                                kind,
                                change,
                                causality: causality.clone(),
                            },
                        ),
                    )
                })();
                match &result {
                    Ok(Some(committed)) => {
                        info!(event = "clipboard.commit.completed", operation_id = %causality.root_operation_id, item_id = committed.item_id, kind = ?committed.kind, change = ?committed.change, elapsed_ms = started.elapsed().as_millis() as u64, "clipboard commit completed");
                        commits.publish(committed);
                    }
                    Ok(None) => {
                        info!(event = "clipboard.commit.ignored", operation_id = %causality.root_operation_id, elapsed_ms = started.elapsed().as_millis() as u64, reason = "empty", "clipboard commit ignored")
                    }
                    Err(_) => {
                        error!(event = "clipboard.commit.failed", operation_id = %causality.root_operation_id, error_kind = "capture_persist", elapsed_ms = started.elapsed().as_millis() as u64, "clipboard history worker failed to persist capture")
                    }
                }
                if let Some(reply) = reply {
                    reply.deliver(Box::new(result));
                }
                if captured_at.saturating_sub(state.last_cleanup_at_unix_ms)
                    >= RETENTION_INTERVAL_MS
                {
                    let policy = state.retention;
                    apply_cleanup(&mut state, policy, captured_at);
                }
                false
            }
            ClipboardWriteRequest::Cleanup {
                policy,
                now_unix_ms,
            } => {
                state.retention = policy;
                apply_cleanup(&mut state, policy, now_unix_ms);
                false
            }
            ClipboardWriteRequest::SetRetention(policy) => {
                state.retention = policy;
                info!(
                    max_items = policy.max_items,
                    retention_days = policy.retention_days,
                    "clipboard history worker retention policy updated"
                );
                false
            }
            ClipboardWriteRequest::Shutdown { reply } => {
                let _ = reply.send(());
                true
            }
        };
        if should_stop {
            break;
        }
    }
    if let Ok(mut subscribers) = commits.subscribers.lock() {
        for subscriber in subscribers.drain(..) {
            subscriber.sender.close();
        }
    }
}

fn purge_managed_assets(asset_directory: &Path, paths: &[String], context: &'static str) {
    if paths.is_empty() {
        return;
    }
    let Ok(canonical_asset_directory) = asset_directory.canonicalize() else {
        return;
    };
    let mut failed = 0usize;
    for path in paths {
        if !purge_managed_asset_if_owned(&canonical_asset_directory, path) {
            failed += 1;
        }
    }
    if failed > 0 {
        warn!(
            event = "clipboard.asset_cleanup.partial",
            context,
            total = paths.len(),
            failed,
            "clipboard cleanup could not remove some managed assets"
        );
    }
}

fn purge_managed_asset_if_owned(canonical_asset_directory: &Path, candidate: &str) -> bool {
    let Ok(canonical) = Path::new(candidate).canonicalize() else {
        return true;
    };
    if !canonical.starts_with(canonical_asset_directory) || !canonical.is_file() {
        // Borrowed external disk images live outside asset_directory and are never deleted.
        return true;
    }
    if fs::remove_file(&canonical).is_ok() {
        thumbnails::remove_thumbnail(canonical_asset_directory, &canonical);
        true
    } else {
        false
    }
}

fn enforce_capacity(
    history: &mut ClipboardHistory,
    asset_directory: &Path,
    capacity_mib: u32,
    now_unix_ms: i64,
) {
    if capacity_mib == 0 {
        return;
    }
    let started = std::time::Instant::now();
    let correlation_id = uuid::Uuid::new_v4();
    let result = history
        .preview_capacity(asset_directory, u64::from(capacity_mib) << 20)
        .and_then(|plan| {
            history.apply_capacity(&plan, now_unix_ms)?;
            Ok(plan.affected)
        });
    match result {
        Ok(0) => {}
        Ok(count) => info!(event = "clipboard.capacity.applied", %correlation_id, count,
            elapsed_ms = started.elapsed().as_millis() as u64),
        Err(_) => warn!(event = "clipboard.capacity.failed", %correlation_id,
            elapsed_ms = started.elapsed().as_millis() as u64),
    }
}

fn apply_cleanup(
    state: &mut ClipboardWorkerState,
    policy: ClipboardRetentionPolicy,
    now_unix_ms: i64,
) {
    match state.history.cleanup(policy, now_unix_ms) {
        Ok(report) => {
            purge_managed_assets(
                &state.asset_directory,
                &report.purged_asset_paths,
                "retention_cleanup",
            );
            enforce_capacity(
                &mut state.history,
                &state.asset_directory,
                state.capacity_mib,
                now_unix_ms,
            );
            state.last_cleanup_at_unix_ms = now_unix_ms;
        }
        Err(_error) => {
            error!(
                error_kind = "retention",
                "clipboard history worker failed to run retention cleanup"
            );
        }
    }
}

fn persist_capture(
    history: &mut ClipboardHistory,
    asset_directory: &Path,
    capture: ClipboardCapture,
) -> Result<Option<(i64, nxtools_clipboard::ClipboardKind, ClipboardCommitChange)>> {
    let staging = StagingFiles::from_capture(&capture);
    let has_user_content = !capture.paths.is_empty()
        || capture.image.is_some()
        || capture
            .text
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty());
    if !has_user_content {
        remove_staging_files(staging);
        return Ok(None);
    }
    let mut created_assets = Vec::new();
    let result =
        (|| -> Result<Option<(i64, nxtools_clipboard::ClipboardKind, ClipboardCommitChange)>> {
            fs::create_dir_all(asset_directory)
                .with_context(|| "failed to create clipboard asset directory")?;
            fs::create_dir_all(asset_directory.join("native-formats"))
                .with_context(|| "failed to create native format asset directory")?;

            let is_image_capture = capture.paths.is_empty() && capture.image.is_some();
            let image_path = capture
                .image
                .as_ref()
                .map(|image| -> Result<String> {
                    if let Some(source_path) = image
                        .source_path
                        .as_deref()
                        .map(str::trim)
                        .filter(|path| !path.is_empty())
                    {
                        // Disk-backed images reference their original file directly instead of
                        // duplicating bytes into clipboard-images/.
                        return Ok(source_path.to_owned());
                    }
                    let digest = content_digest(Path::new(&image.staging_path))?;
                    promote_asset(
                        Path::new(&image.staging_path),
                        asset_directory.join(format!("{digest}.png")),
                        &mut created_assets,
                    )
                })
                .transpose()?;

            let source_icon_path = capture
                .source_icon_staging_path
                .as_deref()
                .map(|path| -> Result<String> {
                    let digest = content_digest(Path::new(path))?;
                    promote_asset(
                        Path::new(path),
                        asset_directory.join(format!("source-{digest}.png")),
                        &mut created_assets,
                    )
                })
                .transpose()?;

            // Image items rebuild canonical PNG/DIBV5/DIB (+ conditional CF_HDROP) on demand
            // from image_path at paste time, avoiding multi-megabyte uncompressed bitmap bloat.
            let mut native_formats = Vec::new();
            if !is_image_capture {
                native_formats.reserve(capture.native_formats.len());
                for format in &capture.native_formats {
                    let digest = content_digest(Path::new(&format.data_path))?;
                    let destination = asset_directory
                        .join("native-formats")
                        .join(format!("{digest}.bin"));
                    let data_path = promote_asset(
                        Path::new(&format.data_path),
                        destination,
                        &mut created_assets,
                    )?;
                    native_formats.push(nxtools_clipboard::ClipboardNativeFormat {
                        format_id: format.format_id,
                        format_name: format.format_name.clone(),
                        data_path,
                        size_bytes: format.size_bytes,
                        sort_order: format.sort_order,
                    });
                }
            }

            let source = CaptureSource {
                window_handle: capture.source.window_handle,
                process_id: capture.source.process_id,
                process_name: capture.source.process_name.clone(),
                process_icon_path: source_icon_path.unwrap_or_default(),
                window_title: capture.source.window_title.clone(),
            };
            let text = capture.text.unwrap_or_default();
            if !capture.paths.is_empty()
                && let Some(image_path) = image_path.as_deref()
                && created_assets.iter().any(|asset| asset == image_path)
            {
                let _ = remove_managed_asset(asset_directory, image_path);
                created_assets.retain(|asset| asset != image_path);
            }
            let (outcome, reclaimed_assets) = if !capture.paths.is_empty() {
                (
                    history.capture_files(FilesCapture {
                        paths: capture.paths,
                        native_formats,
                        source,
                        captured_at_unix_ms: capture.captured_at_unix_ms,
                    })?,
                    Vec::new(),
                )
            } else if let Some(image) = capture.image
                && let Some(image_path) = image_path
            {
                (
                    history.capture_image(ImageCapture {
                        image_path,
                        width: image.width,
                        height: image.height,
                        native_formats,
                        source,
                        captured_at_unix_ms: capture.captured_at_unix_ms,
                    })?,
                    Vec::new(),
                )
            } else {
                history.capture_with_reclaimed_assets(TextCapture {
                    text,
                    native_formats,
                    source,
                    captured_at_unix_ms: capture.captured_at_unix_ms,
                })?
            };
            for obsolete_asset in reclaimed_assets {
                let _ = remove_managed_asset(asset_directory, &obsolete_asset);
            }
            Ok(match outcome {
                CaptureOutcome::Inserted(item) => {
                    Some((item.id, item.kind, ClipboardCommitChange::Inserted))
                }
                CaptureOutcome::Updated(item) => {
                    Some((item.id, item.kind, ClipboardCommitChange::Updated))
                }
                CaptureOutcome::IgnoredEmpty => None,
            })
        })();

    remove_staging_files(staging);
    if result.is_err() {
        for path in created_assets {
            let _ = remove_managed_asset(asset_directory, &path);
        }
    }
    result
}

#[derive(Debug)]
struct StagingFiles {
    image: Option<PathBuf>,
    native_formats: Vec<PathBuf>,
    source_icon: Option<PathBuf>,
}

impl StagingFiles {
    fn from_capture(capture: &ClipboardCapture) -> Self {
        Self {
            image: capture
                .image
                .as_ref()
                .filter(|image| !image.staging_path.is_empty())
                .map(|image| PathBuf::from(&image.staging_path)),
            native_formats: capture
                .native_formats
                .iter()
                .map(|format| PathBuf::from(&format.data_path))
                .collect(),
            source_icon: capture
                .source_icon_staging_path
                .as_deref()
                .map(PathBuf::from),
        }
    }
}

fn remove_staging_capture(capture: ClipboardCapture) {
    remove_staging_files(StagingFiles::from_capture(&capture));
}

fn remove_staging_files(staging: StagingFiles) {
    for path in staging
        .image
        .into_iter()
        .chain(staging.native_formats)
        .chain(staging.source_icon)
    {
        let _ = fs::remove_file(path);
    }
}

fn content_digest(path: &Path) -> io::Result<String> {
    let mut input = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn promote_asset(
    source: &Path,
    destination: PathBuf,
    created_assets: &mut Vec<String>,
) -> Result<String> {
    if !source.is_file() {
        anyhow::bail!(
            "clipboard staging file does not exist: {}",
            source.display()
        );
    }
    if destination.exists() && !destination.is_file() {
        anyhow::bail!(
            "clipboard asset destination is not a file: {}",
            destination.display()
        );
    }
    if destination.is_file() {
        return Ok(destination.to_string_lossy().into_owned());
    }
    let parent = destination
        .parent()
        .context("clipboard asset destination has no parent")?;
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".nxtools-asset-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> Result<()> {
        let mut input = File::open(source)?;
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let read = input.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            output.write_all(&buffer[..read])?;
        }
        output.sync_all()?;
        drop(output);
        if let Err(error) = fs::rename(&temporary, &destination) {
            if destination.is_file() {
                let _ = fs::remove_file(&temporary);
            } else {
                return Err(error.into());
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    let path = destination.to_string_lossy().into_owned();
    created_assets.push(path.clone());
    Ok(path)
}

fn remove_managed_asset(asset_directory: &Path, candidate: &str) -> bool {
    let Ok(asset_directory) = asset_directory.canonicalize() else {
        return false;
    };
    let Ok(candidate) = Path::new(candidate).canonicalize() else {
        return false;
    };
    if !candidate.is_file() || !candidate.starts_with(&asset_directory) {
        return false;
    }
    if fs::remove_file(&candidate).is_ok() {
        thumbnails::remove_thumbnail(&asset_directory, &candidate);
        true
    } else {
        false
    }
}

fn reset_legacy_clipboard_storage(storage_root: &Path) -> Result<bool> {
    fs::create_dir_all(storage_root).with_context(|| "failed to create clipboard storage root")?;
    let marker = storage_root.join(LEGACY_RESET_MARKER_FILE);
    if marker.is_file() {
        return Ok(false);
    }

    for file_name in ["clipboard.db", "clipboard.db-wal", "clipboard.db-shm"] {
        remove_file_if_present(&storage_root.join(file_name))?;
    }
    for directory_name in ["clipboard-images", "native-formats"] {
        remove_directory_if_present(&storage_root.join(directory_name))?;
    }

    let created = write_reset_marker(storage_root)?;
    if created {
        info!(storage_root = %storage_root.display(), "clipboard legacy storage reset completed");
    }
    Ok(created)
}

fn write_reset_marker(storage_root: &Path) -> Result<bool> {
    fs::create_dir_all(storage_root).with_context(|| "failed to create clipboard storage root")?;
    let marker = storage_root.join(LEGACY_RESET_MARKER_FILE);
    if marker.is_file() {
        return Ok(false);
    }
    let temporary = storage_root.join(format!(
        ".{LEGACY_RESET_MARKER_FILE}.{}.tmp",
        uuid::Uuid::new_v4()
    ));
    let result = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(b"version=1\nclipboard_storage_reset=legacy-data\n")?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &marker)?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(true)
}

fn remove_file_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn remove_directory_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_capture(text: &str) -> ClipboardCapture {
        ClipboardCapture {
            text: Some(text.into()),
            image: None,
            paths: Vec::new(),
            native_formats: Vec::new(),
            source_icon_staging_path: None,
            source: nxtools_protocol::ForegroundContext {
                window_handle: 0,
                focus_window_handle: 0,
                process_id: 0,
                process_name: String::new(),
                window_title: String::new(),
            },
            captured_at_unix_ms: 1_001,
        }
    }

    #[tokio::test]
    async fn capacity_requires_a_current_preview_and_a_successful_settings_commit() {
        let dir = tempfile::tempdir().expect("owned capacity fixture");
        let config = dir.path().join("config.json");
        AppConfig::default().save_to(&config).expect("seed");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            dir.path().join("clipboard.db"),
            dir.path().join("assets"),
            retention(),
            1000,
        )
        .expect("worker");
        let stale = worker.preview_capacity(256).await.expect("preview");
        worker
            .enqueue_capture(fixture_capture("new item"))
            .expect("enqueue");
        assert!(worker.save_capacity(config.clone(), stale).is_err());
        let current = worker.preview_capacity(256).await.expect("preview");
        assert!(
            worker
                .save_capacity(dir.path().join("absent.json"), current)
                .is_err()
        );
        assert_eq!(worker.counts_async().await.expect("unchanged").total, 1);
        assert_eq!(
            AppConfig::load_from(&config)
                .expect("old")
                .clipboard
                .capacity_mib,
            0
        );
        let current = worker.preview_capacity(256).await.expect("preview");
        assert!(
            worker
                .save_capacity(config.clone(), current)
                .expect("commit")
        );
        assert_eq!(
            AppConfig::load_from(&config)
                .expect("saved")
                .clipboard
                .capacity_mib,
            256
        );
        worker.shutdown().expect("shutdown");
    }

    #[tokio::test]
    async fn icon_palette_worker_bounds_batches_without_superseding_history_queries() {
        let directory = tempfile::tempdir().expect("owned icon palette fixture");
        let root = directory.path().join("assets");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            directory.path().join("clipboard.db"),
            root.clone(),
            retention(),
            1_000,
        )
        .expect("worker");
        let paths = (0..6)
            .map(|key| {
                let path = root.join(format!("source-{key:064x}.png"));
                image::RgbaImage::from_pixel(16, 16, image::Rgba([20, 180, 70, 255]))
                    .save(&path)
                    .expect("synthetic source icon");
                path
            })
            .collect::<Vec<_>>();
        let generation = worker.query_generation.load(Ordering::Acquire);
        let colors = worker
            .source_icon_colors_async(paths.clone())
            .await
            .expect("bounded palette reply");
        assert_eq!(colors.len(), 4);
        for ((path, color), expected) in colors.iter().zip(&paths) {
            assert_eq!(path, expected);
            assert_eq!(*color, Some([20, 180, 70]));
        }
        assert_eq!(worker.query_generation.load(Ordering::Acquire), generation);
        assert_eq!(
            worker.counts_async().await.expect("history intact").total,
            0
        );
        worker.shutdown().expect("shutdown fixture");
    }

    #[tokio::test]
    async fn committed_capture_reply_matches_independent_success_and_duplicate_events() {
        let directory = tempfile::tempdir().expect("owned clipboard fixture");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            directory.path().join("clipboard.db"),
            directory.path().join("assets"),
            retention(),
            1_000,
        )
        .expect("worker");
        let first = worker.subscribe_committed().expect("first subscription");
        let second = worker
            .subscribe_committed()
            .expect("independent subscription");
        let causality = ClipboardCommitCausality::capture();
        let inserted = worker
            .capture_committed_async(fixture_capture("original"), causality.clone())
            .await
            .expect("commit")
            .expect("nonempty capture");
        assert_eq!(inserted.change, ClipboardCommitChange::Inserted);
        assert_eq!(inserted.kind, nxtools_clipboard::ClipboardKind::Text);
        assert_eq!(inserted.causality, causality);
        assert_eq!(first.receiver.try_recv().expect("first event"), inserted);
        assert_eq!(second.receiver.try_recv().expect("second event"), inserted);
        let updated = worker
            .capture_committed_async(
                fixture_capture("original"),
                ClipboardCommitCausality::capture(),
            )
            .await
            .expect("duplicate commit")
            .expect("duplicate is committed");
        assert_eq!(updated.item_id, inserted.item_id);
        assert_eq!(updated.change, ClipboardCommitChange::Updated);
        assert_eq!(worker.counts_async().await.expect("counts").total, 1);
        assert_eq!(first.receiver.try_recv().expect("duplicate event"), updated);
        assert_eq!(
            second
                .receiver
                .try_recv()
                .expect("independent duplicate event"),
            updated
        );
        let staged = directory.path().join("image.png");
        fs::write(&staged, b"owned synthetic image bytes").expect("stage image");
        let mut image = fixture_capture("");
        image.image = Some(nxtools_protocol::ClipboardImageData {
            staging_path: staged.to_string_lossy().into_owned(),
            width: 2,
            height: 3,
            source_path: None,
        });
        let committed_image = worker
            .capture_committed_async(image, ClipboardCommitCausality::capture())
            .await
            .expect("asset and database success")
            .expect("image item");
        assert_eq!(
            committed_image.kind,
            nxtools_clipboard::ClipboardKind::Image
        );
        assert_eq!(
            first
                .receiver
                .try_recv()
                .expect("image event after asset success"),
            committed_image
        );
        assert_eq!(
            second.receiver.try_recv().expect("independent image event"),
            committed_image
        );
        let item = worker
            .extension_get_async(committed_image.item_id)
            .await
            .expect("persisted image");
        assert_eq!(
            fs::read(&item.image_path).expect("promoted asset"),
            b"owned synthetic image bytes"
        );
        assert!(!staged.exists());
        assert_eq!(worker.counts_async().await.expect("counts").total, 2);
        worker.shutdown().expect("shutdown fixture");
    }

    #[tokio::test]
    async fn extension_and_derived_capture_resolve_full_active_source_by_id() {
        let directory = tempfile::tempdir().expect("owned clipboard fixture");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            directory.path().join("clipboard.db"),
            directory.path().join("assets"),
            retention(),
            1_000,
        )
        .expect("worker");
        let source_text = "原".repeat(512) + "tail";
        let source_id = worker
            .capture_committed_async(
                fixture_capture(&source_text),
                ClipboardCommitCausality::capture(),
            )
            .await
            .expect("source commit")
            .expect("source item")
            .item_id;
        for index in 0..500 {
            worker
                .capture_committed_async(
                    fixture_capture(&format!("newer item {index}")),
                    ClipboardCommitCausality::capture(),
                )
                .await
                .expect("newer commit")
                .expect("newer item");
        }
        let source = worker
            .extension_get_async(source_id)
            .await
            .expect("old source");
        assert_eq!(source.id, source_id);
        assert_eq!(source.text, source_text);
        let derived = ClipboardCommitCausality {
            derived_from: Some(source_id),
            ..ClipboardCommitCausality::capture()
        };
        let replacement = worker
            .capture_committed_async(fixture_capture(&source_text), derived.clone())
            .await
            .expect_err("derived capture cannot replace its source");
        assert_eq!(
            replacement.to_string(),
            "derived content must not replace its source"
        );
        let distinct = worker
            .capture_committed_async(fixture_capture("derived text"), derived.clone())
            .await
            .expect("derived commit")
            .expect("derived item");
        assert_ne!(distinct.item_id, source_id);

        worker
            .soft_delete_async(source_id, 1_002)
            .await
            .expect("soft delete");
        assert!(matches!(
            worker.extension_get_async(source_id).await,
            Err(ClipboardHistoryError::ItemNotFound(id)) if id == source_id
        ));
        let unavailable = worker
            .capture_committed_async(fixture_capture("unavailable source"), derived)
            .await
            .expect_err("deleted source cannot authorize a derived capture");
        assert!(matches!(
            unavailable.downcast_ref::<ClipboardHistoryError>(),
            Some(ClipboardHistoryError::ItemNotFound(id)) if *id == source_id
        ));
        worker.shutdown().expect("shutdown fixture");
    }

    #[tokio::test]
    async fn failed_database_or_required_asset_and_empty_capture_publish_no_commit() {
        let directory = tempfile::tempdir().expect("owned clipboard fixture");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            directory.path().join("clipboard.db"),
            directory.path().join("assets"),
            retention(),
            1_000,
        )
        .expect("worker");
        let events = worker.subscribe_committed().expect("subscription");
        let staged = directory.path().join("native.bin");
        fs::write(&staged, b"owned native bytes").expect("stage asset");
        let connection = rusqlite::Connection::open(worker.database_path()).expect("fixture SQL");
        connection.execute_batch("CREATE TRIGGER reject_capture BEFORE INSERT ON clipboard_items BEGIN SELECT RAISE(ABORT, 'fixture rejection'); END;")
            .expect("inject actual database commit failure");
        let mut capture = fixture_capture("rejected");
        capture
            .native_formats
            .push(nxtools_protocol::ClipboardNativeFormat {
                format_id: 13,
                format_name: "UnicodeText".into(),
                data_path: staged.to_string_lossy().into_owned(),
                size_bytes: 18,
                sort_order: 0,
            });
        assert!(
            worker
                .capture_committed_async(capture, ClipboardCommitCausality::capture())
                .await
                .is_err()
        );
        assert!(!staged.exists());
        assert_eq!(
            fs::read_dir(directory.path().join("assets/native-formats"))
                .expect("assets")
                .count(),
            0
        );
        connection
            .execute_batch("DROP TRIGGER reject_capture;")
            .expect("remove fixture failure");
        let mut missing = fixture_capture("must not degrade to text");
        missing.image = Some(nxtools_protocol::ClipboardImageData {
            staging_path: directory
                .path()
                .join("missing.png")
                .to_string_lossy()
                .into_owned(),
            width: 1,
            height: 1,
            source_path: None,
        });
        assert!(
            worker
                .capture_committed_async(missing, ClipboardCommitCausality::capture())
                .await
                .is_err()
        );
        assert!(
            worker
                .capture_committed_async(fixture_capture(" "), ClipboardCommitCausality::capture())
                .await
                .expect("empty is ignored")
                .is_none()
        );
        assert_eq!(worker.counts_async().await.expect("counts").total, 0);
        assert!(events.receiver.try_recv().is_err());
        worker.shutdown().expect("shutdown fixture");
    }

    #[tokio::test]
    async fn slow_commit_subscriber_is_bounded_without_blocking_capture_or_other_subscriber() {
        let directory = tempfile::tempdir().expect("owned clipboard fixture");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            directory.path().join("clipboard.db"),
            directory.path().join("assets"),
            retention(),
            1_000,
        )
        .expect("worker");
        let slow = worker.subscribe_committed().expect("slow subscription");
        let fast = worker.subscribe_committed().expect("fast subscription");
        for index in 0..COMMIT_NOTIFICATION_CAPACITY + 3 {
            let committed = worker
                .capture_committed_async(
                    fixture_capture(&format!("fixture-{index}")),
                    ClipboardCommitCausality::capture(),
                )
                .await
                .expect("unblocked commit")
                .expect("item");
            assert_eq!(
                fast.receiver.try_recv().expect("independent event"),
                committed
            );
        }
        assert_eq!(slow.receiver.len(), COMMIT_NOTIFICATION_CAPACITY);
        assert_eq!(slow.dropped_count(), 3);
        assert_eq!(fast.dropped_count(), 0);
        worker.shutdown().expect("shutdown fixture");
    }

    use std::sync::mpsc;
    use std::time::Duration;

    fn retention() -> ClipboardRetentionPolicy {
        ClipboardRetentionPolicy {
            max_items: 1000,
            retention_days: 30,
        }
    }

    #[test]
    fn startup_creates_one_worker_owned_database_and_builtin_categories() {
        let directory = tempfile::tempdir().expect("clipboard worker directory");
        let database_path = directory.path().join("clipboard.db");
        let asset_directory = directory.path().join("clipboard-images");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            &database_path,
            &asset_directory,
            retention(),
            1_000,
        )
        .expect("start clipboard worker");

        assert!(database_path.is_file());
        assert!(asset_directory.is_dir());
        assert!(directory.path().join(LEGACY_RESET_MARKER_FILE).is_file());
        let async_runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build worker test runtime");
        assert_eq!(
            async_runtime
                .block_on(worker.counts_async())
                .expect("worker counts")
                .total,
            0
        );
        assert_eq!(
            async_runtime
                .block_on(worker.categories_async())
                .expect("worker categories")
                .len(),
            5
        );
    }

    #[test]
    fn migration_config_failure_keeps_worker_on_source_and_restart_config_unchanged() {
        let directory = tempfile::tempdir().expect("synthetic storage roots");
        let source = directory.path().join("source");
        let destination = directory.path().join("destination");
        fs::create_dir_all(&source).expect("create source");
        let config_path = directory.path().join("config-is-directory");
        fs::create_dir_all(&config_path).expect("force config commit failure");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            source.join("clipboard.db"),
            source.join("clipboard-images"),
            retention(),
            1_000,
        )
        .expect("start source worker");
        let failure = worker
            .migrate_storage(destination.clone(), config_path)
            .expect_err("config commit must fail");
        assert!(!failure.is_empty());
        assert_eq!(worker.database_path(), source.join("clipboard.db"));
        let async_runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("create count-query runtime");
        assert_eq!(
            async_runtime
                .block_on(worker.counts_async())
                .expect("source counts after failed commit")
                .total,
            0
        );
        assert!(source.join("clipboard.db").exists());
        worker.shutdown().expect("flush worker");
        let reopened = ClipboardHistory::open(source.join("clipboard.db")).expect("source restart");
        assert_eq!(reopened.counts().expect("reopened source counts").total, 0);
    }

    #[test]
    fn shutdown_barrier_flushes_accepted_requests_before_returning() {
        let directory = tempfile::tempdir().expect("clipboard shutdown directory");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            directory.path().join("clipboard.db"),
            directory.path().join("clipboard-images"),
            retention(),
            1_000,
        )
        .expect("start clipboard worker");
        worker
            .set_retention(retention())
            .expect("enqueue retention before shutdown");
        worker.shutdown().expect("flush clipboard worker");
    }

    #[test]
    fn legacy_reset_is_scoped_and_runs_only_once() {
        let directory = tempfile::tempdir().expect("clipboard reset directory");
        let root = directory.path();
        fs::write(root.join("clipboard.db"), b"legacy db").expect("legacy db");
        fs::write(root.join("clipboard.db-wal"), b"legacy wal").expect("legacy wal");
        fs::write(root.join("clipboard.db-shm"), b"legacy shm").expect("legacy shm");
        fs::create_dir_all(root.join("clipboard-images/native-formats")).expect("legacy assets");
        fs::write(root.join("clipboard-images/old.png"), b"old image").expect("old image");
        fs::create_dir_all(root.join("native-formats")).expect("legacy flat assets");
        fs::write(root.join("native-formats/old.bin"), b"old native").expect("old native");
        fs::write(root.join("config.json"), b"keep config").expect("config");
        fs::write(root.join("downloads.sqlite3"), b"keep downloads").expect("downloads");

        assert!(reset_legacy_clipboard_storage(root).expect("reset legacy storage"));
        assert!(root.join(LEGACY_RESET_MARKER_FILE).is_file());
        assert!(!root.join("clipboard.db").exists());
        assert!(!root.join("clipboard.db-wal").exists());
        assert!(!root.join("clipboard.db-shm").exists());
        assert!(!root.join("clipboard-images").exists());
        assert!(!root.join("native-formats").exists());
        assert_eq!(
            fs::read(root.join("config.json")).expect("config after reset"),
            b"keep config"
        );
        assert_eq!(
            fs::read(root.join("downloads.sqlite3")).expect("downloads after reset"),
            b"keep downloads"
        );

        fs::write(root.join("clipboard.db"), b"new db").expect("new db");
        fs::create_dir_all(root.join("clipboard-images")).expect("new assets");
        fs::write(root.join("clipboard-images/new.png"), b"new image").expect("new image");
        assert!(!reset_legacy_clipboard_storage(root).expect("second reset"));
        assert_eq!(
            fs::read(root.join("clipboard.db")).expect("db after marker"),
            b"new db"
        );
        assert_eq!(
            fs::read(root.join("clipboard-images/new.png")).expect("asset after marker"),
            b"new image"
        );
    }

    #[test]
    fn bounded_queue_rejects_after_capacity_without_unbounded_growth() {
        let directory = tempfile::tempdir().expect("clipboard queue directory");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            directory.path().join("clipboard.db"),
            directory.path().join("clipboard-images"),
            retention(),
            1_000,
        )
        .expect("start clipboard worker");
        let (started_sender, started_receiver) = mpsc::sync_channel(1);
        let (release_sender, release_receiver) = mpsc::sync_channel(1);
        let blocked_worker = worker.clone();
        let request_thread = thread::spawn(move || {
            let _: std::result::Result<(), String> =
                blocked_worker.request_state_message(move |_| {
                    started_sender.send(()).expect("notify blocked worker");
                    release_receiver.recv().expect("release blocked worker");
                    Ok(())
                });
        });
        started_receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("worker should enter blocking request");

        for _ in 0..CHANNEL_CAPACITY {
            worker
                .sender
                .try_send(ClipboardWriteRequest::SetRetention(retention()))
                .expect("queue should accept its configured capacity");
        }
        assert!(
            worker
                .sender
                .try_send(ClipboardWriteRequest::SetRetention(retention()))
                .is_err()
        );

        release_sender.send(()).expect("release worker request");
        request_thread.join().expect("blocked request thread");
    }

    #[tokio::test]
    async fn superseded_queries_are_skipped_before_database_execution() {
        let directory = tempfile::tempdir().expect("clipboard supersession directory");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            directory.path().join("clipboard.db"),
            directory.path().join("clipboard-images"),
            retention(),
            1_000,
        )
        .expect("start clipboard worker");
        let (started_sender, started_receiver) = mpsc::sync_channel(1);
        let (release_sender, release_receiver) = mpsc::sync_channel(1);
        let blocked_worker = worker.clone();
        let blocker = thread::spawn(move || {
            let result: Result<(), String> = blocked_worker.request_state_message(move |_| {
                started_sender.send(()).expect("notify blocked worker");
                release_receiver.recv().expect("release blocked worker");
                Ok(())
            });
            result.expect("blocked worker request");
        });
        started_receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("worker should enter blocking request");

        let first_worker = worker.clone();
        let first = tokio::spawn(async move {
            first_worker
                .query_category_page_async(
                    "",
                    nxtools_clipboard::BUILTIN_ALL_CATEGORY_ID,
                    ClipboardSearchScope::Content,
                    0,
                    20,
                    None,
                )
                .await
        });
        for _ in 0..1_000 {
            if !worker.sender.is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(!worker.sender.is_empty(), "first query was not queued");

        let second_worker = worker.clone();
        let second = tokio::spawn(async move {
            second_worker
                .query_category_page_async(
                    "",
                    nxtools_clipboard::BUILTIN_ALL_CATEGORY_ID,
                    ClipboardSearchScope::Content,
                    0,
                    20,
                    None,
                )
                .await
        });
        for _ in 0..1_000 {
            if worker.sender.len() >= 2 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(worker.sender.len() >= 2, "second query was not queued");

        release_sender.send(()).expect("release blocked worker");
        blocker.join().expect("join blocked worker");
        assert!(matches!(
            first.await.expect("join first query"),
            Err(ClipboardHistoryError::QuerySuperseded)
        ));
        assert!(second.await.expect("join second query").is_ok());
        worker.shutdown().expect("flush clipboard worker");
    }

    #[tokio::test]
    async fn async_queries_deliver_worker_replies_without_a_blocking_receive() {
        let directory = tempfile::tempdir().expect("clipboard async directory");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            directory.path().join("clipboard.db"),
            directory.path().join("clipboard-images"),
            retention(),
            1_000,
        )
        .expect("start clipboard worker");

        let counts = worker.counts_async().await.expect("async worker counts");
        assert_eq!(counts.total, 0);
        let categories = worker
            .categories_async()
            .await
            .expect("async worker categories");
        assert_eq!(categories.len(), 5);
        let page = worker
            .query_category_page_async(
                "",
                nxtools_clipboard::BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Content,
                0,
                20,
                None,
            )
            .await
            .expect("async worker page");
        assert!(page.items.is_empty());
        assert_eq!(page.total, 0);
        assert!(!page.has_more);
        let sources = worker
            .category_sources_async(nxtools_clipboard::BUILTIN_ALL_CATEGORY_ID)
            .await
            .expect("async worker category sources");
        assert!(sources.is_empty());

        worker.shutdown().expect("flush clipboard worker");
    }

    #[tokio::test]
    async fn async_query_surfaces_history_errors_without_a_boundary_marker() {
        let directory = tempfile::tempdir().expect("clipboard async error directory");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            directory.path().join("clipboard.db"),
            directory.path().join("clipboard-images"),
            retention(),
            1_000,
        )
        .expect("start clipboard worker");

        let error = worker
            .category_sources_async("missing-category")
            .await
            .expect_err("unknown category must fail the async query");
        assert_eq!(worker_boundary_error(&error), None);
        assert!(matches!(
            error,
            ClipboardHistoryError::CategoryNotFound(ref category_id)
                if category_id == "missing-category"
        ));

        worker.shutdown().expect("flush clipboard worker");
    }

    #[tokio::test]
    async fn async_query_marks_a_full_queue_as_a_distinct_boundary_error() {
        let directory = tempfile::tempdir().expect("clipboard async queue directory");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            directory.path().join("clipboard.db"),
            directory.path().join("clipboard-images"),
            retention(),
            1_000,
        )
        .expect("start clipboard worker");
        let (started_sender, started_receiver) = mpsc::sync_channel(1);
        let (release_sender, release_receiver) = mpsc::sync_channel(1);
        let blocked_worker = worker.clone();
        let request_thread = thread::spawn(move || {
            let _: std::result::Result<(), String> =
                blocked_worker.request_state_message(move |_| {
                    started_sender.send(()).expect("notify blocked worker");
                    release_receiver.recv().expect("release blocked worker");
                    Ok(())
                });
        });
        started_receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("worker should enter blocking request");

        for _ in 0..CHANNEL_CAPACITY {
            worker
                .sender
                .try_send(ClipboardWriteRequest::SetRetention(retention()))
                .expect("queue should accept its configured capacity");
        }

        let error = worker
            .counts_async()
            .await
            .expect_err("a full queue must reject the async request");
        assert_eq!(
            worker_boundary_error(&error),
            Some(ClipboardWorkerBoundaryError::QueueRejected)
        );

        release_sender.send(()).expect("release worker request");
        request_thread.join().expect("blocked request thread");
    }

    #[test]
    fn worker_boundary_errors_stay_distinct_from_history_errors() {
        for kind in [
            ClipboardWorkerBoundaryError::QueueRejected,
            ClipboardWorkerBoundaryError::WorkerClosed,
            ClipboardWorkerBoundaryError::ReplyTypeMismatch,
        ] {
            let error = worker_boundary_history_error(kind);
            assert_eq!(worker_boundary_error(&error), Some(kind));
        }
        assert_eq!(
            worker_boundary_error(&ClipboardHistoryError::EmptyTextEdit),
            None
        );
        assert_eq!(
            worker_boundary_error(&ClipboardHistoryError::CategoryNotFound("missing".into())),
            None
        );
    }

    #[test]
    fn startup_cleanup_purges_expired_managed_asset_files_from_disk() {
        let directory = tempfile::tempdir().expect("startup cleanup directory");
        let db_path = directory.path().join("clipboard.db");
        let asset_dir = directory.path().join("clipboard-images");
        fs::create_dir_all(&asset_dir).expect("create asset dir");
        fs::write(directory.path().join(LEGACY_RESET_MARKER_FILE), b"1").expect("reset marker");

        let expired_asset = asset_dir.join("expired.png");
        fs::write(&expired_asset, b"expired-image-bytes").expect("seed expired asset");
        let kept_asset = asset_dir.join("kept.png");
        fs::write(&kept_asset, b"kept-image-bytes").expect("seed kept asset");

        let day_ms = 24 * 60 * 60 * 1_000_i64;
        {
            let mut history = ClipboardHistory::open(&db_path).expect("seed history");
            let nxtools_clipboard::CaptureOutcome::Inserted(expired) = history
                .capture_image(nxtools_clipboard::ImageCapture {
                    image_path: expired_asset.to_string_lossy().into_owned(),
                    width: 10,
                    height: 10,
                    native_formats: Vec::new(),
                    source: nxtools_clipboard::CaptureSource {
                        window_handle: 1,
                        process_id: 1,
                        process_name: "fixture.exe".into(),
                        window_title: "fixture".into(),
                        process_icon_path: String::new(),
                    },
                    captured_at_unix_ms: 1_000,
                })
                .expect("capture expired image")
            else {
                panic!("expired image must insert");
            };
            history
                .soft_delete(expired.id, 2_000)
                .expect("soft delete expired image");
            history
                .capture_image(nxtools_clipboard::ImageCapture {
                    image_path: kept_asset.to_string_lossy().into_owned(),
                    width: 10,
                    height: 10,
                    native_formats: Vec::new(),
                    source: nxtools_clipboard::CaptureSource {
                        window_handle: 1,
                        process_id: 1,
                        process_name: "fixture.exe".into(),
                        window_title: "fixture".into(),
                        process_icon_path: String::new(),
                    },
                    captured_at_unix_ms: 10 * day_ms,
                })
                .expect("capture active image");
        }

        let worker = ClipboardCaptureWorkerHandle::spawn(
            db_path,
            asset_dir,
            ClipboardRetentionPolicy {
                max_items: 100,
                retention_days: 7,
            },
            10 * day_ms + 5_000,
        )
        .expect("spawn worker with startup cleanup");
        worker.shutdown().expect("shutdown worker");

        assert!(
            !expired_asset.exists(),
            "startup cleanup must delete purged managed asset files from disk"
        );
        assert!(
            kept_asset.exists(),
            "startup cleanup must retain active managed asset files"
        );
    }

    #[test]
    fn spawn_returns_before_startup_maintenance_finishes_and_shutdown_drains_purge() {
        let directory = tempfile::tempdir().expect("deferred startup maintenance dir");
        let db_path = directory.path().join("clipboard.db");
        let asset_dir = directory.path().join("clipboard-images");
        let native_dir = asset_dir.join("native-formats");
        fs::create_dir_all(&native_dir).expect("create native formats dir");
        fs::write(directory.path().join(LEGACY_RESET_MARKER_FILE), b"1").expect("reset marker");

        let redundant_dib = native_dir.join("legacy-dib.bin");
        fs::write(&redundant_dib, b"legacy-uncompressed-dib").expect("seed legacy dib");
        let kept_image = asset_dir.join("kept.png");
        fs::write(&kept_image, b"kept-png").expect("seed kept image");

        {
            let mut history = ClipboardHistory::open(&db_path).expect("seed history");
            history
                .capture_image(nxtools_clipboard::ImageCapture {
                    image_path: kept_image.to_string_lossy().into_owned(),
                    width: 10,
                    height: 10,
                    native_formats: vec![nxtools_clipboard::ClipboardNativeFormat {
                        format_id: 17,
                        format_name: "CF_DIBV5".into(),
                        data_path: redundant_dib.to_string_lossy().into_owned(),
                        size_bytes: 23,
                        sort_order: 0,
                    }],
                    source: nxtools_clipboard::CaptureSource {
                        window_handle: 1,
                        process_id: 1,
                        process_name: "fixture.exe".into(),
                        window_title: "fixture".into(),
                        process_icon_path: String::new(),
                    },
                    captured_at_unix_ms: 1_000,
                })
                .expect("capture legacy image with dib");
        }

        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        let spawn_started = std::time::Instant::now();
        let worker = ClipboardCaptureWorkerHandle::spawn_with_maintenance_hook_for_test(
            db_path,
            asset_dir,
            ClipboardRetentionPolicy {
                max_items: 100,
                retention_days: 7,
            },
            2_000,
            Box::new(move || {
                let _ = entered_tx.send(());
                let _ = release_rx.recv_timeout(Duration::from_secs(5));
            }),
        )
        .expect("spawn must return before blocked startup maintenance finishes");
        assert!(
            spawn_started.elapsed() < Duration::from_millis(500),
            "spawn blocked on startup maintenance: {:?}",
            spawn_started.elapsed()
        );
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker thread enters deferred startup maintenance");
        let _ = release_tx.send(());
        worker.shutdown().expect("shutdown drains maintenance");

        assert!(
            !redundant_dib.exists(),
            "deferred startup compaction must delete redundant image native format file"
        );
        assert!(
            kept_image.exists(),
            "deferred startup compaction must preserve active image file"
        );
    }

    #[tokio::test]
    async fn update_text_async_deletes_unreferenced_native_bin_and_keeps_shared_bin() {
        let directory = tempfile::tempdir().expect("text edit asset cleanup directory");
        let db_path = directory.path().join("clipboard.db");
        let asset_dir = directory.path().join("clipboard-images");
        let worker =
            ClipboardCaptureWorkerHandle::spawn(db_path, asset_dir.clone(), retention(), 1_000)
                .expect("spawn worker");

        let unique_stage = directory.path().join("unique.bin");
        let shared_stage_a = directory.path().join("shared_a.bin");
        let shared_stage_b = directory.path().join("shared_b.bin");
        fs::write(&unique_stage, b"unique-html-payload").expect("write unique stage");
        fs::write(&shared_stage_a, b"shared-rtf-payload").expect("write shared stage a");
        fs::write(&shared_stage_b, b"shared-rtf-payload").expect("write shared stage b");

        let first = worker
            .capture_committed_async(
                ClipboardCapture {
                    text: Some("editable rich text".into()),
                    image: None,
                    paths: Vec::new(),
                    native_formats: vec![
                        nxtools_protocol::ClipboardNativeFormat {
                            format_id: 49_152,
                            format_name: "HTML Format".into(),
                            data_path: unique_stage.to_string_lossy().into_owned(),
                            size_bytes: 19,
                            sort_order: 0,
                        },
                        nxtools_protocol::ClipboardNativeFormat {
                            format_id: 49_153,
                            format_name: "Rich Text Format".into(),
                            data_path: shared_stage_a.to_string_lossy().into_owned(),
                            size_bytes: 18,
                            sort_order: 1,
                        },
                    ],
                    source_icon_staging_path: None,
                    source: nxtools_protocol::ForegroundContext {
                        window_handle: 1,
                        focus_window_handle: 1,
                        process_id: 1,
                        process_name: "editor.exe".into(),
                        window_title: "doc".into(),
                    },
                    captured_at_unix_ms: 2_000,
                },
                ClipboardCommitCausality::capture(),
            )
            .await
            .expect("commit first capture")
            .expect("first item committed");

        let second = worker
            .capture_committed_async(
                ClipboardCapture {
                    text: Some("other rich text sharing rtf".into()),
                    image: None,
                    paths: Vec::new(),
                    native_formats: vec![nxtools_protocol::ClipboardNativeFormat {
                        format_id: 49_153,
                        format_name: "Rich Text Format".into(),
                        data_path: shared_stage_b.to_string_lossy().into_owned(),
                        size_bytes: 18,
                        sort_order: 0,
                    }],
                    source_icon_staging_path: None,
                    source: nxtools_protocol::ForegroundContext {
                        window_handle: 1,
                        focus_window_handle: 1,
                        process_id: 1,
                        process_name: "editor.exe".into(),
                        window_title: "doc".into(),
                    },
                    captured_at_unix_ms: 3_000,
                },
                ClipboardCommitCausality::capture(),
            )
            .await
            .expect("commit second capture")
            .expect("second item committed");

        let first_formats = worker
            .native_formats_async(first.item_id)
            .await
            .expect("read first formats");
        assert_eq!(first_formats.len(), 2);
        let unique_path = PathBuf::from(&first_formats[0].data_path);
        let shared_path = PathBuf::from(&first_formats[1].data_path);
        assert!(unique_path.is_file());
        assert!(shared_path.is_file());

        let edited = worker
            .update_text_async(first.item_id, "plain edited text")
            .await
            .expect("update text");
        assert_eq!(edited.text, "plain edited text");
        assert!(
            !unique_path.exists(),
            "unreferenced native .bin asset must be deleted after text edit"
        );
        assert!(
            shared_path.is_file(),
            "shared native .bin asset still referenced by another item must remain"
        );
        assert_eq!(
            worker
                .native_formats_async(second.item_id)
                .await
                .expect("read second formats")
                .len(),
            1
        );

        worker.shutdown().expect("shutdown worker");
    }

    #[test]
    fn promote_asset_skips_copy_and_temp_file_when_destination_already_exists() {
        let directory = tempfile::tempdir().expect("promote asset dedup directory");
        let source = directory.path().join("source.bin");
        let destination_dir = directory.path().join("assets");
        fs::create_dir_all(&destination_dir).expect("create assets dir");
        let destination = destination_dir.join("cached.bin");
        fs::write(&destination, b"cached-content").expect("seed cached destination");
        let original_mtime = fs::metadata(&destination)
            .expect("destination metadata")
            .modified()
            .expect("destination mtime");
        thread::sleep(Duration::from_millis(25));
        fs::write(&source, b"new-stage-content").expect("seed staging source");

        // Exclusively lock `source` on Windows so any attempt to open/copy it fails immediately.
        #[cfg(windows)]
        let _exclusive_source_lock = {
            use std::os::windows::fs::OpenOptionsExt;
            OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(&source)
                .expect("exclusively lock source")
        };

        let mut created_assets = Vec::new();
        let promoted = promote_asset(&source, destination.clone(), &mut created_assets)
            .expect("existing destination should short-circuit without copying");
        assert_eq!(promoted, destination.to_string_lossy());
        assert!(created_assets.is_empty());
        assert_eq!(
            fs::metadata(&destination)
                .expect("destination metadata after")
                .modified()
                .expect("destination mtime after"),
            original_mtime
        );
        assert_eq!(
            fs::read(&destination).expect("destination content"),
            b"cached-content"
        );
        let entries: Vec<_> = fs::read_dir(&destination_dir)
            .expect("read assets dir")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(entries.len(), 1, "no temporary files may be left behind");
    }

    #[tokio::test]
    async fn disk_referenced_image_does_not_copy_into_assets_and_cleanup_preserves_original() {
        let directory = tempfile::tempdir().expect("disk image fixture directory");
        let external_dir = directory.path().join("external");
        let asset_dir = directory.path().join("clipboard-images");
        fs::create_dir_all(&external_dir).expect("create external dir");
        let external_png = external_dir.join("photo.png");
        fs::write(&external_png, b"user-disk-image-bytes").expect("write external image");
        let staged_dib = directory.path().join("staged-dib.bin");
        fs::write(&staged_dib, b"transient-dib-bytes").expect("write staged dib");

        let db_path = directory.path().join("clipboard.db");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            db_path.clone(),
            asset_dir.clone(),
            ClipboardRetentionPolicy {
                max_items: 100,
                retention_days: 7,
            },
            1_000,
        )
        .expect("spawn worker");

        let mut capture = fixture_capture("");
        capture.image = Some(nxtools_protocol::ClipboardImageData {
            staging_path: String::new(),
            width: 640,
            height: 480,
            source_path: Some(external_png.to_string_lossy().into_owned()),
        });
        capture
            .native_formats
            .push(nxtools_protocol::ClipboardNativeFormat {
                format_id: 17,
                format_name: String::new(),
                data_path: staged_dib.to_string_lossy().into_owned(),
                size_bytes: 19,
                sort_order: 0,
            });

        let committed = worker
            .capture_committed_async(capture, ClipboardCommitCausality::capture())
            .await
            .expect("commit disk image")
            .expect("committed item");
        let item = worker
            .active_item_async(committed.item_id)
            .await
            .expect("read committed item");
        assert_eq!(item.image_path, external_png.to_string_lossy());
        assert!(
            worker
                .native_formats_async(committed.item_id)
                .await
                .expect("read image formats")
                .is_empty(),
            "image captures must not persist native format blobs"
        );
        assert!(
            !staged_dib.exists(),
            "staging format files must still be cleaned up"
        );
        assert!(
            !fs::read_dir(&asset_dir)
                .expect("read asset dir")
                .any(|entry| entry.expect("entry").path().is_file()),
            "disk image must not be copied into clipboard-images/"
        );
        assert_eq!(
            fs::read_dir(asset_dir.join("native-formats"))
                .expect("read native-formats dir")
                .count(),
            0,
            "image capture must not write files into native-formats/"
        );

        // Permanently purge the soft-deleted item and verify the external disk file survives.
        let day_ms = 24 * 60 * 60 * 1_000_i64;
        worker
            .soft_delete_async(committed.item_id, 2_000)
            .await
            .expect("soft delete disk image");
        worker
            .enqueue_cleanup(
                ClipboardRetentionPolicy {
                    max_items: 100,
                    retention_days: 7,
                },
                10 * day_ms,
            )
            .expect("enqueue cleanup");
        worker.shutdown().expect("shutdown worker");

        assert!(
            external_png.is_file(),
            "retention purge must never delete user external disk image"
        );
    }

    #[test]
    fn startup_compaction_reclaims_legacy_image_native_format_bins() {
        let directory = tempfile::tempdir().expect("startup compaction dir");
        let db_path = directory.path().join("clipboard.db");
        let asset_dir = directory.path().join("clipboard-images");
        let native_dir = asset_dir.join("native-formats");
        fs::create_dir_all(&native_dir).expect("create native dir");
        fs::write(directory.path().join(LEGACY_RESET_MARKER_FILE), b"1").expect("reset marker");

        let image_png = asset_dir.join("shot.png");
        fs::write(&image_png, b"png-bytes").expect("seed png");
        let legacy_dib = native_dir.join("legacy-dib.bin");
        fs::write(&legacy_dib, vec![0_u8; 4096]).expect("seed legacy dib");
        let text_html = native_dir.join("text-html.bin");
        fs::write(&text_html, b"<b>keep</b>").expect("seed text html");

        {
            let mut history = ClipboardHistory::open(&db_path).expect("seed history");
            history
                .capture_image(nxtools_clipboard::ImageCapture {
                    image_path: image_png.to_string_lossy().into_owned(),
                    width: 100,
                    height: 100,
                    native_formats: vec![ClipboardNativeFormat {
                        format_id: 17,
                        format_name: String::new(),
                        data_path: legacy_dib.to_string_lossy().into_owned(),
                        size_bytes: 4096,
                        sort_order: 0,
                    }],
                    source: CaptureSource {
                        window_handle: 1,
                        process_id: 1,
                        process_name: "shot.exe".into(),
                        process_icon_path: String::new(),
                        window_title: String::new(),
                    },
                    captured_at_unix_ms: 1_000,
                })
                .expect("seed image");
            history
                .capture(TextCapture {
                    text: "keep html".into(),
                    native_formats: vec![ClipboardNativeFormat {
                        format_id: 49_200,
                        format_name: "HTML Format".into(),
                        data_path: text_html.to_string_lossy().into_owned(),
                        size_bytes: 11,
                        sort_order: 0,
                    }],
                    source: CaptureSource {
                        window_handle: 1,
                        process_id: 1,
                        process_name: "editor.exe".into(),
                        process_icon_path: String::new(),
                        window_title: String::new(),
                    },
                    captured_at_unix_ms: 2_000,
                })
                .expect("seed text");
        }

        let worker = ClipboardCaptureWorkerHandle::spawn(db_path, asset_dir, retention(), 3_000)
            .expect("spawn worker with startup compaction");
        worker.shutdown().expect("shutdown worker");

        assert!(
            !legacy_dib.exists(),
            "startup compaction must remove unreferenced legacy image DIB blobs"
        );
        assert!(image_png.is_file(), "image PNG itself must remain intact");
        assert!(
            text_html.is_file(),
            "text native format blobs must remain intact"
        );
    }
}
