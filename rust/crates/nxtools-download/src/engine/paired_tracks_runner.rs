use serde::{Deserialize, Serialize};

use super::*;
use crate::{DownloadSegmentTransferOutcome, DownloadSegmentTransferRequest};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PairedTrackCheckpoint {
    final_url: String,
    total_bytes: u64,
    validator: crate::ResourceValidator,
    downloaded_bytes: u64,
}

enum PairedTrackTransferOutcome {
    Completed { downloaded_bytes: u64 },
    Paused { downloaded_bytes: u64 },
    Cancelled,
}

pub(crate) fn paired_working_directory(
    request: &DownloadRequest,
    task_id: DownloadTaskId,
) -> PathBuf {
    request
        .save_directory
        .join(format!(".nxtools-paired-{}", task_id.as_uuid()))
}

pub(crate) fn remove_paired_owned_artifacts(
    request: &DownloadRequest,
    task_id: DownloadTaskId,
    temporary_path: Option<&Path>,
    correlation_id: uuid::Uuid,
    reason: &'static str,
    started_at: Instant,
) -> Result<(), std::io::Error> {
    let working_directory = paired_working_directory(request, task_id);
    if let Some(path) = temporary_path {
        remove_hls_artifact(
            path,
            "merge_temporary",
            false,
            task_id,
            correlation_id,
            reason,
            started_at,
        )?;
    }
    remove_hls_artifact(
        &working_directory,
        "paired_track_directory",
        true,
        task_id,
        correlation_id,
        reason,
        started_at,
    )?;
    Ok(())
}

fn build_track_request(
    base: &DownloadRequest,
    track: &crate::PairedTrackSource,
    working_directory: &Path,
    track_file_name: &str,
) -> DownloadRequest {
    DownloadRequest {
        source_url: track.source_url.clone(),
        save_directory: working_directory.to_path_buf(),
        save_directory_explicit: true,
        file_name: Some(track_file_name.to_owned()),
        headers: track.headers.clone(),
        cookie: track.cookie.clone(),
        referrer: track.referrer.clone(),
        source_page: base.source_page.clone(),
        certificate_policy: base.certificate_policy,
        route_override: Default::default(),
        connection_limit: Some(1),
        speed_limit_bytes_per_second: base.speed_limit_bytes_per_second,
        expected_total_bytes: track.expected_total_bytes,
        scheduled_at_unix_ms: None,
        adaptive_segment_policy: None,
        media: None,
        category_id: None,
        category_name: None,
        duplicate_strategy: base.duplicate_strategy,
    }
}

fn fallback_paired_file_name(
    request: &DownloadRequest,
    paired: &crate::PairedTracksDownloadRequest,
) -> String {
    if let Some(name) = request.file_name.as_deref()
        && !name.trim().is_empty()
    {
        return name.to_owned();
    }
    url::Url::parse(&paired.video.source_url)
        .ok()
        .and_then(|url| {
            Path::new(url.path())
                .file_stem()
                .map(|stem| format!("{}.mp4", stem.to_string_lossy()))
        })
        .unwrap_or_else(|| "video.mp4".into())
}

#[allow(clippy::too_many_arguments)]
async fn download_paired_track(
    inner: &Arc<DownloadEngineInner>,
    http: &HttpDownloadClient,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    base_request: &DownloadRequest,
    track: &crate::PairedTrackSource,
    label: &'static str,
    working_directory: &Path,
    control: &DownloadTransferControl,
    prior_completed_bytes: u64,
    estimated_total_bytes: Option<u64>,
) -> Result<PairedTrackTransferOutcome, DownloadEngineError> {
    let track_name = format!("{label}.track");
    let completed_path = working_directory.join(&track_name);
    match tokio::fs::metadata(&completed_path).await {
        Ok(metadata) if metadata.len() > 0 => {
            return Ok(PairedTrackTransferOutcome::Completed {
                downloaded_bytes: metadata.len(),
            });
        }
        Ok(_) => {
            remove_async_file_if_exists(&completed_path).await?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    let track_request = build_track_request(base_request, track, working_directory, &track_name);
    track_request.validate()?;

    let mut probe_attempt = 1_u32;
    let track_probe = loop {
        if let Some(directive) = hls_stop_directive(control) {
            return Ok(match directive {
                TransferDirective::Pause => PairedTrackTransferOutcome::Paused {
                    downloaded_bytes: 0,
                },
                TransferDirective::Cancel => PairedTrackTransferOutcome::Cancelled,
                TransferDirective::Running => unreachable!(),
            });
        }
        match http.probe(&track_request).await {
            Ok(probe) => break probe,
            Err(error) if should_retry_transfer(probe_attempt, &error) => {
                let delay = transfer_retry_delay(probe_attempt);
                warn!(
                    event = "download.paired_track_probe_retry.scheduled",
                    %correlation_id,
                    ?task_id,
                    track = label,
                    failed_attempt = probe_attempt,
                    delay_ms = delay.as_millis(),
                    error_kind = error.kind(),
                    "transient paired-track probe failure scheduled for retry"
                );
                probe_attempt += 1;
                let _ = control.wait_for_stop_or_timeout(delay).await;
            }
            Err(error) => return Err(error.into()),
        }
    };

    let part_path = working_directory.join(format!("{label}.part"));
    let checkpoint_path = working_directory.join(format!("{label}.plan.json"));

    if track_probe.supports_ranges
        && let Some(total_bytes) = track_probe.total_bytes.filter(|bytes| *bytes > 0)
    {
        let existing_checkpoint = tokio::fs::read(&checkpoint_path)
            .await
            .ok()
            .and_then(|bytes| serde_json::from_slice::<PairedTrackCheckpoint>(&bytes).ok());
        let (artifact, mut resume_offset) = match existing_checkpoint {
            Some(checkpoint)
                if checkpoint.total_bytes == total_bytes
                    && checkpoint.validator == track_probe.validator
                    && checkpoint.downloaded_bytes <= total_bytes =>
            {
                match SegmentedArtifact::open_existing(&part_path, total_bytes).await {
                    Ok(artifact) => (artifact, checkpoint.downloaded_bytes),
                    Err(_) => {
                        let _ = remove_async_file_if_exists(&part_path).await;
                        (
                            SegmentedArtifact::create(&part_path, total_bytes)
                                .await
                                .map_err(HttpDownloadError::from)?,
                            0,
                        )
                    }
                }
            }
            _ => {
                let _ = remove_async_file_if_exists(&part_path).await;
                (
                    SegmentedArtifact::create(&part_path, total_bytes)
                        .await
                        .map_err(HttpDownloadError::from)?,
                    0,
                )
            }
        };

        let segment_control = DownloadSegmentTransferControl::new(control.clone());
        let mut attempt = 1_u32;
        loop {
            if resume_offset >= total_bytes {
                artifact
                    .sync_data()
                    .await
                    .map_err(HttpDownloadError::from)?;
                tokio::fs::rename(&part_path, &completed_path).await?;
                let _ = remove_async_file_if_exists(&checkpoint_path).await;
                return Ok(PairedTrackTransferOutcome::Completed {
                    downloaded_bytes: total_bytes,
                });
            }
            let segment = DownloadSegment::new(
                0,
                0,
                total_bytes - 1,
                resume_offset,
                DownloadSegmentState::Active,
            )?;
            let mut transfer_req = DownloadSegmentTransferRequest::new(
                DownloadTransferContext::new(task_id, correlation_id),
                &track_request,
                &track_probe,
                &segment,
                &artifact,
                &segment_control,
            );
            if resume_offset > 0 && track_probe.validator.if_range().is_some() {
                transfer_req = transfer_req.with_resume_validator();
            }
            let latest_downloaded = Arc::new(AtomicU64::new(resume_offset));
            let progress_downloaded = Arc::clone(&latest_downloaded);
            let outcome = http
                .download_segment(transfer_req, move |progress| {
                    progress_downloaded.store(progress.downloaded_bytes, Ordering::Release);
                    publish_transfer_progress(
                        inner,
                        task_id,
                        prior_completed_bytes.saturating_add(progress.downloaded_bytes),
                        estimated_total_bytes,
                        1,
                        None,
                        None,
                    );
                })
                .await;
            match outcome {
                Ok(DownloadSegmentTransferOutcome::Completed { .. }) => {
                    artifact
                        .sync_data()
                        .await
                        .map_err(HttpDownloadError::from)?;
                    tokio::fs::rename(&part_path, &completed_path).await?;
                    let _ = remove_async_file_if_exists(&checkpoint_path).await;
                    return Ok(PairedTrackTransferOutcome::Completed {
                        downloaded_bytes: total_bytes,
                    });
                }
                Ok(DownloadSegmentTransferOutcome::Paused { downloaded_bytes }) => {
                    artifact
                        .sync_data()
                        .await
                        .map_err(HttpDownloadError::from)?;
                    let checkpoint = PairedTrackCheckpoint {
                        final_url: track_probe.final_url.clone(),
                        total_bytes,
                        validator: track_probe.validator.clone(),
                        downloaded_bytes,
                    };
                    if let Ok(encoded) = serde_json::to_vec(&checkpoint) {
                        let _ = tokio::fs::write(&checkpoint_path, encoded).await;
                    }
                    return Ok(PairedTrackTransferOutcome::Paused { downloaded_bytes });
                }
                Ok(DownloadSegmentTransferOutcome::Cancelled { .. }) => {
                    let _ = remove_async_file_if_exists(&part_path).await;
                    let _ = remove_async_file_if_exists(&checkpoint_path).await;
                    return Ok(PairedTrackTransferOutcome::Cancelled);
                }
                Ok(DownloadSegmentTransferOutcome::Rebalanced { downloaded_bytes }) => {
                    resume_offset = downloaded_bytes;
                }
                Err(error) if should_retry_transfer(attempt, &error) => {
                    let persisted_len = tokio::fs::metadata(&part_path)
                        .await
                        .map(|metadata| metadata.len())
                        .unwrap_or(0);
                    let progressed = latest_downloaded
                        .load(Ordering::Acquire)
                        .min(persisted_len)
                        .min(total_bytes.saturating_sub(1));
                    if progressed > resume_offset {
                        resume_offset = progressed;
                    }
                    let delay = transfer_retry_delay(attempt);
                    warn!(
                        event = "download.paired_track_retry.scheduled",
                        %correlation_id,
                        ?task_id,
                        track = label,
                        failed_attempt = attempt,
                        delay_ms = delay.as_millis(),
                        error_kind = error.kind(),
                        "transient paired-track segment failure scheduled for retry"
                    );
                    attempt += 1;
                    let _ = control.wait_for_stop_or_timeout(delay).await;
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    // Single-stream fallback when track does not support ranges or lacks Content-Length.
    let mut attempt = 1_u32;
    loop {
        let _ = remove_async_file_if_exists(&part_path).await;
        match http
            .prepare_download(
                &track_request,
                &track_probe,
                task_id,
                control,
                Some(&part_path),
                |progress| {
                    publish_transfer_progress(
                        inner,
                        task_id,
                        prior_completed_bytes.saturating_add(progress.downloaded_bytes),
                        estimated_total_bytes,
                        1,
                        None,
                        None,
                    );
                },
            )
            .await
        {
            Ok(PreparedDownloadOutcome::Ready(ready)) => {
                tokio::fs::rename(&ready.temporary_path, &completed_path).await?;
                return Ok(PairedTrackTransferOutcome::Completed {
                    downloaded_bytes: ready.downloaded_bytes,
                });
            }
            Ok(PreparedDownloadOutcome::Paused { .. }) => {
                let _ = remove_async_file_if_exists(&part_path).await;
                return Ok(PairedTrackTransferOutcome::Paused {
                    downloaded_bytes: 0,
                });
            }
            Ok(PreparedDownloadOutcome::Cancelled { .. }) => {
                let _ = remove_async_file_if_exists(&part_path).await;
                return Ok(PairedTrackTransferOutcome::Cancelled);
            }
            Err(error) if should_retry_transfer(attempt, &error) => {
                let delay = transfer_retry_delay(attempt);
                attempt += 1;
                let _ = control.wait_for_stop_or_timeout(delay).await;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

pub(crate) async fn run_paired_tracks_task(
    inner: Arc<DownloadEngineInner>,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    request: &DownloadRequest,
    paired: &crate::PairedTracksDownloadRequest,
    http: &HttpDownloadClient,
) -> Result<(), DownloadEngineError> {
    let started_at = Instant::now();
    let fallback_name = fallback_paired_file_name(request, paired);
    let estimated_total_bytes = match (
        paired.video.expected_total_bytes,
        paired.audio.expected_total_bytes,
    ) {
        (Some(v), Some(a)) => v.checked_add(a),
        _ => request.expected_total_bytes,
    };
    let mut probe = DownloadProbe {
        final_url: paired.video.source_url.clone(),
        file_name: Some(fallback_name),
        total_bytes: estimated_total_bytes,
        supports_ranges: false,
        content_type: Some("video/mp4".into()),
        validator: crate::ResourceValidator::default(),
        media: None,
        resolution: None,
        server_observation: None,
    };
    let (derived_temporary, final_path) =
        HttpDownloadClient::artifact_paths(request, &probe, task_id)?;
    let temporary_path = inner
        .lock_tasks()?
        .get(&task_id)
        .ok_or(DownloadEngineError::TaskNotFound(task_id))?
        .transfer
        .temporary_path
        .clone()
        .unwrap_or(derived_temporary);
    tokio::fs::create_dir_all(&request.save_directory).await?;
    if tokio::fs::try_exists(&final_path).await? {
        return Err(HttpDownloadError::DestinationExists(final_path).into());
    }
    let working_directory = paired_working_directory(request, task_id);
    tokio::fs::create_dir_all(&working_directory).await?;

    let control = {
        let mut tasks = inner.lock_tasks()?;
        let state = tasks
            .get_mut(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        state.transfer.probe = Some(probe.clone());
        state.transfer.temporary_path = Some(temporary_path.clone());
        state.transfer.final_path = Some(final_path.clone());
        state.transfer.final_committed = false;
        if state.task.status() == DownloadStatus::Probing {
            state
                .task
                .transition_to(DownloadStatus::Waiting, now_unix_ms())?;
        }
        state
            .task
            .transition_to(DownloadStatus::Downloading, now_unix_ms())?;
        state.last_progress_event = None;
        state.transfer_rate = Some(TransferRateSampler::new(0, Instant::now()));
        let control = state
            .control
            .clone()
            .ok_or(DownloadEngineError::MissingTransferControl(task_id))?;
        inner.persist(state)?;
        inner.emit(DownloadEvent::TaskChanged {
            task: Box::new(state.task.clone()),
        });
        control
    };
    info!(
        event = "download.paired_tracks.started",
        %correlation_id,
        ?task_id,
        estimated_total_bytes,
        "paired video and audio tracks transfer started"
    );

    let video_bytes = match download_paired_track(
        &inner,
        http,
        task_id,
        correlation_id,
        request,
        &paired.video,
        "video",
        &working_directory,
        &control,
        0,
        estimated_total_bytes,
    )
    .await?
    {
        PairedTrackTransferOutcome::Completed { downloaded_bytes } => downloaded_bytes,
        PairedTrackTransferOutcome::Paused { downloaded_bytes } => {
            transition_transfer_to_terminal(
                &inner,
                task_id,
                DownloadStatus::Paused,
                downloaded_bytes,
            )?;
            return Ok(());
        }
        PairedTrackTransferOutcome::Cancelled => {
            let _ = remove_async_file_if_exists(&temporary_path).await;
            let _ = tokio::fs::remove_dir_all(&working_directory).await;
            transition_transfer_to_terminal(&inner, task_id, DownloadStatus::Cancelled, 0)?;
            return Ok(());
        }
    };

    let audio_bytes = match download_paired_track(
        &inner,
        http,
        task_id,
        correlation_id,
        request,
        &paired.audio,
        "audio",
        &working_directory,
        &control,
        video_bytes,
        estimated_total_bytes,
    )
    .await?
    {
        PairedTrackTransferOutcome::Completed { downloaded_bytes } => downloaded_bytes,
        PairedTrackTransferOutcome::Paused { downloaded_bytes } => {
            transition_transfer_to_terminal(
                &inner,
                task_id,
                DownloadStatus::Paused,
                video_bytes.saturating_add(downloaded_bytes),
            )?;
            return Ok(());
        }
        PairedTrackTransferOutcome::Cancelled => {
            let _ = remove_async_file_if_exists(&temporary_path).await;
            let _ = tokio::fs::remove_dir_all(&working_directory).await;
            transition_transfer_to_terminal(
                &inner,
                task_id,
                DownloadStatus::Cancelled,
                video_bytes,
            )?;
            return Ok(());
        }
    };

    let mut total_downloaded_bytes = video_bytes.saturating_add(audio_bytes);
    let mut paused = false;
    let mut cancelled = false;
    {
        let mut tasks = inner.lock_tasks()?;
        let state = tasks
            .get_mut(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        match hls_stop_directive(&control) {
            Some(TransferDirective::Pause) => paused = true,
            Some(TransferDirective::Cancel) => cancelled = true,
            Some(TransferDirective::Running) | None => {
                state.transfer.downloaded_bytes = total_downloaded_bytes;
                probe.total_bytes = Some(total_downloaded_bytes);
                state.transfer.probe = Some(probe);
                state
                    .task
                    .transition_to(DownloadStatus::Finalizing, now_unix_ms())?;
                inner.persist(state)?;
                inner.emit(DownloadEvent::TaskChanged {
                    task: Box::new(state.task.clone()),
                });
            }
        }
    }

    if !paused && !cancelled {
        let configured_ffmpeg = inner
            .ffmpeg_executable
            .lock()
            .map_err(|_| DownloadEngineError::LockPoisoned)?
            .clone();
        let ffmpeg_resolution =
            crate::media::resolve_ffmpeg_executable(configured_ffmpeg.as_deref())
                .ok_or(DownloadEngineError::FfmpegUnavailable)?;
        match crate::media::detect_ffmpeg_version(&ffmpeg_resolution.executable, &control).await {
            Ok(crate::media::MediaProcessOutcome::Completed) => {}
            Ok(crate::media::MediaProcessOutcome::Paused) => paused = true,
            Ok(crate::media::MediaProcessOutcome::Cancelled) => cancelled = true,
            Err(error) => return Err(DownloadEngineError::media_process(error)),
        }
        if !paused && !cancelled {
            let video_track_path = working_directory.join("video.track");
            let audio_track_path = working_directory.join("audio.track");
            publish_finishing_progress(
                &inner,
                task_id,
                DownloadFinishingProgress {
                    stage: DownloadFinishingStage::Muxing,
                    completed: 0,
                    total: None,
                },
                true,
            );
            info!(
                event = "download.paired_finalize.stage",
                %correlation_id,
                ?task_id,
                stage = "muxing",
                "paired tracks finalization stage changed"
            );
            let mux_inner = inner.clone();
            match crate::media::mux_dash_tracks(
                &ffmpeg_resolution.executable,
                &video_track_path,
                &audio_track_path,
                &temporary_path,
                &control,
                move |micros, force| {
                    publish_finishing_progress(
                        &mux_inner,
                        task_id,
                        DownloadFinishingProgress {
                            stage: DownloadFinishingStage::Muxing,
                            completed: micros,
                            total: None,
                        },
                        force,
                    )
                },
            )
            .await
            {
                Ok(crate::media::MediaProcessOutcome::Completed) => {
                    total_downloaded_bytes = tokio::fs::metadata(&temporary_path).await?.len();
                }
                Ok(crate::media::MediaProcessOutcome::Paused) => paused = true,
                Ok(crate::media::MediaProcessOutcome::Cancelled) => cancelled = true,
                Err(error) => {
                    let _ = remove_async_file_if_exists(&temporary_path).await;
                    warn!(
                        event = "download.paired_finalize.failed",
                        %correlation_id,
                        ?task_id,
                        error_kind = error.kind(),
                        exit_code = error.exit_code(),
                        native_error_code = error.native_error_code(),
                        elapsed_ms = started_at.elapsed().as_millis(),
                        "paired tracks FFmpeg stream-copy mux failed"
                    );
                    return Err(DownloadEngineError::media_process(error));
                }
            }
        }
    }

    if paused {
        let _ = remove_async_file_if_exists(&temporary_path).await;
        transition_transfer_to_terminal(
            &inner,
            task_id,
            DownloadStatus::Paused,
            total_downloaded_bytes,
        )?;
        return Ok(());
    }
    if cancelled {
        let _ = remove_async_file_if_exists(&temporary_path).await;
        let _ = tokio::fs::remove_dir_all(&working_directory).await;
        transition_transfer_to_terminal(
            &inner,
            task_id,
            DownloadStatus::Cancelled,
            total_downloaded_bytes,
        )?;
        return Ok(());
    }

    publish_finishing_progress(
        &inner,
        task_id,
        DownloadFinishingProgress {
            stage: DownloadFinishingStage::Publishing,
            completed: 0,
            total: None,
        },
        true,
    );
    let final_path = {
        let mut tasks = inner.lock_tasks()?;
        let state = tasks
            .get_mut(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        let resolved = super::task_mutation::resolve_commit_final_path(state, final_path);
        state.transfer.final_path = Some(resolved.clone());
        inner.persist(state)?;
        resolved
    };
    http.commit_prepared(PreparedDownload {
        temporary_path,
        final_path,
        downloaded_bytes: total_downloaded_bytes,
    })
    .await?;
    commit_completed_state(&inner, task_id)?;
    let _ = tokio::fs::remove_dir_all(&working_directory).await;
    info!(
        event = "download.paired_tracks.completed",
        %correlation_id,
        ?task_id,
        downloaded_bytes = total_downloaded_bytes,
        elapsed_ms = started_at.elapsed().as_millis(),
        "paired video and audio tracks download completed"
    );
    Ok(())
}
