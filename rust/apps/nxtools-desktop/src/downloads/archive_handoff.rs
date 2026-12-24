//! Completed download handoff into the built-in nxtools-archive owner.
use super::*;
use crate::archive::{
    DownloadArchiveDispatch, dispatch_from_download, dispatch_silent_test_from_download,
    has_active_jobs,
};
use nxtools_download::{
    ArchiveVerifyFuture, DownloadArchiveKind, DownloadArchiveVerifyOutcome, DownloadEngineError,
};
use nxtools_protocol::archive_job::{ArchiveJobOutcome, ArchiveJobTerminal};

const MAX_DEFERRED_FULLSCREEN_ARCHIVE_EXTRACTS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DownloadArchiveAction {
    Open,
    ExtractToFolder,
    TestIntegrity,
}

impl DownloadArchiveAction {
    const fn dispatch(self) -> DownloadArchiveDispatch {
        match self {
            Self::Open => DownloadArchiveDispatch::Open,
            Self::ExtractToFolder => DownloadArchiveDispatch::ExtractToName,
            Self::TestIntegrity => DownloadArchiveDispatch::TestIntegrity,
        }
    }

    const fn error_title(self) -> &'static str {
        match self {
            Self::Open => "无法打开压缩包",
            Self::ExtractToFolder => "无法启动解压",
            Self::TestIntegrity => "无法校验压缩包完整性",
        }
    }
}

pub(crate) fn is_recognized_archive_path(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".nxtools-part") || lower.ends_with(".part") {
        return false;
    }
    const COMPOUND_SUFFIXES: [&str; 4] = [".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst"];
    if COMPOUND_SUFFIXES
        .iter()
        .any(|suffix| lower.ends_with(suffix))
    {
        return true;
    }
    crate::archive_launch::recognized_archive(path)
}

pub(crate) fn completed_archive_artifact_path(task: &DownloadEngineTask) -> Option<PathBuf> {
    if task.task.status() != DownloadStatus::Completed || !task.has_final_artifact {
        return None;
    }
    let candidate = task.final_path.clone().or_else(|| {
        task.task
            .request()
            .file_name
            .as_deref()
            .map(|name| task.task.request().save_directory.join(name))
    })?;
    is_recognized_archive_path(&candidate).then_some(candidate)
}

impl DownloadApplication {
    pub(crate) fn has_pending_archive_extracts(&self, cx: &App) -> bool {
        self.pending_auto_extract_launches > 0
            || !self.deferred_fullscreen_archive_extracts.is_empty()
            || has_active_jobs(cx)
    }

    pub(crate) fn invoke_archive_action(
        &mut self,
        task_id: DownloadTaskId,
        action: DownloadArchiveAction,
        cx: &mut Context<Self>,
    ) {
        let correlation_id = uuid::Uuid::new_v4();
        let resolved_path = self
            .task(task_id)
            .and_then(|task| {
                if task.task.status() != DownloadStatus::Completed || !task.has_final_artifact {
                    return None;
                }
                task.final_path.clone().or_else(|| {
                    load_download_task_detail(&self.engine, task_id)
                        .ok()
                        .and_then(|detail| detail.task.final_path)
                })
            })
            .filter(|path| is_recognized_archive_path(path));

        let Some(path) = resolved_path else {
            self.notifications.update(cx, |notifications, cx| {
                notifications.show_error(
                    format!("download-archive-{correlation_id}"),
                    action.error_title(),
                    "当前任务没有可处理的本地压缩包文件。",
                    cx,
                );
            });
            return;
        };

        info!(
            event = "download.archive_handoff.requested",
            %correlation_id,
            task_id = %task_id.as_uuid(),
            action = action.dispatch().diagnostic_name(),
            "download task requested built-in archive action"
        );
        let notifications = self.notifications.clone();
        let error_title = action.error_title();
        let dispatched = dispatch_from_download(
            action.dispatch(),
            path,
            correlation_id,
            move |result, cx| {
                if let Err(message) = result {
                    notifications.update(cx, |center, cx| {
                        center.show_error(
                            format!("download-archive-{correlation_id}"),
                            error_title,
                            message,
                            cx,
                        );
                    });
                }
            },
            cx,
        );
        if !dispatched {
            warn!(
                event = "download.archive_handoff.unavailable",
                %correlation_id,
                task_id = %task_id.as_uuid(),
                action = action.dispatch().diagnostic_name(),
                "built-in archive owner was unavailable"
            );
            self.notifications.update(cx, |notifications, cx| {
                notifications.show_error(
                    format!("download-archive-{correlation_id}"),
                    error_title,
                    "内置压缩包模块尚未就绪，请稍后重试。",
                    cx,
                );
            });
        }
    }

    pub(super) fn maybe_queue_auto_extract_archive(
        &mut self,
        task_id: DownloadTaskId,
        final_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if !self.config.download.auto_extract_archives_on_completion
            || !is_recognized_archive_path(&final_path)
        {
            return;
        }
        if self.is_fullscreen_quiet_active(cx) {
            if self.deferred_fullscreen_archive_extracts.len()
                < MAX_DEFERRED_FULLSCREEN_ARCHIVE_EXTRACTS
                && !self
                    .deferred_fullscreen_archive_extracts
                    .iter()
                    .any(|(existing_id, _)| *existing_id == task_id)
            {
                self.deferred_fullscreen_archive_extracts
                    .push((task_id, final_path));
                info!(
                    event = "download.archive_auto_extract.deferred_fullscreen",
                    task_id = %task_id.as_uuid(),
                    deferred_count = self.deferred_fullscreen_archive_extracts.len(),
                    "auto-extract deferred while fullscreen quiet mode is active"
                );
            }
            return;
        }
        self.dispatch_auto_extract_archive(task_id, final_path, cx);
    }

    pub(super) fn dispatch_auto_extract_archive(
        &mut self,
        task_id: DownloadTaskId,
        final_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let correlation_id = uuid::Uuid::new_v4();
        let app = cx.entity().downgrade();
        let notifications = self.notifications.clone();
        self.pending_auto_extract_launches = self.pending_auto_extract_launches.saturating_add(1);
        let dispatched = dispatch_from_download(
            DownloadArchiveDispatch::ExtractToName,
            final_path,
            correlation_id,
            move |result, cx| {
                let _ = app.update(cx, |application, cx| {
                    application.pending_auto_extract_launches =
                        application.pending_auto_extract_launches.saturating_sub(1);
                    if let Err(message) = result {
                        warn!(
                            event = "download.archive_auto_extract.failed",
                            %correlation_id,
                            task_id = %task_id.as_uuid(),
                            "download auto-extract failed to start"
                        );
                        notifications.update(cx, |center, cx| {
                            center.show_error(
                                format!("download-auto-extract-{correlation_id}"),
                                "自动解压压缩包失败",
                                message,
                                cx,
                            );
                        });
                    }
                    application.schedule_archive_shutdown_recheck(cx);
                });
            },
            cx,
        );
        if dispatched {
            info!(
                event = "download.archive_auto_extract.queued",
                %correlation_id,
                task_id = %task_id.as_uuid(),
                "download auto-extract handoff queued"
            );
            self.schedule_archive_shutdown_recheck(cx);
        } else {
            self.pending_auto_extract_launches =
                self.pending_auto_extract_launches.saturating_sub(1);
        }
    }

    pub(super) fn flush_deferred_fullscreen_archive_extracts(&mut self, cx: &mut Context<Self>) {
        if self.is_fullscreen_quiet_active(cx) {
            return;
        }
        let deferred = std::mem::take(&mut self.deferred_fullscreen_archive_extracts);
        for (task_id, final_path) in deferred {
            if self.config.download.auto_extract_archives_on_completion {
                self.dispatch_auto_extract_archive(task_id, final_path, cx);
            }
        }
    }

    pub(super) fn schedule_archive_shutdown_recheck(&mut self, cx: &mut Context<Self>) {
        if self.archive_shutdown_poll_scheduled {
            return;
        }
        self.archive_shutdown_poll_scheduled = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let Ok(keep_waiting) = this.update(cx, |application, cx| {
                    if application.has_pending_archive_extracts(cx) {
                        true
                    } else {
                        application.archive_shutdown_poll_scheduled = false;
                        application.evaluate_shutdown(&[], cx);
                        false
                    }
                }) else {
                    return;
                };
                if !keep_waiting {
                    return;
                }
            }
        })
        .detach();
    }
}

pub(crate) struct WorkerArchiveVerifyRequest {
    path: PathBuf,
    correlation_id: uuid::Uuid,
    reply: async_channel::Sender<ArchiveJobTerminal>,
}

pub(crate) struct WorkerArchiveVerifier {
    sender: async_channel::Sender<WorkerArchiveVerifyRequest>,
}

impl WorkerArchiveVerifier {
    pub(crate) fn channel() -> (
        async_channel::Sender<WorkerArchiveVerifyRequest>,
        async_channel::Receiver<WorkerArchiveVerifyRequest>,
    ) {
        async_channel::bounded(64)
    }

    pub(crate) fn new(sender: async_channel::Sender<WorkerArchiveVerifyRequest>) -> Self {
        Self { sender }
    }
}

pub(crate) fn dispatch_worker_archive_verify(request: WorkerArchiveVerifyRequest, cx: &mut App) {
    dispatch_silent_test_from_download(request.path, request.correlation_id, request.reply, cx);
}

fn archive_kind_label(kind: DownloadArchiveKind) -> &'static str {
    match kind {
        DownloadArchiveKind::Zip => "zip",
        DownloadArchiveKind::SevenZ => "7z",
        DownloadArchiveKind::Rar => "rar",
    }
}

pub(crate) fn map_worker_test_terminal(
    terminal: ArchiveJobTerminal,
) -> Result<DownloadArchiveVerifyOutcome, DownloadEngineError> {
    match terminal.outcome {
        ArchiveJobOutcome::Succeeded | ArchiveJobOutcome::SucceededWithWarnings => {
            Ok(DownloadArchiveVerifyOutcome::Verified)
        }
        ArchiveJobOutcome::Cancelled => match terminal.code.as_deref() {
            Some("password_required" | "wrong_password") => {
                Ok(DownloadArchiveVerifyOutcome::SkippedEncrypted)
            }
            _ => Ok(DownloadArchiveVerifyOutcome::SkippedUnsupported),
        },
        ArchiveJobOutcome::Failed | ArchiveJobOutcome::Rejected => match terminal.code.as_deref() {
            Some("password_required" | "wrong_password") => {
                Ok(DownloadArchiveVerifyOutcome::SkippedEncrypted)
            }
            Some(
                "unsupported_format"
                | "unsupported_operation"
                | "unsupported_encryption"
                | "worker_capability_mismatch"
                | "worker_unavailable"
                | "disconnected_before_start"
                | "disconnected"
                | "not_submitted"
                | "native_admission_rejected"
                | "stale_connection"
                | "invalid_request",
            ) => Ok(DownloadArchiveVerifyOutcome::SkippedUnsupported),
            Some(code @ ("io_failure" | "source_unavailable")) => Err(DownloadEngineError::Io(
                std::io::Error::other(code.to_owned()),
            )),
            other => Ok(DownloadArchiveVerifyOutcome::Corrupt {
                corrupt_span: None,
                message: other.unwrap_or("corrupt_archive").to_owned(),
            }),
        },
    }
}

impl nxtools_download::DownloadArchiveVerifier for WorkerArchiveVerifier {
    fn verify_archive<'a>(
        &'a self,
        path: &'a Path,
        format_hint: DownloadArchiveKind,
    ) -> ArchiveVerifyFuture<'a> {
        let path = path.to_path_buf();
        let sender = self.sender.clone();
        Box::pin(async move {
            let correlation_id = uuid::Uuid::new_v4();
            let started = Instant::now();
            tracing::info!(
                event = "download.archive_verify.started",
                %correlation_id,
                kind = archive_kind_label(format_hint),
                "starting archive integrity verification"
            );
            let outcome = match format_hint {
                DownloadArchiveKind::Zip => {
                    let result = tokio::task::spawn_blocking(move || {
                        nxtools_archive::ArchiveEngine::default()
                            .verify_archive(&path, &nxtools_archive::OperationControl::default())
                    })
                    .await
                    .map_err(|error| DownloadEngineError::Io(std::io::Error::other(error)))?;
                    match result {
                        Ok(nxtools_archive::ArchiveVerifyResult::Verified(_)) => {
                            Ok(DownloadArchiveVerifyOutcome::Verified)
                        }
                        Ok(nxtools_archive::ArchiveVerifyResult::SkippedEncrypted) => {
                            Ok(DownloadArchiveVerifyOutcome::SkippedEncrypted)
                        }
                        Ok(nxtools_archive::ArchiveVerifyResult::Corrupt { span, error }) => {
                            Ok(DownloadArchiveVerifyOutcome::Corrupt {
                                corrupt_span: span
                                    .map(|span| (span.start_byte, span.end_byte_inclusive)),
                                message: error.to_string(),
                            })
                        }
                        Err(nxtools_archive::ArchiveError::UnsupportedFormat) => {
                            Ok(DownloadArchiveVerifyOutcome::SkippedUnsupported)
                        }
                        Err(nxtools_archive::ArchiveError::IoFailure) => {
                            Err(DownloadEngineError::Io(std::io::Error::other(
                                nxtools_archive::ArchiveError::IoFailure.to_string(),
                            )))
                        }
                        Err(error) => Ok(DownloadArchiveVerifyOutcome::Corrupt {
                            corrupt_span: None,
                            message: error.to_string(),
                        }),
                    }
                }
                DownloadArchiveKind::SevenZ | DownloadArchiveKind::Rar => {
                    let (reply_tx, reply_rx) = async_channel::bounded(1);
                    if sender
                        .send(WorkerArchiveVerifyRequest {
                            path,
                            correlation_id,
                            reply: reply_tx,
                        })
                        .await
                        .is_err()
                    {
                        Ok(DownloadArchiveVerifyOutcome::SkippedUnsupported)
                    } else {
                        match reply_rx.recv().await {
                            Ok(terminal) => map_worker_test_terminal(terminal),
                            Err(_) => Ok(DownloadArchiveVerifyOutcome::SkippedUnsupported),
                        }
                    }
                }
            };
            tracing::info!(
                event = "download.archive_verify.finished",
                %correlation_id,
                kind = archive_kind_label(format_hint),
                success = outcome.is_ok(),
                elapsed_ms = started.elapsed().as_millis() as u64,
                "finished archive integrity verification"
            );
            outcome
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::main_window::download_page::{
        download_context_capabilities, download_context_menu_plan,
    };
    use gpui_kit::{TestAppContext, VisualTestContext};
    use nxtools_download::DownloadTask;

    fn completed_fixture(file_name: &str) -> DownloadEngineTask {
        let mut task = DownloadTask::new(
            DownloadRequest {
                source_url: format!("https://example.test/{file_name}"),
                save_directory: PathBuf::from(r"D:\Downloads"),
                save_directory_explicit: true,
                file_name: Some(file_name.to_owned()),
                headers: Vec::new(),
                cookie: None,
                referrer: None,
                source_page: None,
                certificate_policy: Default::default(),
                route_override: Default::default(),
                connection_limit: Some(1),
                speed_limit_bytes_per_second: None,
                expected_total_bytes: Some(2048),
                scheduled_at_unix_ms: None,
                adaptive_segment_policy: None,
                media: None,
                category_id: None,
                category_name: None,
                duplicate_strategy: nxtools_download::DownloadDuplicateStrategy::UseDefault,
            },
            RequestOrigin::Ui,
            100,
        );
        for status in [
            DownloadStatus::Probing,
            DownloadStatus::Waiting,
            DownloadStatus::Downloading,
            DownloadStatus::Finalizing,
            DownloadStatus::Completed,
        ] {
            task.transition_to(status, 200).expect("advance fixture");
        }
        DownloadEngineTask {
            task,
            probe: None,
            downloaded_bytes: 2048,
            total_bytes: Some(2048),
            error: None,
            final_path: Some(PathBuf::from(format!(r"D:\Downloads\{file_name}"))),
            temporary_path: None,
            queue_eligible: false,
            has_final_artifact: true,
            scheduled: false,
            waiting_for_space_bytes: None,
        }
    }

    #[test]
    fn p1_archive_extension_recognition_handles_compound_suffixes_and_rejects_binaries() {
        for valid in [
            r"D:\Downloads\release.zip",
            r"D:\Downloads\ARCHIVE.ZIP",
            r"D:\Downloads\bundle.7z",
            r"D:\Downloads\files.rar",
            r"D:\Downloads\source.tar",
            r"D:\Downloads\source.tar.gz",
            r"D:\Downloads\source.TAR.XZ",
            r"D:\Downloads\source.tar.bz2",
            r"D:\Downloads\source.tar.zst",
            r"D:\Downloads\pkg.tgz",
            r"D:\Downloads\pkg.txz",
            r"D:\Downloads\pkg.tbz2",
            r"D:\Downloads\log.gz",
            r"D:\Downloads\data.zst",
        ] {
            assert!(
                is_recognized_archive_path(Path::new(valid)),
                "expected archive path {valid} to be recognized"
            );
        }

        for rejected in [
            r"D:\Downloads\installer.exe",
            r"D:\Downloads\image.bin",
            r"D:\Downloads\document.pdf",
            r"D:\Downloads\archive.zip.nxtools-part",
            r"D:\Downloads\archive.tar.txt",
            r"D:\Downloads\README",
        ] {
            assert!(
                !is_recognized_archive_path(Path::new(rejected)),
                "expected non-archive path {rejected} to be rejected"
            );
        }
    }

    #[gpui_kit::test]
    fn p1_archive_context_menu_and_completion_window_gate_on_archive_format(
        cx: &mut TestAppContext,
    ) {
        let zip_task = completed_fixture("package.zip");
        let zip_id = zip_task.task.id();
        let zip_plan = download_context_menu_plan(
            &download_context_capabilities(std::slice::from_ref(&zip_task), &[zip_id]),
            1,
        );
        assert!(zip_plan.artifact);
        assert!(zip_plan.archive_artifact);

        let bin_task = completed_fixture("firmware.bin");
        let bin_id = bin_task.task.id();
        let bin_plan = download_context_menu_plan(
            &download_context_capabilities(std::slice::from_ref(&bin_task), &[bin_id]),
            1,
        );
        assert!(bin_plan.artifact);
        assert!(!bin_plan.archive_artifact);

        // Verify completed task window renders archive dropdown ONLY for recognized archives.
        cx.update(gpui_kit::init);
        cx.update(crate::theme::apply_component_theme);
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = DownloadEngine::open_in_memory().expect("engine");
        let notifications = cx.update(|cx| cx.new(|_| NotificationCenter::default()));
        let (platform, _endpoint) = nxtools_ipc::platform_bridge(16);
        let platform = Rc::new(platform);
        let application = cx.update(|cx| {
            let platform = platform.clone();
            cx.new(|cx| {
                DownloadApplication::new(
                    engine,
                    platform,
                    notifications,
                    DownloadRuntimeContext {
                        fallback_default_directory: dir.path().to_path_buf(),
                        config: AppConfig::default(),
                        config_path: dir.path().join("config.json"),
                        log_directory: dir.path().join("logs"),
                        database_path: dir.path().join("downloads.sqlite3"),
                        ffmpeg_install_directory: dir.path().join("ffmpeg"),
                    },
                    cx,
                )
            })
        });

        let open_window = |fixture: DownloadEngineTask, cx: &mut TestAppContext| {
            let app = application.clone();
            let plat = platform.clone();
            let id = fixture.task.id();
            cx.add_window(move |window, cx| {
                let view = cx.new(|_| {
                    task_window::DownloadTaskWindowView::new(
                        app,
                        plat,
                        id,
                        TaskWindowIdentity {
                            native_window_handle: 0,
                            generation: uuid::Uuid::new_v4(),
                        },
                        Some(fixture),
                        None,
                        false,
                    )
                });
                Root::new(view, window, cx)
            })
        };

        let zip_window = open_window(zip_task, cx);
        let mut zip_cx = VisualTestContext::from_window(zip_window.into(), cx);
        zip_cx.run_until_parked();
        assert!(
            zip_cx
                .debug_bounds("download-complete-archive-actions")
                .is_some(),
            "completed archive task window must display archive quick actions"
        );

        let bin_window = open_window(bin_task, cx);
        let mut bin_cx = VisualTestContext::from_window(bin_window.into(), cx);
        bin_cx.run_until_parked();
        assert!(
            bin_cx
                .debug_bounds("download-complete-archive-actions")
                .is_none(),
            "completed non-archive task window must not display archive actions"
        );
    }

    #[gpui_kit::test]
    fn p1_archive_auto_extract_respects_fullscreen_quiet_suppression(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let engine = DownloadEngine::open_in_memory().expect("engine");
        let notifications = cx.update(|cx| cx.new(|_| NotificationCenter::default()));
        let (platform, _endpoint) = nxtools_ipc::platform_bridge(16);
        let platform = Rc::new(platform);
        let mut config = AppConfig::default();
        config.download.auto_extract_archives_on_completion = true;
        let application = cx.update(|cx| {
            cx.new(|cx| {
                DownloadApplication::new(
                    engine,
                    platform,
                    notifications,
                    DownloadRuntimeContext {
                        fallback_default_directory: dir.path().to_path_buf(),
                        config,
                        config_path: dir.path().join("config.json"),
                        log_directory: dir.path().join("logs"),
                        database_path: dir.path().join("downloads.sqlite3"),
                        ffmpeg_install_directory: dir.path().join("ffmpeg"),
                    },
                    cx,
                )
            })
        });
        let task_id = DownloadTaskId::new();
        let archive_path = dir.path().join("bundle.tar.gz");
        let non_archive_path = dir.path().join("plain.bin");

        application.update(cx, |app, cx| {
            app.fullscreen_quiet = true;
            app.maybe_queue_auto_extract_archive(task_id, non_archive_path, cx);
            assert!(app.deferred_fullscreen_archive_extracts.is_empty());

            app.maybe_queue_auto_extract_archive(task_id, archive_path.clone(), cx);
            assert_eq!(app.deferred_fullscreen_archive_extracts.len(), 1);
            assert!(app.has_pending_archive_extracts(cx));

            // Duplicate deferral for the same task is ignored.
            app.maybe_queue_auto_extract_archive(task_id, archive_path, cx);
            assert_eq!(app.deferred_fullscreen_archive_extracts.len(), 1);
        });
    }
}
