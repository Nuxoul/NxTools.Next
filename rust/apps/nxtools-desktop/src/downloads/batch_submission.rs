//! Serial admission to the existing engine. The UI never waits on its store or resolver.
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

pub(super) struct ActiveBatchImport {
    pub id: Uuid,
    pub urls: HashSet<String>,
    pub admitted: HashSet<DownloadTaskId>,
}

impl ActiveBatchImport {
    pub fn owns_event(&mut self, event: &DownloadEvent) -> bool {
        match event {
            DownloadEvent::CommandRejected { request_id, .. } => *request_id == self.id,
            DownloadEvent::TaskChanged { task } => {
                // Only initial admissions carry the URL fallback. Later changes to an
                // existing download with the same URL still need its normal lifecycle.
                if task.origin() == RequestOrigin::Ui
                    && task.status() == DownloadStatus::Created
                    && (task.resolution().is_some_and(|r| r.operation_id == self.id)
                        || self.urls.contains(&task.request().source_url))
                {
                    self.admitted.insert(task.id());
                }
                self.admitted.contains(&task.id())
            }
            _ => false,
        }
    }
}

pub(super) struct BatchItem {
    pub url: String,
    pub key: Uuid,
    pub mode: DownloadSubmitMode,
}

pub(super) struct BatchSubmission {
    pub id: Uuid,
    pub items: Vec<BatchItem>,
    pub directory: PathBuf,
    pub explicit: bool,
    pub category: (Option<String>, Option<String>),
    pub connection_limit: u16,
    pub policy: nxtools_download::DownloadAdaptiveSegmentPolicy,
    pub stop: Arc<AtomicBool>,
}

#[derive(Default)]
pub(super) struct BatchResult {
    pub accepted: HashSet<String>,
    pub failed: HashMap<String, (DownloadSubmitMode, String)>,
    pub error: Option<&'static str>,
    pub stopped: bool,
}

pub(super) enum BatchUpdate {
    Progress(usize),
    Finished(BatchResult),
}

impl BatchSubmission {
    pub fn start(
        self,
        engine: DownloadEngine,
    ) -> std::io::Result<async_channel::Receiver<BatchUpdate>> {
        let (tx, rx) = async_channel::bounded(2);
        std::thread::Builder::new()
            .name("download-batch-import".into())
            .spawn(move || {
                let result = self.run(|command| engine.handle_command(command).outcome, &tx);
                let _ = tx.send_blocking(BatchUpdate::Finished(result));
            })?;
        Ok(rx)
    }

    fn run(
        self,
        mut execute: impl FnMut(DownloadCommandEnvelope) -> DownloadCommandOutcome,
        tx: &async_channel::Sender<BatchUpdate>,
    ) -> BatchResult {
        let mut result = BatchResult::default();
        if self.directory.exists() && !self.directory.is_dir() {
            result.error = Some("保存位置不是文件夹，请重新选择。");
            return result;
        }
        let mut last_progress = Instant::now();
        for (index, item) in self.items.into_iter().enumerate() {
            if self.stop.load(Ordering::Acquire) || tx.is_closed() {
                result.stopped = true;
                break;
            }
            let file_name = super::new_download_view::infer_fallback_file_name_from_url(&item.url);
            let request = DownloadRequest {
                source_url: item.url.clone(),
                save_directory: self.directory.clone(),
                save_directory_explicit: self.explicit,
                file_name: Some(file_name),
                headers: Vec::new(),
                cookie: None,
                referrer: None,
                source_page: None,
                certificate_policy: Default::default(),
                route_override: Default::default(),
                connection_limit: Some(self.connection_limit),
                speed_limit_bytes_per_second: None,
                expected_total_bytes: None,
                scheduled_at_unix_ms: None,
                adaptive_segment_policy: Some(self.policy),
                media: None,
                category_id: self.category.0.clone(),
                category_name: self.category.1.clone(),
                duplicate_strategy: nxtools_download::DownloadDuplicateStrategy::UseDefault,
            };
            let outcome = execute(DownloadCommandEnvelope {
                protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
                request_id: self.id,
                origin: RequestOrigin::Ui,
                command: DownloadCommand::SubmitWithBatch {
                    request,
                    mode: item.mode,
                    idempotency_key: Some(item.key),
                    completion_batch_id: Some(self.id),
                },
            });
            match outcome {
                DownloadCommandOutcome::Accepted { task_id: Some(_) }
                | DownloadCommandOutcome::IdempotentAccepted { .. } => {
                    result.accepted.insert(item.url);
                }
                DownloadCommandOutcome::Rejected { fault } => {
                    result.failed.insert(item.url, (item.mode, fault.message));
                }
                _ => {
                    result.error = Some("提交结果未确认，请检查任务列表后重试。");
                    break;
                }
            }
            if last_progress.elapsed() >= Duration::from_millis(200) {
                let _ = tx.try_send(BatchUpdate::Progress(index + 1));
                last_progress = Instant::now();
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_between_commands_keeps_admissions_and_skips_the_tail() {
        let dir = tempfile::tempdir().expect("isolated batch directory");
        let id = Uuid::new_v4();
        let stop = Arc::new(AtomicBool::new(false));
        let keys = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        let batch = BatchSubmission {
            id,
            items: keys
                .iter()
                .enumerate()
                .map(|(i, key)| BatchItem {
                    url: format!("https://example.test/{i}.zip"),
                    key: *key,
                    mode: DownloadSubmitMode::QueueOnly,
                })
                .collect(),
            directory: dir.path().to_owned(),
            explicit: true,
            category: (Some("zip".into()), Some("压缩包".into())),
            connection_limit: 4,
            policy: Default::default(),
            stop: stop.clone(),
        };
        let (tx, _rx) = async_channel::bounded(2);
        let mut calls = 0;
        let result = batch.run(
            |envelope| {
                let DownloadCommand::SubmitWithBatch {
                    request,
                    mode,
                    idempotency_key,
                    completion_batch_id,
                } = envelope.command
                else {
                    panic!("batch command required")
                };
                assert_eq!(envelope.request_id, id);
                assert_eq!(completion_batch_id, Some(id));
                assert_eq!(idempotency_key, Some(keys[calls]));
                assert_eq!(mode, DownloadSubmitMode::QueueOnly);
                assert_eq!(request.category_id.as_deref(), Some("zip"));
                assert_eq!(request.save_directory, dir.path());
                assert_eq!(
                    request.source_url,
                    format!("https://example.test/{calls}.zip")
                );
                calls += 1;
                if calls == 2 {
                    stop.store(true, Ordering::Release);
                }
                DownloadCommandOutcome::IdempotentAccepted {
                    task_id: DownloadTaskId::new(),
                    duplicate: calls == 2,
                }
            },
            &tx,
        );
        assert!(result.stopped);
        assert_eq!(calls, 2);
        assert_eq!(result.accepted.len(), 2);
        assert!(result.failed.is_empty());
    }
}
