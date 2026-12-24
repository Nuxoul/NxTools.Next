use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, Write};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use nxtools_finder::FileQuery;
use nxtools_ipc::{read_bounded_sync_frame, write_envelope_sync};
use nxtools_protocol::{
    Envelope, HelloAck, IndexDriveStatus, IndexPhase, IndexRebuildReason, IndexSearchBatch,
    IndexSearchItem, IndexSearchRequest, IndexSettings, IndexStatus, IndexerCommand, IndexerEvent,
    Message, Pong, ProtocolFault,
};
use rayon::prelude::*;
use sysinfo::Disks;
use tracing::{info, warn};

mod maintenance;
use maintenance::VolumeMaintenance;
#[cfg(test)]
mod maintenance_tests;
mod mft;
mod recent;
mod search_data;
mod session_runtime;

pub use session_runtime::SharedIndexerRuntime;
use session_runtime::{RuntimeOutput, SessionEndpoint, pump_requests};
mod settings;
mod usn;

use mft::{MftEntryRef, MftSnapshot};

type SnapshotScanner = dyn Fn(&str) -> Result<MftSnapshot> + Send + Sync;
type JournalPoller = dyn Fn(&MftSnapshot) -> Result<usn::JournalPoll> + Send + Sync;
type SnapshotCompactor = dyn Fn(&MftSnapshot) -> Result<MftSnapshot> + Send + Sync;
pub type ServiceCommandHandler = dyn Fn(&Envelope) -> Option<Vec<Envelope>> + Send + Sync;
const RUNTIME_QUEUE_CAPACITY: usize = 64;
const MAX_SEARCH_RESULTS: usize = 200;
const NAME_SEARCH_MATERIALIZATION_HEADROOM: usize = 4;
const NAME_SEARCH_POOL_BUFFERS_PER_THREAD: usize = 2;
const NAME_SEARCH_POOL_MAX_CAPACITY: usize =
    MAX_SEARCH_RESULTS * NAME_SEARCH_MATERIALIZATION_HEADROOM * 2;
const SEARCH_BATCH_SIZE: usize = 20;
const PREFERRED_DIRECTORY_SCORE_BONUS: i64 = 1_250;
const FAIL_CLOSED_INDEX_SCOPE: &str = "__NXTOOLS_INDEX_SETTINGS_RECOVERY_REQUIRED__";

struct BuildOutcome {
    status: IndexStatus,
    snapshots: Vec<MftSnapshot>,
    attempted_mount_points: Vec<String>,
    errors: Vec<(String, String, Option<i32>)>,
}

struct PendingBuild {
    generation: u64,
    drives: Vec<IndexDriveStatus>,
    missing_only: bool,
}

fn merge_pending_build(mut current: PendingBuild, incoming: PendingBuild) -> PendingBuild {
    for drive in incoming.drives {
        if let Some(existing) = current.drives.iter_mut().find(|existing| {
            existing
                .mount_point
                .eq_ignore_ascii_case(&drive.mount_point)
        }) {
            *existing = drive;
        } else {
            current.drives.push(drive);
        }
    }
    current.generation = incoming.generation;
    current.missing_only &= incoming.missing_only;
    current
}

enum JournalMaintenance {
    NoChange,
    CursorAdvanced,
    StatusChanged,
    Updated,
    CompactionRequired {
        mount_points: Vec<String>,
    },
    RebuildRequired {
        mount_points: Vec<String>,
        compaction_mount_points: Vec<String>,
    },
}

const JOURNAL_POLL_MIN_DELAY: Duration = Duration::from_secs(1);
const JOURNAL_POLL_MAX_IDLE_DELAY: Duration = Duration::from_secs(8);
const COMPACTION_RETRY_MIN_DELAY: Duration = Duration::from_secs(5);
const COMPACTION_RETRY_MAX_DELAY: Duration = Duration::from_secs(300);

#[derive(Clone)]
struct CompactionRetry {
    failures: u32,
    retry_at: Instant,
}

fn compaction_retry_delay(failures: u32) -> Duration {
    let multiplier = 1_u32 << failures.saturating_sub(1).min(6);
    (COMPACTION_RETRY_MIN_DELAY * multiplier).min(COMPACTION_RETRY_MAX_DELAY)
}

struct JournalPollSchedule {
    next_due: Instant,
    idle_delay: Duration,
}

impl JournalPollSchedule {
    fn new(now: Instant) -> Self {
        Self {
            next_due: now + JOURNAL_POLL_MIN_DELAY,
            idle_delay: JOURNAL_POLL_MIN_DELAY,
        }
    }

    fn remaining(&self, now: Instant) -> Duration {
        self.next_due.saturating_duration_since(now)
    }

    fn record(&mut self, maintenance: &JournalMaintenance, now: Instant) {
        match maintenance {
            JournalMaintenance::Updated
            | JournalMaintenance::CompactionRequired { .. }
            | JournalMaintenance::RebuildRequired { .. } => {
                self.idle_delay = JOURNAL_POLL_MIN_DELAY;
            }
            JournalMaintenance::NoChange
            | JournalMaintenance::CursorAdvanced
            | JournalMaintenance::StatusChanged => {
                self.idle_delay = (self.idle_delay * 2).min(JOURNAL_POLL_MAX_IDLE_DELAY);
            }
        }
        self.next_due = now + self.idle_delay;
    }

    fn reset(&mut self, now: Instant) {
        self.idle_delay = JOURNAL_POLL_MIN_DELAY;
        self.next_due = now + self.idle_delay;
    }

    fn defer_until(&mut self, retry_at: Instant) {
        // Compaction backoff is per volume. It must never postpone the shared USN poll,
        // otherwise one unhealthy volume would make healthy volumes stale.
        self.next_due = self.next_due.min(retry_at);
    }
}

enum RuntimeEvent {
    Attach {
        endpoint: SessionEndpoint,
        handshake: Envelope,
        registered: mpsc::SyncSender<u64>,
    },
    Request {
        lease: u64,
        request: Envelope,
    },
    ReaderClosed {
        lease: u64,
    },
    ReaderFailed {
        lease: u64,
        error: anyhow::Error,
    },
    BuildVolume {
        generation: u64,
        outcome: BuildOutcome,
    },
    BuildFinished {
        generation: u64,
        elapsed_ms: u64,
        volume_count: usize,
    },
    BuildFailed {
        generation: u64,
        mount_points: Vec<String>,
        message: String,
    },
    SearchCompleted {
        lease: u64,
        task_id: u64,
        response: Envelope,
    },
    CompactionCompleted {
        mount_point: String,
        journal_id: Option<u64>,
        next_usn: Option<i64>,
        snapshot: MftSnapshot,
    },
    CompactionFailed {
        mount_point: String,
        message: String,
    },
    /// Wakes the coordinator; `ActiveJournalPoll` owns the outcome.
    JournalPolled,
}

struct VolumePoll {
    mount_point: String,
    result: Result<usn::JournalPoll>,
    persistence: Option<(Result<()>, Duration)>,
}

/// Polls every enabled volume in order and saves each successor before anyone can publish it.
/// An unchanged volume is saved again only while its previous save is still failed.
fn poll_volumes(
    snapshots: &[MftSnapshot],
    settings: &IndexSettings,
    unsaved: &HashSet<String>,
    poll: &JournalPoller,
    persist: &impl Fn(&MftSnapshot) -> Result<()>,
) -> Vec<VolumePoll> {
    snapshots
        .iter()
        .filter(|snapshot| index_settings_volume_enabled(settings, &snapshot.mount_point))
        .map(|snapshot| {
            let result = poll(snapshot);
            let pending = match &result {
                Ok(usn::JournalPoll::CursorAdvanced(updated))
                | Ok(usn::JournalPoll::Updated(updated)) => Some(updated),
                Ok(usn::JournalPoll::NoChange)
                    if unsaved.contains(&normalized_mount_key(&snapshot.mount_point)) =>
                {
                    Some(snapshot)
                }
                _ => None,
            };
            let persistence = pending.map(|snapshot| {
                let started = Instant::now();
                (persist(snapshot), started.elapsed())
            });
            VolumePoll {
                mount_point: snapshot.mount_point.clone(),
                result,
                persistence,
            }
        })
        .collect()
}

/// Volume reads, metadata lookups and delta syncs run here so that searches and cancellation
/// keep their coordinator. The worker only sees immutable snapshots; publication stays with the
/// coordinator, which runs no build or compaction until this poll has settled.
struct ActiveJournalPoll {
    outcome: mpsc::Receiver<Vec<VolumePoll>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl ActiveJournalPoll {
    fn spawn(
        snapshots: Arc<Vec<MftSnapshot>>,
        settings: IndexSettings,
        unsaved: HashSet<String>,
        poller: Arc<JournalPoller>,
        events: mpsc::SyncSender<RuntimeEvent>,
    ) -> Self {
        let (completed, outcome) = mpsc::sync_channel(1);
        let worker = thread::spawn(move || {
            let polls = poll_volumes(
                &snapshots,
                &settings,
                &unsaved,
                poller.as_ref(),
                &mft::persist_system_delta,
            );
            // The input mapping must have no worker owner once the coordinator may retire it.
            drop(snapshots);
            let _ = completed.send(polls);
            // Never block here: shutdown joins this worker after it stops draining the queue,
            // and a full queue already keeps the coordinator turning.
            let _ = events.try_send(RuntimeEvent::JournalPolled);
        });
        Self {
            outcome,
            worker: Some(worker),
        }
    }

    fn try_finish(&mut self) -> Option<Vec<VolumePoll>> {
        match self.outcome.try_recv() {
            Ok(polls) => Some(polls),
            Err(mpsc::TryRecvError::Empty) => None,
            // Only a panicking worker leaves no outcome; the coordinator must fail with it.
            Err(mpsc::TryRecvError::Disconnected) => {
                if let Some(Err(panic)) = self.worker.take().map(thread::JoinHandle::join) {
                    resume_unwind(panic);
                }
                Some(Vec::new())
            }
        }
    }
}

impl Drop for ActiveJournalPoll {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct SearchJob {
    lease: u64,
    task_id: u64,
    request: Envelope,
    snapshots: Arc<Vec<MftSnapshot>>,
    settings: IndexSettings,
}

#[cfg(test)]
type SearchObserver = Arc<dyn Fn(&SearchJob) + Send + Sync>;

struct SearchIdentity {
    lease: u64,
    request: nxtools_protocol::IndexSearchCancel,
}

const fn generation_channel(generation: u64) -> usize {
    if (generation >> 63) != 0 { 1 } else { 0 }
}

#[derive(Default)]
struct SearchChannelState {
    current: Option<SearchIdentity>,
    pending: Option<SearchJob>,
}

#[derive(Default)]
struct SearchWorkerState {
    channels: [SearchChannelState; 2],
    closed: bool,
    #[cfg(test)]
    observer: Option<SearchObserver>,
}

fn take_next_pending_job(
    channels: &mut [SearchChannelState; 2],
    next_channel: &mut usize,
) -> Option<(usize, SearchJob)> {
    let first = *next_channel & 1;
    let second = 1 - first;
    for channel in [first, second] {
        if let Some(job) = channels[channel].pending.take() {
            *next_channel = 1 - channel;
            return Some((channel, job));
        }
    }
    None
}

struct SearchExecutor {
    state: Arc<(Mutex<SearchWorkerState>, Condvar)>,
    active_tasks: [Arc<AtomicU64>; 2],
    worker: Option<thread::JoinHandle<()>>,
}

impl SearchExecutor {
    #[cfg(test)]
    fn start(active_task: Arc<AtomicU64>, events: mpsc::SyncSender<RuntimeEvent>) -> Self {
        Self::start_channels([active_task, Arc::new(AtomicU64::new(0))], events)
    }

    fn start_channels(
        active_tasks: [Arc<AtomicU64>; 2],
        events: mpsc::SyncSender<RuntimeEvent>,
    ) -> Self {
        let state = Arc::new((Mutex::new(SearchWorkerState::default()), Condvar::new()));
        let worker_state = Arc::clone(&state);
        let worker_active_tasks = [Arc::clone(&active_tasks[0]), Arc::clone(&active_tasks[1])];
        let worker = thread::spawn(move || {
            let mut next_channel = 0_usize;
            loop {
                let (channel, job) = {
                    let (lock, ready) = &*worker_state;
                    let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
                    loop {
                        if state.closed {
                            return;
                        }
                        if let Some(found) =
                            take_next_pending_job(&mut state.channels, &mut next_channel)
                        {
                            break found;
                        }
                        state = ready.wait(state).unwrap_or_else(|error| error.into_inner());
                    }
                };
                #[cfg(test)]
                {
                    let observer = worker_state
                        .0
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .observer
                        .clone();
                    if let Some(observer) = observer {
                        observer(&job);
                    }
                }
                let correlation_id = job.request.id;
                let task_id = job.task_id;
                let started = Instant::now();
                run_snapshot_search(job, &worker_active_tasks[channel], &events);
                if worker_active_tasks[channel].load(Ordering::Acquire) != task_id {
                    info!(event = "indexer.search.retired", %correlation_id,
                        elapsed_us = started.elapsed().as_micros() as u64,
                        reason = "cancelled_or_superseded", "search worker released its job");
                }
            }
        });
        Self {
            state,
            active_tasks,
            worker: Some(worker),
        }
    }

    fn submit(&self, job: SearchJob) {
        let Message::IndexerCommand(IndexerCommand::Search(search)) = &job.request.message else {
            return;
        };
        let channel = generation_channel(search.generation);
        let identity = SearchIdentity {
            lease: job.lease,
            request: nxtools_protocol::IndexSearchCancel {
                request_id: job.request.id,
                generation: search.generation,
            },
        };
        let (lock, ready) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
        self.active_tasks[channel].store(job.task_id, Ordering::Release);
        state.channels[channel].current = Some(identity);
        state.channels[channel].pending = Some(job);
        ready.notify_one();
    }

    fn cancel(&self, lease: u64, request: &nxtools_protocol::IndexSearchCancel) -> bool {
        let channel = generation_channel(request.generation);
        let mut state = self
            .state
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !state.channels[channel]
            .current
            .as_ref()
            .is_some_and(|current| current.lease == lease && current.request == *request)
        {
            return false;
        }
        self.active_tasks[channel].store(0, Ordering::Release);
        state.channels[channel].current = None;
        state.channels[channel].pending = None;
        true
    }

    fn retire(&self) {
        let mut state = self
            .state
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for (channel, slot) in state.channels.iter_mut().enumerate() {
            self.active_tasks[channel].store(0, Ordering::Release);
            slot.current = None;
            slot.pending = None;
        }
    }
}

impl Drop for SearchExecutor {
    fn drop(&mut self) {
        for active_task in &self.active_tasks {
            active_task.store(u64::MAX, Ordering::Release);
        }
        let (lock, ready) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|error| error.into_inner());
        state.closed = true;
        for slot in &mut state.channels {
            slot.current = None;
            slot.pending = None;
        }
        ready.notify_one();
        drop(state);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub struct IndexerService {
    status: IndexStatus,
    build_errors: BTreeMap<String, String>,
    journal_errors: BTreeMap<String, String>,
    persistence_errors: BTreeMap<String, String>,
    settings_persistence_error: Option<String>,
    compaction_errors: BTreeMap<String, String>,
    compaction_retries: HashMap<String, CompactionRetry>,
    maintenance: BTreeMap<String, VolumeMaintenance>,
    active_generations: [Option<u64>; 2],
    snapshots: Arc<Vec<MftSnapshot>>,
    settings: IndexSettings,
    persist_settings: bool,
    #[cfg(test)]
    search_observer: Option<SearchObserver>,
    #[cfg(test)]
    compaction_source: Option<Arc<SnapshotCompactor>>,
}

fn persistence_native_error(error: &anyhow::Error) -> Option<i32> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<std::io::Error>())
        .and_then(std::io::Error::raw_os_error)
}

struct VolumeDescriptor {
    mount_point: String,
    file_system: String,
}

impl VolumeDescriptor {
    fn new(mount_point: impl Into<String>, file_system: impl Into<String>) -> Self {
        Self {
            mount_point: mount_point.into(),
            file_system: file_system.into(),
        }
    }
}

fn system_volume_descriptors() -> Vec<VolumeDescriptor> {
    let disks = Disks::new_with_refreshed_list();
    disks
        .list()
        .iter()
        .map(|disk| {
            VolumeDescriptor::new(
                disk.mount_point().to_string_lossy(),
                disk.file_system().to_string_lossy(),
            )
        })
        .collect()
}

impl IndexerService {
    pub fn discover() -> Self {
        let mut service = Self::from_volume_descriptors(system_volume_descriptors());
        service.persist_settings = true;
        match settings::load_system_index_settings() {
            Ok(settings) => service.settings = normalize_index_settings(settings),
            Err(error) => {
                warn!(%error, "could not restore persisted index settings; indexing is disabled until the desktop resynchronizes settings");
                service.settings = fail_closed_index_settings();
            }
        }
        service.restore_cached_snapshots();
        service
    }

    fn from_volume_descriptors(volumes: impl IntoIterator<Item = VolumeDescriptor>) -> Self {
        let mut drives = volumes
            .into_iter()
            .filter(|volume| volume.file_system.eq_ignore_ascii_case("ntfs"))
            .map(|volume| IndexDriveStatus {
                maintenance: None,
                mount_point: volume.mount_point,
                file_system: "NTFS".into(),
                indexed_items: 0,
                journal_id: None,
                next_usn: None,
            })
            .collect::<Vec<_>>();
        drives.sort_by(|left, right| left.mount_point.cmp(&right.mount_point));
        Self {
            status: IndexStatus {
                phase: IndexPhase::VolumesReady,
                indexed_items: 0,
                drives,
                last_error: None,
            },
            build_errors: BTreeMap::new(),
            journal_errors: BTreeMap::new(),
            persistence_errors: BTreeMap::new(),
            settings_persistence_error: None,
            compaction_errors: BTreeMap::new(),
            compaction_retries: HashMap::new(),
            maintenance: BTreeMap::new(),
            active_generations: [None, None],
            snapshots: Arc::new(Vec::new()),
            settings: IndexSettings::default(),
            persist_settings: false,
            #[cfg(test)]
            search_observer: None,
            #[cfg(test)]
            compaction_source: None,
        }
    }

    pub fn rebuild_system(&mut self) {
        self.rebuild_with(mft::scan_volume_and_persist);
    }

    fn restore_cached_snapshots(&mut self) {
        let mut snapshots = Vec::with_capacity(self.status.drives.len());
        let mut missing = false;
        let settings = self.settings.clone();
        for drive in &mut self.status.drives {
            match mft::load_system_snapshot(&drive.mount_point) {
                Ok(Some(snapshot)) => {
                    drive.indexed_items = snapshot.visible_len() as u64;
                    drive.journal_id = snapshot.journal_id;
                    drive.next_usn = snapshot.next_usn;
                    snapshots.push(snapshot);
                }
                Ok(None) => missing |= index_settings_volume_enabled(&settings, &drive.mount_point),
                Err(error) => {
                    missing |= index_settings_volume_enabled(&settings, &drive.mount_point);
                    warn!(
                        mount_point = drive.mount_point,
                        %error,
                        "ignored invalid persisted MFT snapshot"
                    );
                }
            }
        }
        self.status.indexed_items = self
            .status
            .drives
            .iter()
            .map(|drive| drive.indexed_items)
            .sum();
        self.snapshots = Arc::new(snapshots);
        self.project_maintenance();
        if !missing && !self.status.drives.is_empty() {
            self.status.phase = IndexPhase::Ready;
            trim_working_set_after_snapshot_restore();
        }
    }

    fn rebuild_with(&mut self, scan: impl Fn(&str) -> Result<MftSnapshot>) {
        self.begin_snapshot_maintenance();
        self.apply_build(build_snapshots(self.status.drives.clone(), scan));
        self.cleanup_published_caches();
    }

    fn cleanup_published_caches(&self) {
        for snapshot in self.snapshots.iter() {
            mft::cleanup_published_snapshot(snapshot);
        }
    }

    fn apply_build(&mut self, outcome: BuildOutcome) {
        let mut snapshots = self.snapshots.as_ref().clone();
        for snapshot in outcome.snapshots {
            if let Some(current) = snapshots.iter_mut().find(|current| {
                current
                    .mount_point
                    .eq_ignore_ascii_case(&snapshot.mount_point)
            }) {
                *current = snapshot;
            } else {
                snapshots.push(snapshot);
            }
        }
        for built_drive in &outcome.status.drives {
            let replacement = snapshots.iter().find(|snapshot| {
                snapshot
                    .mount_point
                    .eq_ignore_ascii_case(&built_drive.mount_point)
                    && snapshot.next_usn == built_drive.next_usn
            });
            let Some(replacement) = replacement else {
                continue;
            };
            if let Some(current_drive) = self.status.drives.iter_mut().find(|drive| {
                drive
                    .mount_point
                    .eq_ignore_ascii_case(&built_drive.mount_point)
            }) {
                current_drive.indexed_items = replacement.visible_len() as u64;
                current_drive.journal_id = replacement.journal_id;
                current_drive.next_usn = replacement.next_usn;
            } else {
                self.status.drives.push(built_drive.clone());
            }
        }
        self.snapshots = Arc::new(snapshots);
        self.status.phase = if self.snapshots.is_empty() {
            IndexPhase::VolumesReady
        } else {
            IndexPhase::Ready
        };
        self.status.indexed_items = self
            .status
            .drives
            .iter()
            .map(|drive| drive.indexed_items)
            .sum();
        for mount_point in outcome.attempted_mount_points {
            let failure = outcome
                .errors
                .iter()
                .find(|(mount, _, _)| mount.eq_ignore_ascii_case(&mount_point));
            self.finish_snapshot_maintenance(
                &mount_point,
                failure.is_none(),
                failure.and_then(|(_, _, code)| *code),
            );
            let mount_key = normalized_mount_key(&mount_point);
            self.build_errors.remove(&mount_key);
            self.journal_errors.remove(&mount_key);
            self.compaction_errors.remove(&mount_key);
            self.compaction_retries.remove(&mount_key);
        }
        for (mount_point, error, _) in outcome.errors {
            self.build_errors
                .insert(normalized_mount_key(&mount_point), error);
        }
        self.refresh_last_error();
        self.project_maintenance();
    }

    fn rediscover_from_volume_descriptors(
        &mut self,
        volumes: impl IntoIterator<Item = VolumeDescriptor>,
    ) {
        let active_generations = self.active_generations;
        let previous_snapshots = Arc::clone(&self.snapshots);
        let mut discovered = Self::from_volume_descriptors(volumes);
        let retained_snapshots = previous_snapshots
            .iter()
            .filter(|snapshot| {
                discovered.status.drives.iter().any(|drive| {
                    drive
                        .mount_point
                        .eq_ignore_ascii_case(&snapshot.mount_point)
                })
            })
            .cloned()
            .collect::<Vec<_>>();
        for drive in &mut discovered.status.drives {
            if let Some(snapshot) = retained_snapshots.iter().find(|snapshot| {
                snapshot
                    .mount_point
                    .eq_ignore_ascii_case(&drive.mount_point)
            }) {
                drive.indexed_items = snapshot.visible_len() as u64;
                drive.journal_id = snapshot.journal_id;
                drive.next_usn = snapshot.next_usn;
            }
        }
        discovered.status.indexed_items = discovered
            .status
            .drives
            .iter()
            .map(|drive| drive.indexed_items)
            .sum();
        discovered.snapshots = Arc::new(retained_snapshots);
        discovered.active_generations = active_generations;
        discovered.settings = self.settings.clone();
        discovered.persist_settings = self.persist_settings;
        discovered.settings_persistence_error = self.settings_persistence_error.clone();
        discovered.persistence_errors = self
            .persistence_errors
            .iter()
            .filter(|(mount, _)| {
                discovered
                    .status
                    .drives
                    .iter()
                    .any(|drive| normalized_mount_key(&drive.mount_point) == **mount)
            })
            .map(|(mount, error)| (mount.clone(), error.clone()))
            .collect();
        discovered.build_errors = self
            .build_errors
            .iter()
            .filter(|(mount_point, _)| {
                discovered
                    .status
                    .drives
                    .iter()
                    .any(|drive| normalized_mount_key(&drive.mount_point) == **mount_point)
            })
            .map(|(mount_point, error)| (mount_point.clone(), error.clone()))
            .collect();
        discovered.journal_errors = self
            .journal_errors
            .iter()
            .filter(|(mount_point, _)| {
                discovered
                    .status
                    .drives
                    .iter()
                    .any(|drive| normalized_mount_key(&drive.mount_point) == **mount_point)
            })
            .map(|(mount_point, error)| (mount_point.clone(), error.clone()))
            .collect();
        discovered.compaction_errors = self
            .compaction_errors
            .iter()
            .filter(|(mount_point, _)| {
                discovered
                    .status
                    .drives
                    .iter()
                    .any(|drive| normalized_mount_key(&drive.mount_point) == **mount_point)
            })
            .map(|(mount_point, error)| (mount_point.clone(), error.clone()))
            .collect();
        discovered.compaction_retries = self
            .compaction_retries
            .iter()
            .filter(|(mount_point, _)| {
                discovered
                    .status
                    .drives
                    .iter()
                    .any(|drive| normalized_mount_key(&drive.mount_point) == **mount_point)
            })
            .map(|(mount_point, retry)| (mount_point.clone(), retry.clone()))
            .collect();
        discovered.maintenance = std::mem::take(&mut self.maintenance);
        discovered.project_maintenance();
        discovered.refresh_last_error();
        *self = discovered;
    }

    fn rediscover(&mut self) {
        self.rediscover_from_volume_descriptors(system_volume_descriptors());
    }

    fn record_build_failure(&mut self, mount_points: Vec<String>, message: String) {
        self.status.phase = if self.snapshots.is_empty() {
            IndexPhase::VolumesReady
        } else {
            IndexPhase::Ready
        };
        for mount_point in mount_points {
            self.finish_snapshot_maintenance(&mount_point, false, None);
            self.build_errors.insert(
                normalized_mount_key(&mount_point),
                format!("{mount_point}: MFT snapshot worker failed: {message}"),
            );
        }
        self.refresh_last_error();
        self.project_maintenance();
    }

    fn refresh_last_error(&mut self) {
        let mut errors = self.build_errors.values().cloned().collect::<Vec<_>>();
        errors.extend(self.journal_errors.values().cloned());
        errors.extend(self.compaction_errors.values().cloned());
        errors.extend(self.persistence_errors.values().cloned());
        errors.extend(self.settings_persistence_error.iter().cloned());
        self.status.last_error = (!errors.is_empty()).then(|| errors.join("; "));
    }

    fn build_drives(&self) -> Vec<IndexDriveStatus> {
        self.status
            .drives
            .iter()
            .filter(|drive| self.volume_is_enabled(&drive.mount_point))
            .cloned()
            .collect()
    }

    fn missing_build_drives(&self) -> Vec<IndexDriveStatus> {
        self.build_drives()
            .into_iter()
            .filter(|drive| {
                !self.snapshots.iter().any(|snapshot| {
                    snapshot
                        .mount_point
                        .eq_ignore_ascii_case(&drive.mount_point)
                })
            })
            .collect()
    }

    fn build_drives_for_mounts(&self, mount_points: &[String]) -> Vec<IndexDriveStatus> {
        self.build_drives()
            .into_iter()
            .filter(|drive| {
                mount_points
                    .iter()
                    .any(|mount_point| mount_point.eq_ignore_ascii_case(&drive.mount_point))
            })
            .collect()
    }

    fn snapshot_for_mount(&self, mount_point: &str) -> Option<MftSnapshot> {
        self.snapshots
            .iter()
            .find(|snapshot| snapshot.mount_point.eq_ignore_ascii_case(mount_point))
            .cloned()
    }

    fn enabled_volume_missing_snapshot(&self) -> bool {
        !self.missing_build_drives().is_empty()
    }

    fn apply_compaction(
        &mut self,
        mount_point: &str,
        journal_id: Option<u64>,
        next_usn: Option<i64>,
        compacted: MftSnapshot,
    ) -> bool {
        let mut snapshots = self.snapshots.as_ref().clone();
        let Some(current) = snapshots
            .iter_mut()
            .find(|snapshot| snapshot.mount_point.eq_ignore_ascii_case(mount_point))
        else {
            return false;
        };
        if current.journal_id != journal_id || current.next_usn != next_usn {
            return false;
        }
        *current = compacted;
        self.snapshots = Arc::new(snapshots);
        self.compaction_errors
            .remove(&normalized_mount_key(mount_point));
        self.compaction_retries
            .remove(&normalized_mount_key(mount_point));
        self.refresh_last_error();
        true
    }

    fn record_compaction_failure(&mut self, mount_point: &str, message: &str) {
        let mount_key = normalized_mount_key(mount_point);
        self.compaction_errors.insert(
            mount_key.clone(),
            format!("{mount_point} index compaction failed: {message}"),
        );
        let failures = self
            .compaction_retries
            .get(&mount_key)
            .map_or(1, |retry| retry.failures.saturating_add(1));
        self.compaction_retries.insert(
            mount_key,
            CompactionRetry {
                failures,
                retry_at: Instant::now() + compaction_retry_delay(failures),
            },
        );
        self.refresh_last_error();
    }

    fn clear_compaction_failure(&mut self, mount_point: &str) {
        let mount_key = normalized_mount_key(mount_point);
        self.compaction_errors.remove(&mount_key);
        self.compaction_retries.remove(&mount_key);
        self.refresh_last_error();
    }

    fn compaction_retry_at(&self, mount_point: &str) -> Option<Instant> {
        self.compaction_retries
            .get(&normalized_mount_key(mount_point))
            .map(|retry| retry.retry_at)
    }

    fn apply_settings(&mut self, settings: IndexSettings) {
        self.apply_settings_with_persistence(settings, &settings::persist_system_index_settings);
    }

    fn apply_settings_with_persistence(
        &mut self,
        settings: IndexSettings,
        persist: &impl Fn(&IndexSettings) -> Result<()>,
    ) {
        let settings = normalize_index_settings(settings);
        if self.settings == settings && self.settings_persistence_error.is_none() {
            return;
        }
        self.settings = settings;
        self.build_errors
            .retain(|mount_point, _| index_settings_volume_enabled(&self.settings, mount_point));
        self.journal_errors
            .retain(|mount_point, _| index_settings_volume_enabled(&self.settings, mount_point));
        self.compaction_errors
            .retain(|mount_point, _| index_settings_volume_enabled(&self.settings, mount_point));
        self.compaction_retries
            .retain(|mount_point, _| index_settings_volume_enabled(&self.settings, mount_point));
        if self.persist_settings {
            let correlation_id = Envelope::new(Message::Pong(Pong { sent_at_unix_ms: 0 })).id;
            let started = Instant::now();
            match persist(&self.settings) {
                Ok(()) => {
                    if self.settings_persistence_error.take().is_some() {
                        info!(event = "indexer.settings.persistence_recovered", %correlation_id,
                            elapsed_ms = started.elapsed().as_millis() as u64, "index settings persistence recovered");
                    }
                }
                Err(error) => {
                    let native_error_code = persistence_native_error(&error);
                    let message = format!(
                        "Index settings persistence failed (native code {native_error_code:?}); retry saving settings."
                    );
                    if self.settings_persistence_error.as_ref() != Some(&message) {
                        warn!(event = "indexer.settings.persistence_failed", %correlation_id, native_error_code,
                            elapsed_ms = started.elapsed().as_millis() as u64, "index settings persistence failed");
                    }
                    self.settings_persistence_error = Some(message);
                }
            }
        }
        self.refresh_last_error();
        self.cancel_unstarted_maintenance();
    }

    fn volume_is_enabled(&self, mount_point: &str) -> bool {
        index_settings_volume_enabled(&self.settings, mount_point)
    }

    fn record_journal_persistence(
        &mut self,
        mount_key: String,
        outcome: Result<()>,
        elapsed: Duration,
    ) {
        let correlation_id = Envelope::new(Message::Pong(Pong { sent_at_unix_ms: 0 })).id;
        match outcome {
            Ok(()) => {
                if self.persistence_errors.remove(&mount_key).is_some() {
                    info!(event = "indexer.journal.persistence_recovered", %correlation_id,
                        elapsed_ms = elapsed.as_millis() as u64, "incremental index persistence recovered");
                }
            }
            Err(error) => {
                let native_error_code = persistence_native_error(&error);
                let message = format!(
                    "{mount_key} index persistence failed (native code {native_error_code:?}); current snapshot remains searchable."
                );
                if self.persistence_errors.get(&mount_key) != Some(&message) {
                    warn!(event = "indexer.journal.persistence_failed", %correlation_id, native_error_code,
                        elapsed_ms = elapsed.as_millis() as u64, "incremental index persistence failed");
                }
                self.persistence_errors.insert(mount_key, message);
            }
        }
    }

    #[cfg(test)]
    fn poll_journals(&mut self, poll: &JournalPoller) -> JournalMaintenance {
        self.poll_journals_with_persistence(poll, &mft::persist_system_delta)
    }

    #[cfg(test)]
    fn poll_journals_with_persistence(
        &mut self,
        poll: &JournalPoller,
        persist: &impl Fn(&MftSnapshot) -> Result<()>,
    ) -> JournalMaintenance {
        if !self.has_pollable_snapshots() {
            return JournalMaintenance::NoChange;
        }
        let polls = poll_volumes(
            &self.snapshots,
            &self.settings,
            &self.unsaved_volumes(),
            poll,
            persist,
        );
        self.apply_journal_poll(polls)
    }

    fn has_pollable_snapshots(&self) -> bool {
        self.status.phase == IndexPhase::Ready && !self.snapshots.is_empty()
    }

    fn unsaved_volumes(&self) -> HashSet<String> {
        self.persistence_errors.keys().cloned().collect()
    }

    fn start_journal_poll(
        &self,
        poller: &Arc<JournalPoller>,
        events: &mpsc::SyncSender<RuntimeEvent>,
    ) -> Option<ActiveJournalPoll> {
        self.has_pollable_snapshots().then(|| {
            ActiveJournalPoll::spawn(
                Arc::clone(&self.snapshots),
                self.settings.clone(),
                self.unsaved_volumes(),
                Arc::clone(poller),
                events.clone(),
            )
        })
    }

    /// Publishes one settled poll as a single snapshot-list replacement. Settings and discovery
    /// may have changed while it was reading, so each volume is matched against current state.
    fn apply_journal_poll(&mut self, polls: Vec<VolumePoll>) -> JournalMaintenance {
        let mut snapshots = Arc::clone(&self.snapshots);
        let mut published = false;
        let mut content_changed = false;
        let mut rebuild_mounts = Vec::new();
        let previous_journal_errors = self.journal_errors.clone();
        let previous_persistence_errors = self.persistence_errors.clone();
        for VolumePoll {
            mount_point,
            result,
            persistence,
        } in polls
        {
            let Some(row) = snapshots
                .iter()
                .position(|snapshot| snapshot.mount_point.eq_ignore_ascii_case(&mount_point))
            else {
                continue;
            };
            let mount_key = normalized_mount_key(&mount_point);
            if let Some((outcome, elapsed)) = persistence {
                self.record_journal_persistence(mount_key.clone(), outcome, elapsed);
            }
            match result {
                Ok(usn::JournalPoll::NoChange) => {
                    self.journal_errors.remove(&mount_key);
                }
                Ok(usn::JournalPoll::CursorAdvanced(updated)) => {
                    Arc::make_mut(&mut snapshots)[row] = updated;
                    self.journal_errors.remove(&mount_key);
                    self.compaction_errors.remove(&mount_key);
                    self.compaction_retries.remove(&mount_key);
                    published = true;
                }
                Ok(usn::JournalPoll::Updated(updated)) => {
                    Arc::make_mut(&mut snapshots)[row] = updated;
                    self.journal_errors.remove(&mount_key);
                    self.compaction_errors.remove(&mount_key);
                    self.compaction_retries.remove(&mount_key);
                    published = true;
                    content_changed = true;
                }
                Ok(usn::JournalPoll::RebuildRequired(reason)) => {
                    let drives = self.build_drives_for_mounts(std::slice::from_ref(&mount_point));
                    self.queue_snapshot_maintenance(
                        &drives,
                        reason.reason,
                        reason.native_error_code,
                    );
                    rebuild_mounts.push(mount_point);
                    self.journal_errors.remove(&mount_key);
                }
                Err(error) => {
                    if self.volume_is_enabled(&mount_point) {
                        self.journal_errors.insert(
                            mount_key,
                            format!("{mount_point} USN polling failed: {error}"),
                        );
                    }
                }
            }
        }
        if published {
            for drive in &mut self.status.drives {
                if let Some(snapshot) = snapshots.iter().find(|snapshot| {
                    snapshot
                        .mount_point
                        .eq_ignore_ascii_case(&drive.mount_point)
                }) {
                    drive.indexed_items = snapshot.visible_len() as u64;
                    drive.journal_id = snapshot.journal_id;
                    drive.next_usn = snapshot.next_usn;
                }
            }
            self.status.indexed_items = self
                .status
                .drives
                .iter()
                .map(|drive| drive.indexed_items)
                .sum();
            self.snapshots = snapshots;
        }
        let compaction_mounts = self
            .snapshots
            .iter()
            .filter(|snapshot| {
                self.volume_is_enabled(&snapshot.mount_point)
                    && usn::overlay_requires_compaction(snapshot)
                    && !rebuild_mounts
                        .iter()
                        .any(|mount_point| mount_point.eq_ignore_ascii_case(&snapshot.mount_point))
            })
            .map(|snapshot| snapshot.mount_point.clone())
            .collect();
        let error_changed = self.journal_errors != previous_journal_errors
            || self.persistence_errors != previous_persistence_errors;
        self.refresh_last_error();
        if !rebuild_mounts.is_empty() {
            return JournalMaintenance::RebuildRequired {
                mount_points: rebuild_mounts,
                compaction_mount_points: compaction_mounts,
            };
        }
        if !compaction_mounts.is_empty() {
            JournalMaintenance::CompactionRequired {
                mount_points: compaction_mounts,
            }
        } else if content_changed {
            JournalMaintenance::Updated
        } else if error_changed {
            JournalMaintenance::StatusChanged
        } else if published {
            JournalMaintenance::CursorAdvanced
        } else {
            JournalMaintenance::NoChange
        }
    }

    pub fn status(&self) -> &IndexStatus {
        &self.status
    }

    fn begin_client_session(&mut self) {
        self.active_generations = [None, None];
    }

    pub fn handle(&mut self, request: Envelope) -> Vec<Envelope> {
        match &request.message {
            Message::Hello(hello) => vec![
                Envelope::reply_to(
                    &request,
                    Message::HelloAck(HelloAck {
                        server_name: "nxtools_indexer".into(),
                        server_version: env!("CARGO_PKG_VERSION").into(),
                        accepted_capabilities: hello
                            .capabilities
                            .iter()
                            .filter(|capability| {
                                matches!(capability.as_str(), "index_status" | "file_search")
                            })
                            .cloned()
                            .collect(),
                    }),
                ),
                Envelope::new(Message::IndexerEvent(IndexerEvent::Status(
                    self.status.clone(),
                ))),
            ],
            Message::IndexerCommand(IndexerCommand::Search(search)) => {
                if !self.accept_search_generation(search.generation) {
                    return Vec::new();
                }
                let started = Instant::now();
                let items = self.search_snapshot(search);
                vec![Envelope::reply_to(
                    &request,
                    Message::IndexerEvent(IndexerEvent::SearchBatch(IndexSearchBatch {
                        generation: search.generation,
                        items,
                        complete: true,
                        elapsed_us: started.elapsed().as_micros() as u64,
                    })),
                )]
            }
            Message::IndexerCommand(IndexerCommand::CancelSearch(_)) => Vec::new(),
            Message::IndexerCommand(IndexerCommand::UpdateSettings(settings)) => {
                self.apply_settings(settings.clone());
                vec![Envelope::reply_to(
                    &request,
                    Message::IndexerEvent(IndexerEvent::Status(self.status.clone())),
                )]
            }
            Message::IndexerCommand(
                IndexerCommand::RefreshVolumes | IndexerCommand::RebuildIndex,
            ) => vec![Envelope::reply_to(
                &request,
                Message::IndexerEvent(IndexerEvent::Status(self.status.clone())),
            )],
            Message::IndexerCommand(IndexerCommand::EnsureElevatedDirectoryHelper(_)) => {
                vec![Envelope::reply_to(
                    &request,
                    Message::Error(ProtocolFault {
                        code: "elevated_helper_requires_service".into(),
                        message:
                            "the elevated directory helper is available only from the Windows service"
                                .into(),
                    }),
                )]
            }
            Message::Ping(ping) => vec![Envelope::reply_to(
                &request,
                Message::Pong(Pong {
                    sent_at_unix_ms: ping.sent_at_unix_ms,
                }),
            )],
            Message::HelloAck(_)
            | Message::Pong(_)
            | Message::PlatformEvent(_)
            | Message::PlatformCommand(_)
            | Message::PlatformCommandResult(_)
            | Message::IndexerEvent(_)
            | Message::DesktopArchiveIntent(_)
            | Message::DesktopArchiveReceipt(_)
            | Message::DesktopMarkdownIntent(_)
            | Message::DesktopMarkdownReceipt(_)
            | Message::Error(_) => vec![Envelope::reply_to(
                &request,
                Message::Error(ProtocolFault {
                    code: "invalid_indexer_message".into(),
                    message: "message type is not accepted by the indexer service".into(),
                }),
            )],
        }
    }

    fn accept_search_generation(&mut self, generation: u64) -> bool {
        let channel = generation_channel(generation);
        if self.active_generations[channel].is_some_and(|active| generation < active) {
            return false;
        }
        self.active_generations[channel] = Some(generation);
        true
    }

    fn search_snapshot(&self, request: &IndexSearchRequest) -> Vec<IndexSearchItem> {
        self.search_snapshot_while(request, || true)
            .unwrap_or_default()
    }

    fn search_snapshot_while(
        &self,
        request: &IndexSearchRequest,
        is_current: impl Fn() -> bool + Sync,
    ) -> Option<Vec<IndexSearchItem>> {
        search_snapshots_while(&self.snapshots, &self.settings, request, is_current)
    }
}

fn recent_modified_query(request: &IndexSearchRequest) -> Option<&str> {
    let query = request.query.trim();
    (request.context.recent_modified
        && query
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("recent:")))
    .then(|| query[7..].trim())
}

fn search_snapshots_while(
    snapshots: &[MftSnapshot],
    settings: &IndexSettings,
    request: &IndexSearchRequest,
    is_current: impl Fn() -> bool + Sync,
) -> Option<Vec<IndexSearchItem>> {
    if let Some(filter) = recent_modified_query(request) {
        let mut recent_request = request.clone();
        recent_request.query = filter.to_owned();
        return recent::search_recent_modified(
            snapshots,
            settings,
            &recent_request,
            nxtools_ipc::unix_time_ms(),
            &is_current,
        )
        .ok()
        .flatten();
    }
    let normal = search_snapshots_query_while(
        snapshots,
        settings,
        request,
        &FileQuery::parse(&request.query),
        &is_current,
    )?;
    if !normal.is_empty() || request.limit == 0 || !request.context.allow_homophone_fallback {
        return Some(normal);
    }
    let mut matches = Vec::new();
    for variant in FileQuery::parse(&request.query).homophone_variants() {
        if !is_current() {
            return None;
        }
        matches.extend(search_snapshots_query_while(
            snapshots,
            settings,
            request,
            &variant,
            &is_current,
        )?);
    }
    matches.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.path.cmp(&right.path))
    });
    let mut seen = std::collections::HashSet::new();
    matches.retain(|item| seen.insert(item.path.to_lowercase()));
    matches.truncate(request.limit.min(MAX_SEARCH_RESULTS));
    is_current().then_some(matches)
}

// Match once while retaining independent file/directory headroom. The desktop owns
// cross-kind ranking and completion-owned publication; framed batches remain bounded.
fn search_launcher_snapshots_while(
    snapshots: &[MftSnapshot],
    settings: &IndexSettings,
    request: &IndexSearchRequest,
    is_current: &(impl Fn() -> bool + Sync),
    mut publish: impl FnMut(Vec<IndexSearchItem>, bool) -> bool,
) -> bool {
    let query = FileQuery::parse(&request.query);
    let Some(items) =
        search_snapshots_query_while(snapshots, settings, request, &query, is_current)
    else {
        return false;
    };
    let (file_items, directory_items): (Vec<_>, Vec<_>) =
        items.into_iter().partition(|item| !item.is_directory);
    let files_found = !file_items.is_empty();
    if files_found {
        for batch in file_items.chunks(SEARCH_BATCH_SIZE) {
            if !is_current() || !publish(batch.to_vec(), false) {
                return false;
            }
        }
    }
    if !is_current() {
        return false;
    }
    if !files_found && directory_items.is_empty() && request.context.allow_homophone_fallback {
        let mut matches = Vec::new();
        for variant in query.homophone_variants() {
            if !is_current() {
                return false;
            }
            let Some(found) =
                search_snapshots_query_while(snapshots, settings, request, &variant, is_current)
            else {
                return false;
            };
            matches.extend(found);
        }
        matches.sort_by(|left, right| {
            right
                .score
                .cmp(&left.score)
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| left.path.cmp(&right.path))
        });
        let mut seen = HashSet::new();
        matches.retain(|item| seen.insert(item.path.to_lowercase()));
        matches.truncate(request.limit.min(MAX_SEARCH_RESULTS));
        let batches = partition_search_batches(request.generation, matches, 0);
        return batches
            .into_iter()
            .all(|batch| is_current() && publish(batch.items, batch.complete));
    }
    if directory_items.is_empty() {
        return is_current() && publish(Vec::new(), true);
    }
    let count = directory_items.len().div_ceil(SEARCH_BATCH_SIZE);
    let mut chunks = directory_items.into_iter();
    (0..count).all(|index| {
        is_current()
            && publish(
                chunks.by_ref().take(SEARCH_BATCH_SIZE).collect(),
                index + 1 == count,
            )
    })
}

fn search_snapshots_query_while(
    snapshots: &[MftSnapshot],
    settings: &IndexSettings,
    request: &IndexSearchRequest,
    query: &FileQuery,
    is_current: impl Fn() -> bool + Sync,
) -> Option<Vec<IndexSearchItem>> {
    if request.limit == 0 {
        return Some(Vec::new());
    }
    if request.query.trim().is_empty() {
        return Some(Vec::new());
    }
    let directory = request
        .context
        .directory
        .as_deref()
        .map(|path| path.to_lowercase());
    let result_limit = request.limit.min(MAX_SEARCH_RESULTS);
    if query.is_name_only() && directory.is_none() {
        return search_name_only_snapshots_while(
            snapshots,
            settings,
            request,
            query,
            result_limit,
            &is_current,
        );
    }
    search_full_path_snapshots_while(
        snapshots,
        settings,
        request,
        query,
        directory.as_deref(),
        result_limit,
        &is_current,
    )
}

fn search_full_path_snapshots_while(
    snapshots: &[MftSnapshot],
    settings: &IndexSettings,
    request: &IndexSearchRequest,
    query: &FileQuery,
    directory: Option<&str>,
    result_limit: usize,
    is_current: &(impl Fn() -> bool + Sync),
) -> Option<Vec<IndexSearchItem>> {
    let retain_kinds_apart = request.context.retain_kinds_apart
        && request.context.include_files
        && request.context.include_directories;
    let cancelled = AtomicBool::new(false);
    let mut matches = snapshots
        .par_iter()
        .filter(|snapshot| index_settings_volume_enabled(settings, &snapshot.mount_point))
        .flat_map(|snapshot| {
            (0..snapshot.base_len())
                .into_par_iter()
                .with_min_len(8_192)
                .fold(
                    || {
                        Vec::with_capacity(result_limit.saturating_mul(if retain_kinds_apart {
                            4
                        } else {
                            2
                        }))
                    },
                    |mut local, index| {
                        if cancelled.load(Ordering::Acquire) {
                            return local;
                        }
                        if !is_current() {
                            cancelled.store(true, Ordering::Release);
                            return local;
                        }
                        // Fixed-width fields reject rows before the cold path column is read.
                        let Some(fields) = snapshot.base_record_fields(index) else {
                            return local;
                        };
                        if !request_includes_kind(request, fields.is_directory)
                            || fields.identity.is_some_and(|identity| {
                                snapshot.overlay.deleted.contains(&identity.file_reference)
                                    || snapshot
                                        .overlay
                                        .replacements
                                        .contains_key(&identity.file_reference)
                            })
                            || (query.has_structured_filters()
                                && snapshot.base_name(index).is_none_or(|name| {
                                    !query.matches_metadata(
                                        name,
                                        fields.is_directory,
                                        fields.size_bytes,
                                        fields.modified_at_unix_ms,
                                    )
                                }))
                        {
                            return local;
                        }
                        let Some(entry) = snapshot.base_entry(index) else {
                            return local;
                        };
                        if let Some(item) =
                            match_search_candidate(entry, settings, request, query, directory)
                        {
                            local.push(item);
                            prune_search_candidates(&mut local, result_limit, retain_kinds_apart);
                        }
                        local
                    },
                )
        })
        .reduce(Vec::new, |mut left, right| {
            left.extend(right);
            prune_search_candidates(&mut left, result_limit, retain_kinds_apart);
            left
        });
    for snapshot in snapshots {
        if !index_settings_volume_enabled(settings, &snapshot.mount_point) {
            continue;
        }
        for entry in snapshot.overlay.replacements.values() {
            if !is_current() {
                cancelled.store(true, Ordering::Release);
                break;
            }
            if let Some(item) =
                match_search_candidate(entry.as_ref().as_ref(), settings, request, query, directory)
            {
                matches.push(item);
                prune_search_candidates(&mut matches, result_limit, retain_kinds_apart);
            }
        }
    }
    if cancelled.load(Ordering::Acquire) || !is_current() {
        return None;
    }
    sort_search_candidates(&mut matches);
    truncate_search_candidates(&mut matches, result_limit, retain_kinds_apart);
    Some(
        matches
            .into_iter()
            .map(SearchCandidate::into_item)
            .collect(),
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct NameSearchCandidate {
    snapshot_index: usize,
    row_index: usize,
    score: i64,
}

thread_local! {
    static NAME_SEARCH_BUFFER_POOL: RefCell<Vec<Vec<NameSearchCandidate>>> =
        const { RefCell::new(Vec::new()) };
}

fn rent_name_search_buffer(minimum_capacity: usize) -> Vec<NameSearchCandidate> {
    NAME_SEARCH_BUFFER_POOL.with(|pool| {
        let mut buffer = pool.borrow_mut().pop().unwrap_or_default();
        buffer.clear();
        if buffer.capacity() < minimum_capacity {
            buffer.reserve(minimum_capacity - buffer.capacity());
        }
        buffer
    })
}

fn recycle_name_search_buffer(mut buffer: Vec<NameSearchCandidate>) {
    buffer.clear();
    if buffer.capacity() > NAME_SEARCH_POOL_MAX_CAPACITY {
        return;
    }
    NAME_SEARCH_BUFFER_POOL.with(|pool| {
        let mut pool = pool.borrow_mut();
        if pool.len() < NAME_SEARCH_POOL_BUFFERS_PER_THREAD {
            pool.push(buffer);
        }
    });
}

fn sort_name_search_candidates(matches: &mut [NameSearchCandidate]) {
    matches.sort_unstable_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.snapshot_index.cmp(&right.snapshot_index))
            .then_with(|| left.row_index.cmp(&right.row_index))
    });
}

fn prune_name_search_candidates(matches: &mut Vec<NameSearchCandidate>, limit: usize) {
    if matches.len() >= limit.saturating_mul(2) {
        sort_name_search_candidates(matches);
        matches.truncate(limit);
    }
}

fn search_name_only_snapshots_while(
    snapshots: &[MftSnapshot],
    settings: &IndexSettings,
    request: &IndexSearchRequest,
    query: &FileQuery,
    result_limit: usize,
    is_current: &(impl Fn() -> bool + Sync),
) -> Option<Vec<IndexSearchItem>> {
    search_name_only_with_data(
        snapshots,
        settings,
        request,
        query,
        result_limit,
        is_current,
        true,
    )
}

#[cfg(test)]
fn legacy_search_name_only_snapshots_while(
    snapshots: &[MftSnapshot],
    settings: &IndexSettings,
    request: &IndexSearchRequest,
    query: &FileQuery,
    result_limit: usize,
    is_current: &(impl Fn() -> bool + Sync),
) -> Option<Vec<IndexSearchItem>> {
    search_name_only_with_data(
        snapshots,
        settings,
        request,
        query,
        result_limit,
        is_current,
        false,
    )
}

fn search_name_only_with_data(
    snapshots: &[MftSnapshot],
    settings: &IndexSettings,
    request: &IndexSearchRequest,
    query: &FileQuery,
    result_limit: usize,
    is_current: &(impl Fn() -> bool + Sync),
    use_auxiliary: bool,
) -> Option<Vec<IndexSearchItem>> {
    let retain_kinds_apart = request.context.retain_kinds_apart
        && request.context.include_files
        && request.context.include_directories;
    let preferred_dir =
        normalized_preferred_directory(request.context.preferred_directory.as_deref());
    let cancelled = AtomicBool::new(false);
    let dropped_candidates = AtomicBool::new(false);
    let candidate_limit = result_limit
        .saturating_mul(NAME_SEARCH_MATERIALIZATION_HEADROOM)
        .max(result_limit);
    let initial_capacity = candidate_limit.min(128);
    let mut name_matches = snapshots
        .par_iter()
        .enumerate()
        .filter(|(_, snapshot)| index_settings_volume_enabled(settings, &snapshot.mount_point))
        .flat_map(|(snapshot_index, snapshot)| {
            let cancelled = &cancelled;
            let dropped_candidates = &dropped_candidates;
            let track_dropped = preferred_dir.is_some();
            let data = snapshot.search_data.as_deref().filter(|_| use_auxiliary);
            let narrowed = data.and_then(|data| data.candidates(query));
            let count = narrowed.as_ref().map_or_else(
                || data.map_or(snapshot.base_len(), |data| data.groups.len()),
                Vec::len,
            );
            // Group positions represent multiple rows. Keep approximately the old
            // row workload per Rayon leaf rather than serializing duplicate-heavy scans.
            let minimum_chunk = data.map_or(8_192, |data| {
                8_192_usize
                    .saturating_mul(data.groups.len())
                    .checked_div(snapshot.base_len())
                    .unwrap_or(8_192)
                    .max(1)
            });
            (0..count)
                .into_par_iter()
                .with_min_len(minimum_chunk)
                .fold(
                    || (rent_name_search_buffer(initial_capacity), None),
                    move |(mut local, mut cutoff), position| {
                        if cancelled.load(Ordering::Acquire) {
                            return (local, cutoff);
                        }
                        if !is_current() {
                            cancelled.store(true, Ordering::Release);
                            return (local, cutoff);
                        }
                        let group = data.map(|data| {
                            &data.groups[narrowed
                                .as_ref()
                                .map_or(position, |candidates| candidates[position])]
                        });
                        let row_index = group.map_or(position, |group| group.representative);
                        let Some(name_mask) = snapshot.base_name_mask(row_index) else {
                            return (local, cutoff);
                        };
                        if !query.name_mask_may_match(name_mask) {
                            return (local, cutoff);
                        }
                        let Some(name) = snapshot.base_name(row_index) else {
                            return (local, cutoff);
                        };
                        let Some(score) = query.score_name(name) else {
                            return (local, cutoff);
                        };
                        if let Some(group) = group {
                            if track_dropped && group.rows.len() > candidate_limit {
                                dropped_candidates.store(true, Ordering::Release);
                            }
                            // Same-score rows are ascending. Beyond this group's first
                            // headroom rows none can enter the unchanged row top-N.
                            for row in group.rows.iter().take(candidate_limit) {
                                if !is_current() {
                                    cancelled.store(true, Ordering::Release);
                                    return (local, cutoff);
                                }
                                let candidate = NameSearchCandidate {
                                    snapshot_index,
                                    row_index: *row as usize,
                                    score,
                                };
                                if cutoff.is_some_and(|worst: NameSearchCandidate| {
                                    candidate.score < worst.score
                                        || (candidate.score == worst.score
                                            && (candidate.snapshot_index, candidate.row_index)
                                                >= (worst.snapshot_index, worst.row_index))
                                }) {
                                    // The retained headroom already proves this and every
                                    // later row in this group cannot survive. No cold filters.
                                    if track_dropped {
                                        dropped_candidates.store(true, Ordering::Release);
                                    }
                                    break;
                                }
                                local.push(candidate);
                                if local.len() >= candidate_limit.saturating_mul(2) {
                                    if track_dropped {
                                        dropped_candidates.store(true, Ordering::Release);
                                    }
                                    prune_name_search_candidates(&mut local, candidate_limit);
                                    cutoff = local.last().copied();
                                }
                            }
                        } else {
                            local.push(NameSearchCandidate {
                                snapshot_index,
                                row_index,
                                score,
                            });
                            if track_dropped && local.len() >= candidate_limit.saturating_mul(2) {
                                dropped_candidates.store(true, Ordering::Release);
                            }
                            prune_name_search_candidates(&mut local, candidate_limit);
                        }
                        (local, cutoff)
                    },
                )
                .map(|(local, _)| local)
        })
        .reduce(
            || rent_name_search_buffer(initial_capacity),
            |mut left, mut right| {
                left.append(&mut right);
                recycle_name_search_buffer(right);
                if preferred_dir.is_some() && left.len() >= candidate_limit.saturating_mul(2) {
                    dropped_candidates.store(true, Ordering::Release);
                }
                prune_name_search_candidates(&mut left, candidate_limit);
                left
            },
        );

    if cancelled.load(Ordering::Acquire) || !is_current() {
        recycle_name_search_buffer(name_matches);
        return None;
    }
    let candidates_dropped = preferred_dir.is_some()
        && (dropped_candidates.load(Ordering::Acquire) || name_matches.len() > candidate_limit);
    sort_name_search_candidates(&mut name_matches);
    name_matches.truncate(candidate_limit);
    let name_candidates_truncated = name_matches.len() == candidate_limit;

    let preferred_matches = match (preferred_dir.as_deref(), candidates_dropped) {
        (Some(preferred_directory), true) => {
            let Some(found) = collect_preferred_directory_candidates(
                snapshots,
                settings,
                request,
                query,
                preferred_directory,
                result_limit,
                retain_kinds_apart,
                is_current,
                use_auxiliary,
            ) else {
                recycle_name_search_buffer(name_matches);
                return None;
            };
            Some(found)
        }
        _ => None,
    };

    // Full paths live in the cold snapshot section. Materialize them only after the
    // hot name scan has reduced millions of rows to a small, ranked candidate set.
    let mut matches = Vec::with_capacity(result_limit.saturating_mul(2));
    for candidate in &name_matches {
        if !is_current() {
            cancelled.store(true, Ordering::Release);
            break;
        }
        let snapshot = &snapshots[candidate.snapshot_index];
        let Some(entry) = snapshot.base_entry(candidate.row_index) else {
            continue;
        };
        if preferred_matches.is_some()
            && preferred_dir
                .as_deref()
                .is_some_and(|dir| entry_is_in_preferred_directory(entry.path, dir))
        {
            continue;
        }
        if entry.identity.is_some_and(|identity| {
            snapshot.overlay.deleted.contains(&identity.file_reference)
                || snapshot
                    .overlay
                    .replacements
                    .contains_key(&identity.file_reference)
        }) {
            continue;
        }
        if let Some(item) = match_search_candidate_with_score(
            entry,
            settings,
            request,
            query,
            None,
            candidate.score,
        ) {
            matches.push(item);
        }
    }
    recycle_name_search_buffer(name_matches);
    if let Some(preferred_matches) = preferred_matches {
        matches.extend(preferred_matches);
    }

    for snapshot in snapshots {
        if !index_settings_volume_enabled(settings, &snapshot.mount_point) {
            continue;
        }
        for entry in snapshot.overlay.replacements.values() {
            if !is_current() {
                cancelled.store(true, Ordering::Release);
                break;
            }
            if let Some(item) =
                match_search_candidate(entry.as_ref().as_ref(), settings, request, query, None)
            {
                matches.push(item);
                prune_search_candidates(&mut matches, result_limit, retain_kinds_apart);
            }
        }
    }
    if cancelled.load(Ordering::Acquire) || !is_current() {
        return None;
    }
    if name_candidates_truncated && !retain_kinds_apart && matches.len() < result_limit {
        // Filtering requires cold path/type metadata. If the fast hot-name window was
        // exhausted before it produced a full page, fall back to the complete scan so
        // exclusions, requested kinds, and overlay tombstones cannot silently underfill.
        return search_full_path_snapshots_while(
            snapshots,
            settings,
            request,
            query,
            None,
            result_limit,
            is_current,
        );
    }
    sort_search_candidates(&mut matches);
    truncate_search_candidates(&mut matches, result_limit, retain_kinds_apart);
    let mut items = matches
        .into_iter()
        .map(SearchCandidate::into_item)
        .collect::<Vec<_>>();
    if name_candidates_truncated && retain_kinds_apart {
        let missing_files = items.iter().filter(|item| !item.is_directory).count() < result_limit;
        let missing_directories =
            items.iter().filter(|item| item.is_directory).count() < result_limit;
        if missing_files || missing_directories {
            let mut recovery = request.clone();
            recovery.context.include_files = missing_files;
            recovery.context.include_directories = missing_directories;
            let recovered = search_full_path_snapshots_while(
                snapshots,
                settings,
                &recovery,
                query,
                None,
                result_limit,
                is_current,
            )?;
            items.retain(|item| {
                if item.is_directory {
                    !missing_directories
                } else {
                    !missing_files
                }
            });
            items.extend(recovered);
            items.sort_by(|left, right| {
                right
                    .score
                    .cmp(&left.score)
                    .then_with(|| left.path.cmp(&right.path))
            });
        }
    }
    Some(items)
}

#[allow(clippy::too_many_arguments)]
fn collect_preferred_directory_candidates<'a>(
    snapshots: &'a [MftSnapshot],
    settings: &IndexSettings,
    request: &IndexSearchRequest,
    query: &FileQuery,
    preferred_directory: &str,
    result_limit: usize,
    retain_kinds_apart: bool,
    is_current: &(impl Fn() -> bool + Sync),
    use_auxiliary: bool,
) -> Option<Vec<SearchCandidate<'a>>> {
    let mut preferred_matches =
        Vec::with_capacity(result_limit.saturating_mul(if retain_kinds_apart { 4 } else { 2 }));
    for snapshot in snapshots {
        if !is_current() {
            return None;
        }
        if !index_settings_volume_enabled(settings, &snapshot.mount_point)
            || !snapshot_matches_preferred_directory(&snapshot.mount_point, preferred_directory)
        {
            continue;
        }
        let parent_refs = resolve_preferred_directory_references(
            snapshot,
            preferred_directory,
            use_auxiliary,
            is_current,
        )?;
        if !parent_refs.is_empty() {
            let mut visited_rows = HashSet::new();
            for parent_ref in parent_refs {
                for row_index in snapshot.base_child_rows(parent_ref) {
                    if !is_current() {
                        return None;
                    }
                    if !visited_rows.insert(row_index) {
                        continue;
                    }
                    let Some(name_mask) = snapshot.base_name_mask(row_index) else {
                        continue;
                    };
                    if !query.name_mask_may_match(name_mask) {
                        continue;
                    }
                    let Some(name) = snapshot.base_name(row_index) else {
                        continue;
                    };
                    let Some(score) = query.score_name(name) else {
                        continue;
                    };
                    let Some(entry) = snapshot.base_entry(row_index) else {
                        continue;
                    };
                    if !entry_is_in_preferred_directory(entry.path, preferred_directory) {
                        continue;
                    }
                    if entry.identity.is_some_and(|identity| {
                        snapshot.overlay.deleted.contains(&identity.file_reference)
                            || snapshot
                                .overlay
                                .replacements
                                .contains_key(&identity.file_reference)
                    }) {
                        continue;
                    }
                    if let Some(item) = match_search_candidate_with_score(
                        entry, settings, request, query, None, score,
                    ) {
                        preferred_matches.push(item);
                        prune_search_candidates(
                            &mut preferred_matches,
                            result_limit,
                            retain_kinds_apart,
                        );
                    }
                }
            }
            continue;
        }
        // Only fall back to scanning this single matching volume for synthetic Owned test snapshots
        // constructed without MftIdentity records. Mapped production volumes always carry identities.
        if !snapshot.is_owned_without_identities() {
            continue;
        }
        for row_index in 0..snapshot.base_len() {
            if !is_current() {
                return None;
            }
            let Some(name_mask) = snapshot.base_name_mask(row_index) else {
                continue;
            };
            if !query.name_mask_may_match(name_mask) {
                continue;
            }
            let Some(name) = snapshot.base_name(row_index) else {
                continue;
            };
            let Some(score) = query.score_name(name) else {
                continue;
            };
            let Some(entry) = snapshot.base_entry(row_index) else {
                continue;
            };
            if !entry_is_in_preferred_directory(entry.path, preferred_directory) {
                continue;
            }
            if let Some(item) =
                match_search_candidate_with_score(entry, settings, request, query, None, score)
            {
                preferred_matches.push(item);
                prune_search_candidates(&mut preferred_matches, result_limit, retain_kinds_apart);
            }
        }
    }
    if !is_current() {
        return None;
    }
    sort_search_candidates(&mut preferred_matches);
    truncate_search_candidates(&mut preferred_matches, result_limit, retain_kinds_apart);
    Some(preferred_matches)
}

fn snapshot_matches_preferred_directory(mount_point: &str, preferred_directory: &str) -> bool {
    let Some(mount) = normalized_preferred_directory(Some(mount_point)) else {
        return false;
    };
    preferred_directory == mount
        || (preferred_directory.len() > mount.len()
            && preferred_directory.starts_with(mount.as_str())
            && preferred_directory.as_bytes().get(mount.len()) == Some(&b'\\'))
}

fn resolve_preferred_directory_references(
    snapshot: &MftSnapshot,
    preferred_directory: &str,
    use_auxiliary: bool,
    is_current: &(impl Fn() -> bool + Sync),
) -> Option<Vec<u64>> {
    let mut refs = Vec::new();
    let Some(mount) = normalized_preferred_directory(Some(&snapshot.mount_point)) else {
        return Some(refs);
    };
    if preferred_directory == mount {
        const NTFS_ROOT_DEFAULT_REF: u64 = (5_u64 << 48) | 5;
        for candidate in [NTFS_ROOT_DEFAULT_REF, 5_u64] {
            if !snapshot.base_child_rows(candidate).is_empty() {
                refs.push(candidate);
            }
        }
        return Some(refs);
    }
    let Some((_, dir_name)) = preferred_directory.rsplit_once('\\') else {
        return Some(refs);
    };
    for entry in snapshot.overlay.replacements.values() {
        if !is_current() {
            return None;
        }
        if entry.is_directory
            && let Some(identity) = entry.identity
            && normalized_preferred_directory(Some(&entry.path)).as_deref()
                == Some(preferred_directory)
            && !refs.contains(&identity.file_reference)
        {
            refs.push(identity.file_reference);
        }
    }
    let dir_name_lower = dir_name.to_lowercase();
    let data = snapshot.search_data.as_deref().filter(|_| use_auxiliary);
    if let Some(data) = data {
        for group in &data.groups {
            if !is_current() {
                return None;
            }
            let Some(rep_name) = snapshot.base_name(group.representative) else {
                continue;
            };
            if !name_equals_case_insensitive(rep_name, &dir_name_lower) {
                continue;
            }
            for &row in &group.rows {
                if !is_current() {
                    return None;
                }
                let Some(entry) = snapshot.base_entry(row as usize) else {
                    continue;
                };
                if entry.is_directory
                    && let Some(identity) = entry.identity
                    && normalized_preferred_directory(Some(entry.path)).as_deref()
                        == Some(preferred_directory)
                    && !refs.contains(&identity.file_reference)
                {
                    refs.push(identity.file_reference);
                }
            }
        }
    } else {
        for row in 0..snapshot.base_len() {
            if !is_current() {
                return None;
            }
            let Some(name) = snapshot.base_name(row) else {
                continue;
            };
            if !name_equals_case_insensitive(name, &dir_name_lower) {
                continue;
            }
            let Some(entry) = snapshot.base_entry(row) else {
                continue;
            };
            if entry.is_directory
                && let Some(identity) = entry.identity
                && normalized_preferred_directory(Some(entry.path)).as_deref()
                    == Some(preferred_directory)
                && !refs.contains(&identity.file_reference)
            {
                refs.push(identity.file_reference);
            }
        }
    }
    Some(refs)
}

fn name_equals_case_insensitive(name: &str, expected_lower: &str) -> bool {
    if name.is_ascii() && expected_lower.is_ascii() {
        name.eq_ignore_ascii_case(expected_lower)
    } else {
        name.to_lowercase() == expected_lower
    }
}

#[derive(Clone, Copy)]
struct SearchCandidate<'a> {
    entry: MftEntryRef<'a>,
    score: i64,
}

impl SearchCandidate<'_> {
    fn into_item(self) -> IndexSearchItem {
        IndexSearchItem {
            path: self.entry.path.to_owned(),
            name: self.entry.name.to_owned(),
            is_directory: self.entry.is_directory,
            size_bytes: self.entry.size_bytes,
            modified_at_unix_ms: self.entry.modified_at_unix_ms,
            score: self.score,
        }
    }
}

fn request_includes_kind(request: &IndexSearchRequest, is_directory: bool) -> bool {
    if is_directory {
        request.context.include_directories
    } else {
        request.context.include_files
    }
}

fn match_search_candidate<'a>(
    entry: MftEntryRef<'a>,
    settings: &IndexSettings,
    request: &IndexSearchRequest,
    query: &FileQuery,
    directory: Option<&str>,
) -> Option<SearchCandidate<'a>> {
    let score = query.score(entry.name, entry.path)?;
    match_search_candidate_with_score(entry, settings, request, query, directory, score)
}

fn match_search_candidate_with_score<'a>(
    entry: MftEntryRef<'a>,
    settings: &IndexSettings,
    request: &IndexSearchRequest,
    query: &FileQuery,
    directory: Option<&str>,
    score: i64,
) -> Option<SearchCandidate<'a>> {
    if !request_includes_kind(request, entry.is_directory)
        || !query.matches_metadata(
            entry.name,
            entry.is_directory,
            entry.size_bytes,
            entry.modified_at_unix_ms,
        )
        || !index_settings_include_path(settings, entry.path, query.bypasses_exclusions())
        || directory.is_some_and(|directory| !case_insensitive_starts_with(entry.path, directory))
    {
        return None;
    }
    Some(SearchCandidate {
        entry,
        score: score.saturating_add(preferred_directory_score(
            entry.path,
            request.context.preferred_directory.as_deref(),
        )),
    })
}

fn normalized_preferred_directory(preferred_directory: Option<&str>) -> Option<String> {
    let trimmed = preferred_directory?.trim().trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.replace('/', "\\").to_lowercase())
}

fn entry_is_in_preferred_directory(path: &str, preferred_directory_lower: &str) -> bool {
    let parent = path
        .trim_end_matches(['\\', '/'])
        .rsplit_once(['\\', '/'])
        .map(|(parent, _)| parent);
    parent.is_some_and(|parent| {
        if parent.is_ascii() && preferred_directory_lower.is_ascii() && !parent.contains('/') {
            parent.eq_ignore_ascii_case(preferred_directory_lower)
        } else {
            parent.replace('/', "\\").to_lowercase() == preferred_directory_lower
        }
    })
}

fn preferred_directory_score(path: &str, preferred_directory: Option<&str>) -> i64 {
    let Some(preferred_directory) = normalized_preferred_directory(preferred_directory) else {
        return 0;
    };
    if entry_is_in_preferred_directory(path, &preferred_directory) {
        PREFERRED_DIRECTORY_SCORE_BONUS
    } else {
        0
    }
}

fn normalize_index_settings(mut settings: IndexSettings) -> IndexSettings {
    settings.indexed_volumes = normalize_unique_paths(settings.indexed_volumes);
    settings.excluded_paths = normalize_unique_paths(settings.excluded_paths);
    settings
}

fn fail_closed_index_settings() -> IndexSettings {
    IndexSettings {
        indexed_volumes: vec![FAIL_CLOSED_INDEX_SCOPE.into()],
        excluded_paths: Vec::new(),
    }
}

fn normalized_mount_key(mount_point: &str) -> String {
    mount_point.trim_end_matches('\\').to_ascii_lowercase()
}

fn index_settings_volume_enabled(settings: &IndexSettings, mount_point: &str) -> bool {
    settings.indexed_volumes.is_empty()
        || settings
            .indexed_volumes
            .iter()
            .any(|volume| paths_equal(volume, mount_point))
}

fn normalize_unique_paths(paths: Vec<String>) -> Vec<String> {
    let mut normalized = Vec::<String>::new();
    for path in paths {
        let mut path = path.trim().trim_matches('"').replace('/', "\\");
        while path.len() > 3 && path.ends_with('\\') {
            path.pop();
        }
        if path.is_empty()
            || normalized
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&path))
        {
            continue;
        }
        normalized.push(path);
    }
    normalized
}

fn index_settings_include_path(
    settings: &IndexSettings,
    path: &str,
    bypass_exclusions: bool,
) -> bool {
    let volume_allowed = settings.indexed_volumes.is_empty()
        || settings
            .indexed_volumes
            .iter()
            .any(|volume| path_is_within(path, volume));
    volume_allowed
        && (bypass_exclusions
            || !settings
                .excluded_paths
                .iter()
                .any(|excluded| path_is_within(path, excluded)))
}

fn paths_equal(left: &str, right: &str) -> bool {
    left.trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(right.trim_end_matches(['\\', '/']))
}

fn path_is_within(path: &str, root: &str) -> bool {
    let path = normalized_path_separators(path);
    let root = normalized_path_separators(root);
    if paths_equal(path.as_ref(), root.as_ref()) {
        return true;
    }
    let root = root.trim_end_matches('\\');
    path.get(..root.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(root))
        && path.as_bytes().get(root.len()).copied() == Some(b'\\')
}

fn normalized_path_separators(path: &str) -> Cow<'_, str> {
    if path.contains('/') {
        Cow::Owned(path.replace('/', "\\"))
    } else {
        Cow::Borrowed(path)
    }
}

fn prune_search_candidates(
    matches: &mut Vec<SearchCandidate<'_>>,
    result_limit: usize,
    retain_kinds_apart: bool,
) {
    if matches.len() >= result_limit.saturating_mul(if retain_kinds_apart { 4 } else { 2 }) {
        sort_search_candidates(matches);
        truncate_search_candidates(matches, result_limit, retain_kinds_apart);
    }
}

fn truncate_search_candidates(
    matches: &mut Vec<SearchCandidate<'_>>,
    result_limit: usize,
    retain_kinds_apart: bool,
) {
    if !retain_kinds_apart {
        matches.truncate(result_limit);
        return;
    }
    let mut retained = [0; 2];
    matches.retain(|candidate| {
        let count = &mut retained[usize::from(candidate.entry.is_directory)];
        *count += 1;
        *count <= result_limit
    });
}

fn case_insensitive_starts_with(value: &str, lower_query: &str) -> bool {
    if lower_query.is_ascii() {
        value
            .as_bytes()
            .get(..lower_query.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(lower_query.as_bytes()))
    } else {
        value.to_lowercase().starts_with(lower_query)
    }
}

fn sort_search_candidates(matches: &mut [SearchCandidate<'_>]) {
    matches.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.entry.path.cmp(right.entry.path))
    });
}

fn build_snapshots(
    mut drives: Vec<IndexDriveStatus>,
    scan: impl Fn(&str) -> Result<MftSnapshot>,
) -> BuildOutcome {
    let mut snapshots = Vec::with_capacity(drives.len());
    let attempted_mount_points = drives
        .iter()
        .map(|drive| drive.mount_point.clone())
        .collect::<Vec<_>>();
    let mut errors = Vec::<(String, String, Option<i32>)>::new();
    for drive in &mut drives {
        drive.indexed_items = 0;
        drive.journal_id = None;
        drive.next_usn = None;
        match scan(&drive.mount_point) {
            Ok(snapshot) => {
                if !snapshot
                    .mount_point
                    .eq_ignore_ascii_case(&drive.mount_point)
                {
                    errors.push((
                        drive.mount_point.clone(),
                        format!(
                            "{}: snapshot was returned for {}",
                            drive.mount_point, snapshot.mount_point
                        ),
                        None,
                    ));
                    continue;
                }
                drive.indexed_items = snapshot.visible_len() as u64;
                drive.journal_id = snapshot.journal_id;
                drive.next_usn = snapshot.next_usn;
                snapshots.push(snapshot);
            }
            Err(error) => errors.push((
                drive.mount_point.clone(),
                format!("{}: {error}", drive.mount_point),
                persistence_native_error(&error),
            )),
        }
    }
    let indexed_items = drives.iter().map(|drive| drive.indexed_items).sum();
    BuildOutcome {
        snapshots,
        status: IndexStatus {
            phase: IndexPhase::Ready,
            indexed_items,
            drives,
            last_error: (!errors.is_empty()).then(|| {
                errors
                    .iter()
                    .map(|(_, error, _)| error.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            }),
        },
        attempted_mount_points,
        errors,
    }
}

pub fn serve<R, W>(reader: R, writer: W, service: IndexerService) -> Result<()>
where
    R: BufRead + Send + 'static,
    W: Write,
{
    let mut service = service;
    serve_session_with_sources(
        reader,
        writer,
        &mut service,
        Arc::new(mft::scan_volume_and_persist),
        Arc::new(usn::poll_snapshot),
        None,
    )
}

pub fn serve_session<R, W>(reader: R, writer: W, service: &mut IndexerService) -> Result<()>
where
    R: BufRead + Send + 'static,
    W: Write,
{
    serve_session_with_sources(
        reader,
        writer,
        service,
        Arc::new(mft::scan_volume_and_persist),
        Arc::new(usn::poll_snapshot),
        None,
    )
}

pub fn serve_session_with_command_handler<R, W>(
    reader: R,
    writer: W,
    service: &mut IndexerService,
    command_handler: Arc<ServiceCommandHandler>,
) -> Result<()>
where
    R: BufRead + Send + 'static,
    W: Write,
{
    serve_session_with_sources(
        reader,
        writer,
        service,
        Arc::new(mft::scan_volume_and_persist),
        Arc::new(usn::poll_snapshot),
        Some(command_handler),
    )
}

/// Standalone admitted-session composition with an already-read Hello.
pub fn serve_admitted_session<R, W>(
    reader: R,
    writer: W,
    service: &mut IndexerService,
    handshake: Envelope,
    command_handler: Arc<ServiceCommandHandler>,
) -> Result<()>
where
    R: BufRead + Send + 'static,
    W: Write,
{
    serve_session_with_sources_and_handshake(
        reader,
        writer,
        service,
        Arc::new(mft::scan_volume_and_persist),
        Arc::new(usn::poll_snapshot),
        Some(command_handler),
        Some(handshake),
    )
}

#[cfg(test)]
fn serve_with_scanner<R, W>(
    reader: R,
    writer: W,
    mut service: IndexerService,
    scanner: Arc<SnapshotScanner>,
) -> Result<()>
where
    R: BufRead + Send + 'static,
    W: Write,
{
    serve_session_with_scanner(reader, writer, &mut service, scanner)
}

#[cfg(test)]
fn serve_session_with_scanner<R, W>(
    reader: R,
    writer: W,
    service: &mut IndexerService,
    scanner: Arc<SnapshotScanner>,
) -> Result<()>
where
    R: BufRead + Send + 'static,
    W: Write,
{
    serve_session_with_sources(
        reader,
        writer,
        service,
        scanner,
        Arc::new(|_| Ok(usn::JournalPoll::NoChange)),
        None,
    )
}

fn serve_session_with_sources<R, W>(
    reader: R,
    writer: W,
    service: &mut IndexerService,
    scanner: Arc<SnapshotScanner>,
    journal_poller: Arc<JournalPoller>,
    command_handler: Option<Arc<ServiceCommandHandler>>,
) -> Result<()>
where
    R: BufRead + Send + 'static,
    W: Write,
{
    serve_session_with_sources_and_handshake(
        reader,
        writer,
        service,
        scanner,
        journal_poller,
        command_handler,
        None,
    )
}

fn serve_session_with_sources_and_handshake<R, W>(
    mut reader: R,
    mut writer: W,
    service: &mut IndexerService,
    scanner: Arc<SnapshotScanner>,
    journal_poller: Arc<JournalPoller>,
    command_handler: Option<Arc<ServiceCommandHandler>>,
    handshake: Option<Envelope>,
) -> Result<()>
where
    R: BufRead + Send + 'static,
    W: Write,
{
    let handshake = match handshake {
        Some(handshake) => handshake,
        None => {
            let Some(frame) = read_bounded_sync_frame(&mut reader)? else {
                bail!("desktop disconnected before indexer handshake");
            };
            Envelope::decode_line(&frame).context("invalid indexer handshake")?
        }
    };
    if !matches!(handshake.message, Message::Hello(_)) {
        bail!("desktop did not begin the indexer session with hello");
    }
    service.begin_client_session();
    service.queue_snapshot_maintenance(
        &service.missing_build_drives(),
        IndexRebuildReason::Requested,
        None,
    );
    write_responses(&mut writer, service.handle(handshake))?;

    let (events, runtime) = mpsc::sync_channel(RUNTIME_QUEUE_CAPACITY);
    let reader_events = events.clone();
    thread::spawn(move || {
        pump_requests(reader, 0, reader_events, Arc::new(AtomicBool::new(false)))
    });
    run_coordinator(
        service,
        scanner,
        journal_poller,
        RuntimeOutput::standalone(writer, command_handler),
        events,
        runtime,
        Arc::new(AtomicBool::new(false)),
    )
}

fn run_coordinator<W: Write>(
    service: &mut IndexerService,
    scanner: Arc<SnapshotScanner>,
    journal_poller: Arc<JournalPoller>,
    mut writer: RuntimeOutput<W>,
    events: mpsc::SyncSender<RuntimeEvent>,
    runtime: mpsc::Receiver<RuntimeEvent>,
    stopping: Arc<AtomicBool>,
) -> Result<()> {
    let compactor: Arc<SnapshotCompactor> = Arc::new(mft::compact_system_snapshot);
    #[cfg(test)]
    let compactor = service.compaction_source.take().unwrap_or(compactor);
    let mut next_build_generation = 1_u64;
    let initial_build_drives = service.missing_build_drives();
    let mut active_build = (!initial_build_drives.is_empty()).then_some(next_build_generation);
    let mut pending_build = None;
    let active_search_tasks = [Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0))];
    let search_executor = SearchExecutor::start_channels(
        [
            Arc::clone(&active_search_tasks[0]),
            Arc::clone(&active_search_tasks[1]),
        ],
        events.clone(),
    );
    #[cfg(test)]
    {
        search_executor
            .state
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .observer = service.search_observer.take();
    }
    let mut active_compactions = HashSet::<String>::new();
    let mut pending_compactions = Vec::new();
    let mut active_poll = None::<ActiveJournalPoll>;
    let mut next_search_task = 0_u64;
    if active_build.is_some() {
        service.queue_snapshot_maintenance(
            &initial_build_drives,
            IndexRebuildReason::Requested,
            None,
        );
        service.start_snapshot_maintenance(&initial_build_drives);
        spawn_snapshot_build(
            next_build_generation,
            service.snapshot_build_correlations(&initial_build_drives),
            initial_build_drives,
            Arc::clone(&scanner),
            events.clone(),
        );
    }
    let mut reader_closed = false;
    let mut journal_schedule = JournalPollSchedule::new(Instant::now());

    loop {
        if stopping.load(Ordering::Acquire) {
            writer.retire("service_stopped");
            return Ok(());
        }
        writer.reap_retired();
        if active_build.is_none()
            && active_poll.is_none()
            && active_compactions.is_empty()
            && !pending_compactions.is_empty()
        {
            if let Some(retry_at) = schedule_snapshot_compactions(
                &mut pending_compactions,
                service,
                &mut active_compactions,
                &events,
                &compactor,
            ) {
                journal_schedule.defer_until(retry_at);
            }
            // Standalone EOF drains the discovered batch, not future retries/polls.
            if reader_closed && active_compactions.is_empty() {
                return Ok(());
            }
        }
        if let Some(polls) = active_poll.as_mut().and_then(ActiveJournalPoll::try_finish) {
            active_poll = None;
            let maintenance = service.apply_journal_poll(polls);
            journal_schedule.record(&maintenance, Instant::now());
            if !reader_closed
                && !matches!(
                    maintenance,
                    JournalMaintenance::NoChange | JournalMaintenance::CursorAdvanced
                )
            {
                write_responses(
                    &mut writer,
                    vec![Envelope::new(Message::IndexerEvent(IndexerEvent::Status(
                        service.status().clone(),
                    )))],
                )?;
            }
            let rebuild_mounts = match maintenance {
                JournalMaintenance::NoChange
                | JournalMaintenance::CursorAdvanced
                | JournalMaintenance::StatusChanged
                | JournalMaintenance::Updated => Vec::new(),
                JournalMaintenance::CompactionRequired { mount_points } => {
                    pending_compactions = mount_points;
                    Vec::new()
                }
                JournalMaintenance::RebuildRequired {
                    mount_points,
                    compaction_mount_points,
                } => {
                    pending_compactions = compaction_mount_points;
                    mount_points
                }
            };
            if let Some(retry_at) = schedule_snapshot_compactions(
                &mut pending_compactions,
                service,
                &mut active_compactions,
                &events,
                &compactor,
            ) {
                journal_schedule.defer_until(retry_at);
            }
            if !rebuild_mounts.is_empty() {
                next_build_generation = next_build_generation.saturating_add(1);
                let job = PendingBuild {
                    generation: next_build_generation,
                    drives: service.build_drives_for_mounts(&rebuild_mounts),
                    missing_only: false,
                };
                pending_build = Some(match pending_build.take() {
                    Some(current) => merge_pending_build(current, job),
                    None => job,
                });
            }
            // Includes a rebuild requested while the poll was still writing the old delta.
            if let Some(mut pending) = pending_build.take() {
                pending
                    .drives
                    .retain(|drive| service.volume_is_enabled(&drive.mount_point));
                if !pending.drives.is_empty() {
                    active_build = Some(pending.generation);
                    service.queue_snapshot_maintenance(
                        &pending.drives,
                        IndexRebuildReason::Requested,
                        None,
                    );
                    service.start_snapshot_maintenance(&pending.drives);
                    spawn_snapshot_build(
                        pending.generation,
                        service.snapshot_build_correlations(&pending.drives),
                        pending.drives,
                        Arc::clone(&scanner),
                        events.clone(),
                    );
                }
            }
            if reader_closed
                && active_build.is_none()
                && active_compactions.is_empty()
                && pending_compactions.is_empty()
            {
                return Ok(());
            }
            continue;
        }
        if active_build.is_none()
            && active_poll.is_none()
            && active_compactions.is_empty()
            && !reader_closed
            && journal_schedule.remaining(Instant::now()).is_zero()
        {
            active_poll = service.start_journal_poll(&journal_poller, &events);
            if active_poll.is_none() {
                journal_schedule.record(&JournalMaintenance::NoChange, Instant::now());
            }
        }
        let wait = if active_build.is_some()
            || active_poll.is_some()
            || !active_compactions.is_empty()
        {
            JOURNAL_POLL_MIN_DELAY
        } else {
            journal_schedule.remaining(Instant::now())
        };
        let event = match runtime.recv_timeout(wait) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        match event {
            RuntimeEvent::Attach {
                endpoint,
                handshake,
                registered,
            } => {
                next_search_task = next_search_task.saturating_add(1);
                search_executor.retire();
                let lease = writer.attach(endpoint);
                service.begin_client_session();
                write_responses(&mut writer, service.handle(handshake))?;
                if registered.try_send(lease).is_err() {
                    writer.retire("registration_closed");
                }
            }
            RuntimeEvent::Request { lease, request } => {
                if !writer.accepts(lease) {
                    continue;
                }
                if let Some(responses) = writer
                    .command_handler()
                    .and_then(|handler| handler(&request))
                {
                    write_responses(&mut writer, responses)?;
                    continue;
                }
                if let Message::IndexerCommand(IndexerCommand::CancelSearch(cancel)) =
                    &request.message
                {
                    let started = Instant::now();
                    let matched = search_executor.cancel(lease, cancel);
                    info!(event = "indexer.search.cancel_requested", correlation_id = %cancel.request_id,
                        cancellation_id = %request.id, generation = cancel.generation, lease, matched,
                        elapsed_us = started.elapsed().as_micros() as u64,
                        "search cancellation handled");
                    continue;
                }
                if let Message::IndexerCommand(IndexerCommand::Search(search)) = &request.message {
                    if service.accept_search_generation(search.generation) {
                        next_search_task = next_search_task.saturating_add(1);
                        search_executor.submit(SearchJob {
                            lease,
                            task_id: next_search_task,
                            request,
                            snapshots: Arc::clone(&service.snapshots),
                            settings: service.settings.clone(),
                        });
                    }
                    continue;
                }
                let refresh = matches!(
                    request.message,
                    Message::IndexerCommand(IndexerCommand::RefreshVolumes)
                );
                let explicit_rebuild = matches!(
                    request.message,
                    Message::IndexerCommand(IndexerCommand::RebuildIndex)
                );
                let settings_update = matches!(
                    request.message,
                    Message::IndexerCommand(IndexerCommand::UpdateSettings(_))
                );
                let settings_changed = match &request.message {
                    Message::IndexerCommand(IndexerCommand::UpdateSettings(settings)) => {
                        normalize_index_settings(settings.clone()) != service.settings
                    }
                    _ => false,
                };
                if refresh {
                    next_search_task = next_search_task.saturating_add(1);
                    search_executor.retire();
                    service.rediscover();
                }
                write_responses(&mut writer, service.handle(request))?;
                let rebuild = refresh
                    || explicit_rebuild
                    || (settings_changed && service.enabled_volume_missing_snapshot());
                if rebuild {
                    next_build_generation = next_build_generation.saturating_add(1);
                    let drives = if settings_update && !refresh && !explicit_rebuild {
                        service.missing_build_drives()
                    } else {
                        service.build_drives()
                    };
                    if drives.is_empty() {
                        continue;
                    }
                    service.queue_snapshot_maintenance(
                        &drives,
                        IndexRebuildReason::Requested,
                        None,
                    );
                    write_responses(
                        &mut writer,
                        vec![Envelope::new(Message::IndexerEvent(IndexerEvent::Status(
                            service.status().clone(),
                        )))],
                    )?;
                    let job = PendingBuild {
                        generation: next_build_generation,
                        drives,
                        missing_only: settings_update && !refresh && !explicit_rebuild,
                    };
                    if active_build.is_some() || active_poll.is_some() {
                        pending_build = Some(match pending_build.take() {
                            Some(current) => merge_pending_build(current, job),
                            None => job,
                        });
                    } else {
                        active_build = Some(job.generation);
                        service.start_snapshot_maintenance(&job.drives);
                        spawn_snapshot_build(
                            job.generation,
                            service.snapshot_build_correlations(&job.drives),
                            job.drives,
                            Arc::clone(&scanner),
                            events.clone(),
                        );
                    }
                }
            }
            RuntimeEvent::ReaderClosed { lease } => {
                if !writer.accepts(lease) {
                    continue;
                }
                next_search_task = next_search_task.saturating_add(1);
                search_executor.retire();
                if writer.persistent() {
                    writer.retire("reader_closed");
                    continue;
                }
                if active_build.is_none()
                    && active_poll.is_none()
                    && pending_build.is_none()
                    && active_compactions.is_empty()
                    && pending_compactions.is_empty()
                {
                    return Ok(());
                }
                reader_closed = true;
            }
            RuntimeEvent::ReaderFailed { lease, error } => {
                if !writer.accepts(lease) {
                    continue;
                }
                if !writer.persistent() {
                    return Err(error);
                }
                next_search_task = next_search_task.saturating_add(1);
                search_executor.retire();
                writer.reader_failed(&error);
            }
            RuntimeEvent::BuildVolume {
                generation,
                outcome,
            } => {
                if active_build != Some(generation) {
                    continue;
                }
                let building_phase = service.status.phase;
                let first_search_ready =
                    service.snapshots.is_empty() && !outcome.snapshots.is_empty();
                let correlation_id = outcome
                    .attempted_mount_points
                    .first()
                    .and_then(|mount| service.snapshot_build_correlation(mount))
                    .unwrap_or_default()
                    .to_owned();
                let published = Instant::now();
                let volume_rows = outcome.status.indexed_items;
                let success = !outcome.snapshots.is_empty();
                service.apply_build(outcome);
                service.status.phase = building_phase;
                info!(event = "indexer.snapshot.volume_published", generation, %correlation_id,
                    success, rows = volume_rows, elapsed_us = published.elapsed().as_micros() as u64,
                    "completed volume applied to searchable snapshots");
                if first_search_ready {
                    info!(event = "indexer.snapshot.first_search_ready", generation,
                        %correlation_id, indexed_items = service.status.indexed_items,
                        "first completed volume is searchable");
                }
                write_responses(
                    &mut writer,
                    vec![Envelope::new(Message::IndexerEvent(IndexerEvent::Status(
                        service.status().clone(),
                    )))],
                )?;
            }
            RuntimeEvent::BuildFinished {
                generation,
                elapsed_ms,
                volume_count,
            } => {
                if active_build != Some(generation) {
                    continue;
                }
                active_build = None;
                service.status.phase = if service.snapshots.is_empty() {
                    IndexPhase::VolumesReady
                } else {
                    IndexPhase::Ready
                };
                info!(
                    event = "indexer.snapshot.all_volumes_complete",
                    generation,
                    elapsed_ms,
                    volume_count,
                    indexed_items = service.status.indexed_items,
                    "volume snapshot build finished"
                );
                if let Some(mut pending) = pending_build.take() {
                    pending
                        .drives
                        .retain(|drive| service.volume_is_enabled(&drive.mount_point));
                    if pending.missing_only {
                        pending.drives.retain(|drive| {
                            service.snapshot_for_mount(&drive.mount_point).is_none()
                        });
                    }
                    if !pending.drives.is_empty() {
                        active_build = Some(pending.generation);
                        service.queue_snapshot_maintenance(
                            &pending.drives,
                            IndexRebuildReason::Requested,
                            None,
                        );
                        service.start_snapshot_maintenance(&pending.drives);
                        spawn_snapshot_build(
                            pending.generation,
                            service.snapshot_build_correlations(&pending.drives),
                            pending.drives,
                            Arc::clone(&scanner),
                            events.clone(),
                        );
                    }
                }
                if active_build.is_none() && active_compactions.is_empty() {
                    service.cleanup_published_caches();
                }
                journal_schedule.reset(Instant::now());
                if reader_closed
                    && active_build.is_none()
                    && active_compactions.is_empty()
                    && pending_compactions.is_empty()
                {
                    return Ok(());
                }
                write_responses(
                    &mut writer,
                    vec![Envelope::new(Message::IndexerEvent(IndexerEvent::Status(
                        service.status().clone(),
                    )))],
                )?;
            }
            RuntimeEvent::BuildFailed {
                generation,
                mount_points,
                message,
            } => {
                if active_build != Some(generation) {
                    continue;
                }
                active_build = None;
                service.record_build_failure(mount_points, message);
                if let Some(mut pending) = pending_build.take() {
                    pending
                        .drives
                        .retain(|drive| service.volume_is_enabled(&drive.mount_point));
                    if !pending.drives.is_empty() {
                        active_build = Some(pending.generation);
                        service.queue_snapshot_maintenance(
                            &pending.drives,
                            IndexRebuildReason::Requested,
                            None,
                        );
                        service.start_snapshot_maintenance(&pending.drives);
                        spawn_snapshot_build(
                            pending.generation,
                            service.snapshot_build_correlations(&pending.drives),
                            pending.drives,
                            Arc::clone(&scanner),
                            events.clone(),
                        );
                    }
                }
                if active_build.is_none() && active_compactions.is_empty() {
                    service.cleanup_published_caches();
                }
                if reader_closed
                    && active_build.is_none()
                    && active_compactions.is_empty()
                    && pending_compactions.is_empty()
                {
                    return Ok(());
                }
                write_responses(
                    &mut writer,
                    vec![Envelope::new(Message::IndexerEvent(IndexerEvent::Status(
                        service.status().clone(),
                    )))],
                )?;
            }
            RuntimeEvent::SearchCompleted {
                lease,
                task_id,
                response,
            } => {
                let channel = match &response.message {
                    Message::IndexerEvent(IndexerEvent::SearchBatch(batch)) => {
                        generation_channel(batch.generation)
                    }
                    Message::IndexerEvent(IndexerEvent::SearchFailed(failure)) => {
                        generation_channel(failure.generation)
                    }
                    _ => 0,
                };
                if writer.accepts(lease)
                    && active_search_tasks[channel].load(Ordering::Acquire) == task_id
                {
                    write_responses(&mut writer, vec![response])?;
                }
            }
            RuntimeEvent::JournalPolled => {}
            RuntimeEvent::CompactionCompleted {
                mount_point,
                journal_id,
                next_usn,
                snapshot,
            } => {
                active_compactions.remove(&mount_point.to_ascii_lowercase());
                if service.apply_compaction(&mount_point, journal_id, next_usn, snapshot) {
                    info!(%mount_point, "published compacted incremental index snapshot");
                } else {
                    service.clear_compaction_failure(&mount_point);
                    warn!(%mount_point, "discarded stale compacted index snapshot");
                }
                if active_build.is_none() && active_compactions.is_empty() {
                    service.cleanup_published_caches();
                }
                journal_schedule.reset(Instant::now());
                if reader_closed
                    && active_build.is_none()
                    && pending_build.is_none()
                    && active_compactions.is_empty()
                    && pending_compactions.is_empty()
                {
                    return Ok(());
                }
            }
            RuntimeEvent::CompactionFailed {
                mount_point,
                message,
            } => {
                active_compactions.remove(&mount_point.to_ascii_lowercase());
                service.record_compaction_failure(&mount_point, &message);
                if active_build.is_none() && active_compactions.is_empty() {
                    service.cleanup_published_caches();
                }
                warn!(%mount_point, %message, "incremental index compaction failed");
                if let Some(retry_at) = service.compaction_retry_at(&mount_point) {
                    journal_schedule.defer_until(retry_at);
                }
                if !reader_closed {
                    write_responses(
                        &mut writer,
                        vec![Envelope::new(Message::IndexerEvent(IndexerEvent::Status(
                            service.status().clone(),
                        )))],
                    )?;
                }
                if reader_closed
                    && active_build.is_none()
                    && pending_build.is_none()
                    && active_compactions.is_empty()
                    && pending_compactions.is_empty()
                {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

fn spawn_snapshot_build(
    generation: u64,
    correlation_ids: Vec<String>,
    drives: Vec<IndexDriveStatus>,
    scanner: Arc<SnapshotScanner>,
    events: mpsc::SyncSender<RuntimeEvent>,
) {
    thread::spawn(move || {
        let volume_count = drives.len();
        let build_started = Instant::now();
        let mut remaining = drives
            .iter()
            .map(|drive| drive.mount_point.clone())
            .collect::<Vec<_>>();
        match catch_unwind(AssertUnwindSafe(|| {
            for (drive, correlation_id) in drives.into_iter().zip(correlation_ids) {
                let span =
                    tracing::info_span!("indexer_snapshot_volume", %correlation_id, generation);
                let _entered = span.enter();
                let started = Instant::now();
                let outcome = build_snapshots(vec![drive], |mount_point| scanner(mount_point));
                let row_count = outcome.status.indexed_items;
                let success = outcome.errors.is_empty();
                info!(
                    event = "indexer.snapshot.volume_scanned",
                    success,
                    rows = row_count,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "volume snapshot scan and exact reopen finished"
                );
                if events
                    .send(RuntimeEvent::BuildVolume {
                        generation,
                        outcome,
                    })
                    .is_err()
                {
                    return;
                }
                remaining.remove(0);
            }
            let _ = events.send(RuntimeEvent::BuildFinished {
                generation,
                elapsed_ms: build_started.elapsed().as_millis() as u64,
                volume_count,
            });
        })) {
            Ok(()) => {}
            Err(payload) => {
                let message = payload
                    .downcast_ref::<&str>()
                    .map(|message| (*message).to_owned())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "unknown panic payload".into());
                let _ = events.send(RuntimeEvent::BuildFailed {
                    generation,
                    mount_points: remaining,
                    message: format!("panic: {message}"),
                });
            }
        }
    });
}

fn schedule_snapshot_compactions(
    mount_points: &mut Vec<String>,
    service: &IndexerService,
    active_compactions: &mut HashSet<String>,
    events: &mpsc::SyncSender<RuntimeEvent>,
    compactor: &Arc<SnapshotCompactor>,
) -> Option<Instant> {
    // Terminal processing and quiescent retirement precede the next admission.
    // A held worker keeps the single global slot.
    if !active_compactions.is_empty() {
        return None;
    }
    mount_points.retain(|mount_point| {
        service.volume_is_enabled(mount_point)
            && service.snapshots.iter().any(|snapshot| {
                snapshot.mount_point.eq_ignore_ascii_case(mount_point)
                    && usn::overlay_requires_compaction(snapshot)
            })
    });
    let now = Instant::now();
    let mut earliest_retry = None::<Instant>;
    let mut selected = None;
    for (index, mount_point) in mount_points.iter().enumerate() {
        if let Some(retry_at) = service.compaction_retry_at(mount_point)
            && retry_at > now
        {
            earliest_retry = Some(earliest_retry.map_or(retry_at, |current| current.min(retry_at)));
            continue;
        }
        let key = mount_point.to_ascii_lowercase();
        if let Some(snapshot) = service.snapshot_for_mount(mount_point) {
            active_compactions.insert(key);
            spawn_snapshot_compaction(snapshot, events.clone(), Arc::clone(compactor));
            selected = Some(index);
            break;
        }
    }
    if let Some(index) = selected {
        mount_points.remove(index);
    }
    earliest_retry
}

/// Trims the process working set after a snapshot restore or rebuild. The
/// MFT snapshot is a memory-mapped file: search faults every touched page
/// into the working set and Windows never returns them on its own, so Task
/// Manager shows the whole snapshot (~1 GB for C:+D:) as resident. Trimming
/// moves those pages to the standby list — the mapping stays valid and
/// subsequent searches fault pages back in on demand.
#[allow(unsafe_code)] // Windows process working-set control has no safe wrapper.
fn trim_working_set_after_snapshot_restore() {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    // (-1, -1) empties the working set to the minimum allowed.
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

fn spawn_snapshot_compaction(
    snapshot: MftSnapshot,
    events: mpsc::SyncSender<RuntimeEvent>,
    compactor: Arc<SnapshotCompactor>,
) {
    spawn_snapshot_compaction_with(snapshot, events, move |snapshot| compactor(snapshot));
}

fn spawn_snapshot_compaction_with(
    snapshot: MftSnapshot,
    events: mpsc::SyncSender<RuntimeEvent>,
    compact: impl FnOnce(&MftSnapshot) -> Result<MftSnapshot> + Send + 'static,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mount_point = snapshot.mount_point.clone();
        let journal_id = snapshot.journal_id;
        let next_usn = snapshot.next_usn;
        let outcome = compact(&snapshot);
        drop(snapshot);
        match outcome {
            Ok(snapshot) => {
                let _ = events.send(RuntimeEvent::CompactionCompleted {
                    mount_point,
                    journal_id,
                    next_usn,
                    snapshot,
                });
            }
            Err(error) => {
                let _ = events.send(RuntimeEvent::CompactionFailed {
                    mount_point,
                    message: error.to_string(),
                });
            }
        }
    })
}

fn run_snapshot_search(
    job: SearchJob,
    active_task: &AtomicU64,
    events: &mpsc::SyncSender<RuntimeEvent>,
) {
    let Message::IndexerCommand(IndexerCommand::Search(search)) = &job.request.message else {
        return;
    };
    let task_id = job.task_id;
    let generation = search.generation;
    let started = Instant::now();
    let correlation_id = job.request.id;
    let mode = if recent_modified_query(search).is_some() {
        "recent_modified"
    } else {
        "name"
    };
    info!(event = "indexer.search.started", %correlation_id, generation, mode,
        kinds_apart = search.context.retain_kinds_apart, "search accepted");
    if mode == "recent_modified" {
        let mut request = search.clone();
        request.query = recent_modified_query(search)
            .expect("explicit recent mode")
            .to_owned();
        let current = || active_task.load(Ordering::Acquire) == task_id;
        let result = recent::search_recent_modified(
            &job.snapshots,
            &job.settings,
            &request,
            nxtools_ipc::unix_time_ms(),
            &current,
        );
        match result {
            Ok(Some(items)) => {
                info!(event = "indexer.search.completed", %correlation_id, generation, mode,
                    result_count = items.len(), elapsed_us = started.elapsed().as_micros() as u64, "recent search complete");
                for batch in partition_search_batches(
                    generation,
                    items,
                    started.elapsed().as_micros() as u64,
                ) {
                    let response = Envelope::reply_to(
                        &job.request,
                        Message::IndexerEvent(IndexerEvent::SearchBatch(batch)),
                    );
                    if !send_search_completion(job.lease, task_id, response, active_task, events) {
                        return;
                    }
                }
            }
            Ok(None) => {
                info!(event = "indexer.search.cancelled", %correlation_id, generation, mode, "superseded search")
            }
            Err(_) if current() => {
                warn!(event = "indexer.search.failed", %correlation_id, generation, mode,
                    reason = "recent_classifier_budget", elapsed_us = started.elapsed().as_micros() as u64,
                    "recent search budget exceeded");
                let response = Envelope::reply_to(
                    &job.request,
                    Message::IndexerEvent(IndexerEvent::SearchFailed(
                        nxtools_protocol::IndexSearchFailure {
                            generation,
                            reason: "recent_classifier_budget".into(),
                        },
                    )),
                );
                let _ = send_search_completion(job.lease, task_id, response, active_task, events);
            }
            Err(_) => {}
        }
        return;
    }
    if search.context.retain_kinds_apart
        && search.context.include_files
        && search.context.include_directories
        && search.context.directory.is_none()
    {
        let current = || active_task.load(Ordering::Acquire) == task_id;
        let mut first_batch_sent = false;
        let mut result_count = 0;
        let completed = search_launcher_snapshots_while(
            &job.snapshots,
            &job.settings,
            search,
            &current,
            |items, complete| {
                if !first_batch_sent && !items.is_empty() {
                    info!(event = "indexer.search.first_batch", %correlation_id, generation, mode,
                        elapsed_us = started.elapsed().as_micros() as u64,
                        result_count = items.len(), "first provider rows ready");
                    first_batch_sent = true;
                }
                result_count += items.len();
                let response = Envelope::reply_to(
                    &job.request,
                    Message::IndexerEvent(IndexerEvent::SearchBatch(IndexSearchBatch {
                        generation,
                        items,
                        complete,
                        elapsed_us: started.elapsed().as_micros() as u64,
                    })),
                );
                send_search_completion(job.lease, task_id, response, active_task, events)
            },
        );
        if completed {
            info!(event = "indexer.search.completed", %correlation_id, generation, mode,
                result_count, elapsed_us = started.elapsed().as_micros() as u64,
                "launcher search complete");
        }
        return;
    }
    let Some(items) = search_snapshots_while(&job.snapshots, &job.settings, search, || {
        active_task.load(Ordering::Acquire) == task_id
    }) else {
        return;
    };
    if active_task.load(Ordering::Acquire) != task_id {
        return;
    }
    info!(event = "indexer.search.completed", %correlation_id, generation, mode,
        result_count = items.len(), elapsed_us = started.elapsed().as_micros() as u64, "search complete");
    let batches = partition_search_batches(generation, items, started.elapsed().as_micros() as u64);
    for batch in batches {
        if active_task.load(Ordering::Acquire) != task_id {
            return;
        }
        let response = Envelope::reply_to(
            &job.request,
            Message::IndexerEvent(IndexerEvent::SearchBatch(batch)),
        );
        if !send_search_completion(job.lease, task_id, response, active_task, events) {
            return;
        }
    }
}

fn partition_search_batches(
    generation: u64,
    items: Vec<IndexSearchItem>,
    elapsed_us: u64,
) -> Vec<IndexSearchBatch> {
    if items.is_empty() {
        return vec![IndexSearchBatch {
            generation,
            items,
            complete: true,
            elapsed_us,
        }];
    }
    let batch_count = items.len().div_ceil(SEARCH_BATCH_SIZE);
    let mut chunks = items.into_iter();
    (0..batch_count)
        .map(|index| IndexSearchBatch {
            generation,
            items: chunks.by_ref().take(SEARCH_BATCH_SIZE).collect(),
            complete: index + 1 == batch_count,
            elapsed_us,
        })
        .collect()
}

fn send_search_completion(
    lease: u64,
    task_id: u64,
    response: Envelope,
    active_task: &AtomicU64,
    events: &mpsc::SyncSender<RuntimeEvent>,
) -> bool {
    let mut completion = RuntimeEvent::SearchCompleted {
        lease,
        task_id,
        response,
    };
    loop {
        match events.try_send(completion) {
            Ok(()) => return true,
            Err(mpsc::TrySendError::Full(returned)) => {
                if active_task.load(Ordering::Acquire) != task_id {
                    return false;
                }
                completion = returned;
                thread::sleep(Duration::from_millis(1));
            }
            Err(mpsc::TrySendError::Disconnected(_)) => return false,
        }
    }
}

fn write_responses(writer: &mut impl Write, responses: Vec<Envelope>) -> Result<()> {
    for response in responses {
        write_envelope_sync(writer, &response)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod structured_filter_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn indexer_search_enforces_ext_size_and_dm_filters_on_mft_snapshots() {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_millis() as i64;
        let old_ms = now_ms - 10 * 86_400_000;
        let entries = vec![
            mft::MftEntry {
                path: r"D:\Docs\quarterly.pdf".into(),
                name: "quarterly.pdf".into(),
                is_directory: false,
                size_bytes: Some(12_000_000),
                modified_at_unix_ms: Some(now_ms),
                identity: None,
            },
            mft::MftEntry {
                path: r"D:\Docs\notes.docx".into(),
                name: "notes.docx".into(),
                is_directory: false,
                size_bytes: Some(400_000),
                modified_at_unix_ms: Some(old_ms),
                identity: None,
            },
            mft::MftEntry {
                path: r"D:\Docs\archive.pdf".into(),
                name: "archive.pdf".into(),
                is_directory: true,
                size_bytes: Some(20_000_000),
                modified_at_unix_ms: Some(now_ms),
                identity: None,
            },
        ];
        let snapshots = vec![mft::MftSnapshot::from_entries("D:\\", None, None, entries)];
        let settings = IndexSettings {
            indexed_volumes: vec!["D:\\".into()],
            excluded_paths: Vec::new(),
        };

        let request = |query: &str| IndexSearchRequest {
            generation: 1,
            query: query.into(),
            limit: 16,
            context: nxtools_protocol::IndexSearchContext {
                directory: None,
                preferred_directory: None,
                include_files: true,
                include_directories: true,
                retain_kinds_apart: false,
                allow_homophone_fallback: false,
                recent_modified: false,
            },
        };

        let pdf_or_docx =
            search_snapshots_while(&snapshots, &settings, &request("ext:pdf;docx"), || true)
                .expect("ext search");
        let mut names: Vec<_> = pdf_or_docx.iter().map(|i| i.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, vec!["notes.docx", "quarterly.pdf"]);

        let large = search_snapshots_while(&snapshots, &settings, &request("size:>10mb"), || true)
            .expect("size> search");
        assert_eq!(large.len(), 1);
        assert_eq!(large[0].name, "quarterly.pdf");

        let small = search_snapshots_while(&snapshots, &settings, &request("size:<500kb"), || true)
            .expect("size< search");
        assert_eq!(small.len(), 1);
        assert_eq!(small[0].name, "notes.docx");

        let today = search_snapshots_while(&snapshots, &settings, &request("dm:today"), || true)
            .expect("dm:today search");
        assert!(today.iter().any(|i| i.name == "quarterly.pdf"));
        assert!(!today.iter().any(|i| i.name == "notes.docx"));

        let fuzzy_combo = search_snapshots_while(
            &snapshots,
            &settings,
            &request("qtly ext:pdf size:1mb..20mb"),
            || true,
        )
        .expect("fuzzy combo search");
        assert_eq!(fuzzy_combo.len(), 1);
        assert_eq!(fuzzy_combo[0].name, "quarterly.pdf");
    }
}
