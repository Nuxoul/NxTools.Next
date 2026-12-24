//! Groups HLS/DASH fragment checkpoints into bounded SQLite transactions.

use super::*;

const MAX_PENDING_CHECKPOINTS: usize = 64;
const MAX_CHECKPOINT_DELAY: Duration = Duration::from_secs(1);

pub(crate) type SaveMediaCheckpoints<C> =
    fn(&SqliteDownloadStore, DownloadTaskId, &[C]) -> Result<(), DownloadStorageError>;

/// Pending checkpoints of one transfer loop, committed once `MAX_PENDING_CHECKPOINTS` are waiting
/// or the oldest has waited for `MAX_CHECKPOINT_DELAY`.
///
/// A fragment may be recorded as completed only after its synced file carries the final name. A
/// crash that loses the pending tail then leaves files ahead of SQLite, never the reverse, and the
/// next start adopts them.
pub(crate) struct MediaCheckpointBatch<C> {
    inner: Arc<DownloadEngineInner>,
    task_id: DownloadTaskId,
    durable_completed_bytes: Arc<AtomicU64>,
    save: SaveMediaCheckpoints<C>,
    pending: Vec<C>,
    flush_at: Option<tokio::time::Instant>,
}

impl<C: Send + 'static> MediaCheckpointBatch<C> {
    pub(crate) fn new(
        inner: &Arc<DownloadEngineInner>,
        task_id: DownloadTaskId,
        durable_completed_bytes: &Arc<AtomicU64>,
        save: SaveMediaCheckpoints<C>,
    ) -> Self {
        Self {
            inner: Arc::clone(inner),
            task_id,
            durable_completed_bytes: Arc::clone(durable_completed_bytes),
            save,
            pending: Vec::new(),
            flush_at: None,
        }
    }

    pub(crate) async fn record(&mut self, checkpoint: C) -> Result<(), DownloadEngineError> {
        let now = tokio::time::Instant::now();
        let flush_at = *self.flush_at.get_or_insert(now + MAX_CHECKPOINT_DELAY);
        self.pending.push(checkpoint);
        if self.pending.len() >= MAX_PENDING_CHECKPOINTS || flush_at <= now {
            self.flush().await?;
        }
        Ok(())
    }

    /// Waits for the next finished transfer, committing meanwhile what has reached its delay.
    pub(crate) async fn join_next<T: Send + 'static>(
        &mut self,
        transfers: &mut tokio::task::JoinSet<T>,
    ) -> Result<Option<Result<T, tokio::task::JoinError>>, DownloadEngineError> {
        while let Some(flush_at) = self.flush_at {
            match tokio::time::timeout_at(flush_at, transfers.join_next()).await {
                Ok(joined) => return Ok(joined),
                Err(_) => self.flush().await?,
            }
        }
        Ok(transfers.join_next().await)
    }

    pub(crate) async fn flush(&mut self) -> Result<(), DownloadEngineError> {
        self.flush_at = None;
        let checkpoints = std::mem::take(&mut self.pending);
        self.commit(checkpoints).await
    }

    /// Commits all checkpoints in one transaction, then the task row with its durable byte count.
    pub(crate) async fn commit(&self, checkpoints: Vec<C>) -> Result<(), DownloadEngineError> {
        if checkpoints.is_empty() {
            return Ok(());
        }
        let inner = Arc::clone(&self.inner);
        let task_id = self.task_id;
        let save = self.save;
        let durable_bytes = self.durable_completed_bytes.load(Ordering::Acquire);
        tokio::task::spawn_blocking(move || -> Result<(), DownloadEngineError> {
            save(&inner.store, task_id, &checkpoints)?;
            let mut tasks = inner.lock_tasks()?;
            let state = tasks
                .get_mut(&task_id)
                .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
            // The live count also covers bytes of fragments still in flight; only SQLite gets the
            // durable one.
            let live_bytes = std::mem::replace(&mut state.transfer.downloaded_bytes, durable_bytes);
            let persisted = inner.persist(state);
            state.transfer.downloaded_bytes = live_bytes;
            persisted
        })
        .await
        .map_err(|error| DownloadEngineError::Runtime(error.to_string()))?
    }
}
