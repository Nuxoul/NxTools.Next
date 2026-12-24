// Task dispatch and range-based transfer: the worker spawn, single-stream
// runner, segmented runner with dynamic rebalance, initial/resume plan
// construction, checkpointing and the shared retry policy.
use super::*;

pub(crate) fn spawn_download_worker(
    inner: Arc<DownloadEngineInner>,
    queue_id: String,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
) -> Result<(), DownloadEngineError> {
    let owner = Arc::clone(&inner);
    owner.spawn_owned_worker(async move {
        let started_at = Instant::now();
        let (certificate_policy, route_override) = inner
            .lock_tasks()
            .ok()
            .and_then(|tasks| {
                tasks.get(&task_id).map(|state| {
                    let req = state.task.request();
                    (req.certificate_policy, req.route_override)
                })
            })
            .unwrap_or_default();
        let http = inner.http_for_operation_for_route(certificate_policy, route_override);
        let (proxy_mode, proxy_source) =
            http.as_ref().map_or(("unavailable", "policy"), |client| {
                (
                    proxy_mode_name(client.network_proxy_mode()),
                    client.network_proxy_source(),
                )
            });
        let diagnostics = DownloadAttemptDiagnostics {
            proxy_mode,
            proxy_source,
            certificate_policy,
        };
        info!(
            event = "download.task.attempt_started",
            %correlation_id,
            ?task_id,
            proxy_mode,
            proxy_source,
            certificate_policy = certificate_policy_name(certificate_policy),
            "download task attempt started"
        );
        let result = match http {
            Ok(http) => run_task(Arc::clone(&inner), task_id, correlation_id, http).await,
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => {
                let outcome = inner
                    .lock_tasks()
                    .ok()
                    .and_then(|tasks| tasks.get(&task_id).map(|state| state.task.status()))
                    .map(download_terminal_name)
                    .unwrap_or("unknown");
                info!(
                    event = "download.task.attempt_completed",
                    %correlation_id,
                    ?task_id,
                    proxy_mode = diagnostics.proxy_mode,
                    proxy_source = diagnostics.proxy_source,
                    certificate_policy = certificate_policy_name(certificate_policy),
                    outcome,
                    elapsed_ms = started_at.elapsed().as_millis(),
                    "download task attempt reached its non-failure terminal"
                );
            }
            Err(error) => {
                record_failure(
                    &inner,
                    task_id,
                    correlation_id,
                    started_at.elapsed(),
                    diagnostics,
                    error,
                );
            }
        }
        let engine = DownloadEngine {
            inner: Arc::clone(&inner),
        };
        // Refilling blocks on the scheduler gate, SQLite and volume enumeration, so it must not
        // occupy a runtime thread. The worker joins it: a drain covers the refill and its panic.
        tokio::task::spawn_blocking(move || {
            if let Err(error) = engine.schedule_queue(&queue_id, correlation_id) {
                warn!(
                    event = "download.queue.refill_failed",
                    %correlation_id,
                    ?task_id,
                    queue_id,
                    error = %error,
                    "download queue could not refill a released slot"
                );
            }
            engine.schedule_queues_with_space_waiters(&queue_id, correlation_id);
        })
        .await
        .unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic()));
    })
}

const MAX_ARCHIVE_REPAIR_ATTEMPTS: u8 = 1;

pub(crate) async fn run_task(
    inner: Arc<DownloadEngineInner>,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    http: HttpDownloadClient,
) -> Result<(), DownloadEngineError> {
    // `spawn_download_worker` freezes one route before entering this attempt. Every probe,
    // fragment and retry below shares this client and cannot re-snapshot a settings change.
    let http = http.with_fresh_operation_session(correlation_id);
    let request = {
        let tasks = inner.lock_tasks()?;
        tasks
            .get(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?
            .task
            .request()
            .clone()
    };
    let prepared = {
        let tasks = inner.lock_tasks()?;
        let state = tasks
            .get(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        state.transfer.prepared_size_bytes.map(|size| {
            (
                size,
                state.transfer.temporary_path.clone(),
                state.transfer.final_path.clone(),
                state.transfer.downloaded_bytes,
                state.transfer.probe.clone(),
                state.control.clone(),
            )
        })
    };
    if let Some((size, source, target, downloaded_bytes, stored_probe, control)) = prepared {
        let source = source.ok_or(DownloadEngineError::MissingTemporaryPath(task_id))?;
        let target = target.ok_or(DownloadEngineError::MissingTemporaryPath(task_id))?;
        let control = control.ok_or(DownloadEngineError::MissingTransferControl(task_id))?;
        let observed = match tokio::fs::metadata(&source).await {
            Ok(meta) => Some(meta.len()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let mut ready_to_commit = false;
        match observed {
            None => {
                inner.store.clear_transfer_plan(task_id)?;
                {
                    let mut tasks = inner.lock_tasks()?;
                    let state = tasks
                        .get_mut(&task_id)
                        .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
                    state.transfer.prepared_size_bytes = None;
                    state.transfer.downloaded_bytes = 0;
                    inner.persist(state)?;
                }
                info!(
                    event = "download.recovery.prepared_resumed",
                    %correlation_id,
                    ?task_id,
                    reason = "prepared_part_missing",
                    expected_bytes = size,
                    "prepared .part artifact missing on retry; restarting transfer"
                );
            }
            Some(observed_len) if observed_len < size => {
                if let Some(plan) = inner.store.load_transfer_plan(task_id)?
                    && let Some(total_bytes) = plan.total_bytes()
                {
                    let mut clamped_segments = Vec::with_capacity(plan.segments().len());
                    let mut resumed_bytes = 0_u64;
                    for segment in plan.segments() {
                        let max_by_file = observed_len
                            .saturating_sub(segment.start_byte())
                            .min(segment.len());
                        let new_downloaded = segment.downloaded_bytes().min(max_by_file);
                        let new_state = if new_downloaded == segment.len() {
                            DownloadSegmentState::Completed
                        } else {
                            DownloadSegmentState::Waiting
                        };
                        resumed_bytes += new_downloaded;
                        clamped_segments.push(DownloadSegment::new(
                            segment.index(),
                            segment.start_byte(),
                            segment.end_byte(),
                            new_downloaded,
                            new_state,
                        )?);
                    }
                    let clamped_plan = TransferPlan::new(
                        plan.protocol(),
                        plan.final_url().to_owned(),
                        plan.total_bytes(),
                        plan.supports_ranges(),
                        plan.validator().clone(),
                        clamped_segments,
                    )?;
                    inner.store.save_transfer_plan(task_id, &clamped_plan)?;
                    let realloc_path = source.clone();
                    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                        let file = std::fs::OpenOptions::new()
                            .write(true)
                            .open(&realloc_path)?;
                        file.set_len(total_bytes)?;
                        file.sync_all()?;
                        Ok(())
                    })
                    .await
                    .map_err(|error| DownloadEngineError::Io(std::io::Error::other(error)))??;
                    {
                        let mut tasks = inner.lock_tasks()?;
                        let state = tasks
                            .get_mut(&task_id)
                            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
                        state.transfer.prepared_size_bytes = None;
                        state.transfer.downloaded_bytes = resumed_bytes;
                        inner.persist(state)?;
                    }
                    info!(
                        event = "download.recovery.prepared_resumed",
                        %correlation_id,
                        ?task_id,
                        reason = "prepared_part_truncated_segmented",
                        observed_bytes = observed_len,
                        expected_bytes = size,
                        resumed_bytes,
                        "truncated segmented .part recovered and re-preallocated for resume"
                    );
                } else {
                    {
                        let mut tasks = inner.lock_tasks()?;
                        let state = tasks
                            .get_mut(&task_id)
                            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
                        state.transfer.prepared_size_bytes = None;
                        state.transfer.downloaded_bytes = 0;
                        inner.persist(state)?;
                    }
                    info!(
                        event = "download.recovery.prepared_resumed",
                        %correlation_id,
                        ?task_id,
                        reason = "prepared_part_truncated_single_stream",
                        observed_bytes = observed_len,
                        expected_bytes = size,
                        "truncated single-stream .part reset for fresh download"
                    );
                }
            }
            Some(observed_len) if observed_len > size => {
                return Err(HttpDownloadError::LengthMismatch {
                    expected_bytes: size,
                    downloaded_bytes: observed_len,
                }
                .into());
            }
            Some(_) => {
                ready_to_commit = true;
            }
        }
        if ready_to_commit {
            if let Some(stop) = hls_stop_directive(&control) {
                if stop == TransferDirective::Cancel {
                    match request.media.as_ref() {
                        Some(DownloadRequestMedia::Hls(_)) => {
                            remove_hls_owned_artifacts(
                                &request,
                                task_id,
                                Some(&source),
                                correlation_id,
                                "cancelled",
                                Instant::now(),
                            )?;
                            inner.store.clear_hls_transfer_plan(task_id)?;
                        }
                        Some(DownloadRequestMedia::Dash(_)) => {
                            remove_dash_owned_artifacts(
                                &request,
                                task_id,
                                Some(&source),
                                correlation_id,
                                "cancelled",
                                Instant::now(),
                            )?;
                            inner.store.clear_dash_transfer_plan(task_id)?;
                        }
                        Some(DownloadRequestMedia::PairedTracks(_)) => {
                            remove_paired_owned_artifacts(
                                &request,
                                task_id,
                                Some(&source),
                                correlation_id,
                                "cancelled",
                                Instant::now(),
                            )?;
                        }
                        Some(DownloadRequestMedia::RemoteZip(_)) | None => {
                            remove_path_if_exists(&source)?
                        }
                    }
                }
                let mut tasks = inner.lock_tasks()?;
                let state = tasks
                    .get_mut(&task_id)
                    .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
                state.task.transition_to(
                    if stop == TransferDirective::Pause {
                        DownloadStatus::Paused
                    } else {
                        DownloadStatus::Cancelled
                    },
                    now_unix_ms(),
                )?;
                if stop == TransferDirective::Cancel {
                    state.transfer.prepared_size_bytes = None;
                }
                state.control = None;
                inner.persist(state)?;
                let task = Box::new(state.task.clone());
                drop(tasks);
                inner.emit(DownloadEvent::TaskChanged { task });
                return Ok(());
            }
            let target = {
                let mut tasks = inner.lock_tasks()?;
                let state = tasks
                    .get_mut(&task_id)
                    .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
                let resolved_target =
                    super::task_mutation::resolve_commit_final_path(state, target);
                state.transfer.final_path = Some(resolved_target.clone());
                state
                    .task
                    .transition_to(DownloadStatus::Downloading, now_unix_ms())?;
                state
                    .task
                    .transition_to(DownloadStatus::Finalizing, now_unix_ms())?;
                inner.persist(state)?;
                let task = Box::new(state.task.clone());
                drop(tasks);
                inner.emit(DownloadEvent::TaskChanged { task });
                resolved_target
            };
            if request.media.is_none() {
                let file_name_hint = request
                    .file_name
                    .as_deref()
                    .or_else(|| target.file_name().and_then(|name| name.to_str()));
                if let Some(archive_kind) = detect_archive_kind(&source, file_name_hint).await? {
                    match verify_prepared_archive(
                        &inner,
                        task_id,
                        correlation_id,
                        &source,
                        archive_kind,
                    )
                    .await?
                    {
                        DownloadArchiveVerifyOutcome::Verified
                        | DownloadArchiveVerifyOutcome::SkippedEncrypted
                        | DownloadArchiveVerifyOutcome::SkippedUnsupported => {}
                        DownloadArchiveVerifyOutcome::Corrupt {
                            corrupt_span,
                            message,
                        } => {
                            if archive_kind == DownloadArchiveKind::Zip
                                && let Some((span_start, span_end_inclusive)) = corrupt_span
                                && let Some(plan) = inner.store.load_transfer_plan(task_id)?
                                && plan.supports_ranges()
                                && let Some(stored_probe) = stored_probe
                                && stored_probe.supports_ranges
                                && try_trigger_zip_segment_repair(
                                    &inner,
                                    task_id,
                                    correlation_id,
                                    &plan,
                                    span_start,
                                    span_end_inclusive,
                                    1,
                                )?
                            {
                                return run_segmented_task_with_repair(
                                    &inner,
                                    task_id,
                                    correlation_id,
                                    &request,
                                    &stored_probe,
                                    &control,
                                    &http,
                                    source,
                                    target,
                                    1,
                                )
                                .await;
                            }
                            return Err(DownloadEngineError::ArchiveCorrupt(message));
                        }
                    }
                }
            }
            http.commit_prepared(PreparedDownload {
                temporary_path: source,
                final_path: target,
                downloaded_bytes,
            })
            .await?;
            commit_completed_state(&inner, task_id)?;
            if let Some(media) = request.media.as_ref() {
                let working_and_clear = match media {
                    DownloadRequestMedia::Hls(_) => {
                        Some((hls_working_directory(&request, task_id), Some(true)))
                    }
                    DownloadRequestMedia::Dash(_) => {
                        Some((dash_working_directory(&request, task_id), Some(false)))
                    }
                    DownloadRequestMedia::PairedTracks(_) => {
                        Some((paired_working_directory(&request, task_id), None))
                    }
                    DownloadRequestMedia::RemoteZip(_) => None,
                };
                if let Some((working, clear)) = working_and_clear {
                    let removed = match tokio::fs::remove_dir_all(&working).await {
                        Ok(()) => true,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
                        Err(error) => {
                            warn!(event = "download.prepared_cleanup.failed", %correlation_id, ?task_id,
                            native_error_code = error.raw_os_error(), "prepared media staging cleanup failed");
                            false
                        }
                    };
                    if removed && let Some(is_hls) = clear {
                        let plan = if is_hls {
                            inner.store.clear_hls_transfer_plan(task_id)
                        } else {
                            inner.store.clear_dash_transfer_plan(task_id)
                        };
                        if let Err(_error) = plan {
                            warn!(event = "download.prepared_cleanup.failed", %correlation_id, ?task_id,
                                error_kind = "storage", "prepared media plan cleanup failed");
                        }
                    }
                }
            }
            info!(event = "download.prepared_commit.completed", %correlation_id, ?task_id,
                prepared_bytes = size, "retained prepared artifact published");
            return Ok(());
        }
    }

    if let Some(DownloadRequestMedia::Hls(hls)) = request.media.as_ref() {
        return run_hls_task(
            Arc::clone(&inner),
            task_id,
            correlation_id,
            &request,
            hls,
            &http,
        )
        .await;
    }
    if let Some(DownloadRequestMedia::Dash(dash)) = request.media.as_ref() {
        return run_dash_task(
            Arc::clone(&inner),
            task_id,
            correlation_id,
            &request,
            dash,
            &http,
        )
        .await;
    }
    if let Some(DownloadRequestMedia::PairedTracks(paired)) = request.media.as_ref() {
        return run_paired_tracks_task(
            Arc::clone(&inner),
            task_id,
            correlation_id,
            &request,
            paired,
            &http,
        )
        .await;
    }
    if let Some(DownloadRequestMedia::RemoteZip(remote_zip)) = request.media.as_ref() {
        return run_remote_zip_task(
            Arc::clone(&inner),
            task_id,
            correlation_id,
            &request,
            remote_zip,
            &http,
        )
        .await;
    }
    let (can_reuse_recent_probe, skip_probe) = {
        let tasks = inner.lock_tasks()?;
        tasks.get(&task_id).map_or((false, false), |state| {
            let fresh = state.transfer.probe.is_none()
                && state.transfer.downloaded_bytes == 0
                && state.transfer.temporary_path.is_none();
            let skip = state.task.skip_probe() && fresh;
            (fresh, skip)
        })
    };
    let probe_started_at = Instant::now();
    let (probe, probe_reused, probe_skipped) = if skip_probe {
        info!(
            event = "download.probe.skipped",
            %correlation_id,
            ?task_id,
            proxy_mode = proxy_mode_name(http.network_proxy_mode()),
            proxy_source = http.network_proxy_source(),
            certificate_policy = certificate_policy_name(http.certificate_policy()),
            reason = "skip_probe_direct",
            "skipping HTTP probe and entering single-stream GET directly"
        );
        (
            DownloadProbe {
                final_url: request.source_url.clone(),
                file_name: request.file_name.clone(),
                total_bytes: request.expected_total_bytes,
                supports_ranges: false,
                content_type: None,
                validator: crate::ResourceValidator::default(),
                media: None,
                resolution: None,
                server_observation: None,
            },
            false,
            true,
        )
    } else if can_reuse_recent_probe
        && let Some(cached) = inner.take_recent_probe(&request, http.connection_scope())
    {
        (cached, true, false)
    } else {
        info!(
            event = "download.probe.started",
            %correlation_id,
            ?task_id,
            proxy_mode = proxy_mode_name(http.network_proxy_mode()),
            proxy_source = http.network_proxy_source(),
            certificate_policy = certificate_policy_name(http.certificate_policy()),
            requested_connections = request.connection_limit.unwrap_or(1),
            "download resource probe started"
        );
        match http.probe(&request).await {
            Ok(probe) => (probe, false, false),
            Err(error) => {
                warn!(
                    event = "download.probe.failed",
                    %correlation_id,
                    ?task_id,
                    proxy_mode = proxy_mode_name(http.network_proxy_mode()),
                    proxy_source = http.network_proxy_source(),
                    certificate_policy = certificate_policy_name(http.certificate_policy()),
                    error_kind = error.kind(),
                    native_error_code = error.io_error().and_then(std::io::Error::raw_os_error),
                    elapsed_ms = probe_started_at.elapsed().as_millis(),
                    "download resource probe failed"
                );
                return Err(error.into());
            }
        }
    };
    let media_kind = match probe.media.as_ref() {
        Some(crate::DownloadMediaProbe::Hls(_)) => "hls",
        Some(crate::DownloadMediaProbe::Dash(_)) => "dash",
        None => "ordinary",
    };
    let (variant_count, video_track_count, audio_track_count) = match probe.media.as_ref() {
        Some(crate::DownloadMediaProbe::Hls(hls)) => (hls.variants.len(), 0, 0),
        Some(crate::DownloadMediaProbe::Dash(dash)) => {
            (0, dash.video_tracks.len(), dash.audio_tracks.len())
        }
        None => (0, 0, 0),
    };
    let validator_kind = if probe.validator.etag.is_some() {
        "etag"
    } else if probe.validator.last_modified.is_some() {
        "last_modified"
    } else {
        "none"
    };
    if !probe_skipped {
        info!(
            event = "download.probe.completed",
            %correlation_id,
            ?task_id,
            proxy_mode = proxy_mode_name(http.network_proxy_mode()),
            proxy_source = http.network_proxy_source(),
            certificate_policy = certificate_policy_name(http.certificate_policy()),
            route_kind = probe.server_observation.as_ref().map(|value| value.route_kind.diagnostic_name()),
            peer_present = probe.server_observation.as_ref().is_some_and(|value| value.peer_ip.is_some()),
            response_ms = probe.server_observation.as_ref().map(|value| value.response_ms),
            probe_reused,
            media_kind,
            variant_count,
            video_track_count,
            audio_track_count,
            total_bytes = probe.total_bytes.unwrap_or_default(),
            total_bytes_known = probe.total_bytes.is_some(),
            supports_ranges = probe.supports_ranges,
            validator_kind,
            elapsed_ms = probe_started_at.elapsed().as_millis(),
            "download resource probe completed"
        );
    }
    let automatic_media = match probe.media.as_ref() {
        Some(crate::DownloadMediaProbe::Hls(hls)) => {
            let (playlist_url, audio_playlist_url) = if hls.is_master {
                let variant = hls
                    .variants
                    .first()
                    .ok_or(HttpDownloadError::InvalidHlsManifest(
                        "HLS master playlist has no variant",
                    ))?;
                let audio_url = hls
                    .default_audio_track_for_variant(variant)
                    .and_then(|track| track.playlist_url.clone());
                (variant.playlist_url.clone(), audio_url)
            } else {
                (probe.final_url.clone(), None)
            };
            Some(DownloadRequestMedia::Hls(crate::HlsDownloadRequest {
                playlist_url,
                audio_playlist_url,
            }))
        }
        Some(crate::DownloadMediaProbe::Dash(dash)) => {
            let video_representation_id = dash
                .video_tracks
                .first()
                .map(|track| track.representation_id.clone());
            let audio_representation_id = dash
                .audio_tracks
                .first()
                .map(|track| track.representation_id.clone());
            Some(DownloadRequestMedia::Dash(crate::DashDownloadRequest {
                manifest_url: probe.final_url.clone(),
                video_representation_id,
                audio_representation_id,
            }))
        }
        None => None,
    };
    if let Some(media) = automatic_media {
        let automatic_file_name = automatic_media_file_name(
            &media,
            request.file_name.as_deref(),
            probe.file_name.as_deref(),
        );
        let selected_request = {
            let mut tasks = inner.lock_tasks()?;
            let state = tasks
                .get_mut(&task_id)
                .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
            state.task.set_media(media.clone(), now_unix_ms());
            if let Some(file_name) = automatic_file_name {
                state.task.set_file_name(file_name, now_unix_ms());
            }
            inner.persist(state)?;
            state.task.request().clone()
        };
        match media {
            DownloadRequestMedia::Hls(hls) => {
                return run_hls_task(
                    Arc::clone(&inner),
                    task_id,
                    correlation_id,
                    &selected_request,
                    &hls,
                    &http,
                )
                .await;
            }
            DownloadRequestMedia::Dash(dash) => {
                return run_dash_task(
                    Arc::clone(&inner),
                    task_id,
                    correlation_id,
                    &selected_request,
                    &dash,
                    &http,
                )
                .await;
            }
            DownloadRequestMedia::RemoteZip(remote_zip) => {
                return run_remote_zip_task(
                    Arc::clone(&inner),
                    task_id,
                    correlation_id,
                    &selected_request,
                    &remote_zip,
                    &http,
                )
                .await;
            }
            DownloadRequestMedia::PairedTracks(paired) => {
                return run_paired_tracks_task(
                    Arc::clone(&inner),
                    task_id,
                    correlation_id,
                    &selected_request,
                    &paired,
                    &http,
                )
                .await;
            }
        }
    }
    let (request, existing_temporary) = {
        let tasks = inner.lock_tasks()?;
        let state = tasks
            .get(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        (
            state.task.request().clone(),
            state.transfer.temporary_path.clone(),
        )
    };
    let (derived_temporary, final_path) =
        HttpDownloadClient::artifact_paths(&request, &probe, task_id)?;
    let temporary_path = existing_temporary.unwrap_or(derived_temporary);
    tokio::fs::create_dir_all(&request.save_directory).await?;
    if tokio::fs::try_exists(&final_path).await? {
        return Err(HttpDownloadError::DestinationExists(final_path).into());
    }
    let _volume_lease = match preflight_storage_capacity(
        &inner,
        task_id,
        correlation_id,
        &request.save_directory,
        &temporary_path,
        &probe,
    )
    .await?
    {
        PreflightCapacityOutcome::Proceed(lease) => lease,
        PreflightCapacityOutcome::WaitingForSpace(wait) => {
            defer_task_waiting_for_space(&inner, task_id, probe, wait)?;
            return Ok(());
        }
    };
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
        state.transfer_rate = Some(TransferRateSampler::new(
            state.transfer.downloaded_bytes,
            Instant::now(),
        ));
        let control = state
            .control
            .clone()
            .ok_or(DownloadEngineError::MissingTransferControl(task_id))?;
        inner.persist(state)?;
        let task = Box::new(state.task.clone());
        drop(tasks);
        inner.emit(DownloadEvent::TaskChanged { task });
        control
    };

    if probe.supports_ranges && probe.total_bytes.is_some_and(|total| total > 0) {
        return run_segmented_task(
            &inner,
            task_id,
            correlation_id,
            &request,
            &probe,
            &control,
            &http,
            temporary_path,
            final_path,
        )
        .await;
    }

    run_single_stream_task(
        &inner,
        task_id,
        correlation_id,
        &request,
        &probe,
        &control,
        &http,
        if probe_skipped {
            "skip_probe_direct"
        } else {
            "probe_single_stream"
        },
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_single_stream_task(
    inner: &Arc<DownloadEngineInner>,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    request: &DownloadRequest,
    probe: &DownloadProbe,
    control: &DownloadTransferControl,
    http: &HttpDownloadClient,
    reason: &'static str,
) -> Result<(), DownloadEngineError> {
    let started_at = Instant::now();
    info!(
        event = "download.single_stream.started",
        %correlation_id,
        ?task_id,
        proxy_mode = proxy_mode_name(http.network_proxy_mode()),
        proxy_source = http.network_proxy_source(),
        reason,
        expected_bytes = probe.total_bytes.unwrap_or_default(),
        "single-stream transfer started"
    );
    let existing_temporary = inner
        .lock_tasks()?
        .get(&task_id)
        .ok_or(DownloadEngineError::TaskNotFound(task_id))?
        .transfer
        .temporary_path
        .clone();
    let mut attempt = 1_u32;
    let outcome = loop {
        let progress_inner = Arc::clone(inner);
        let outcome = http
            .prepare_download(
                request,
                probe,
                task_id,
                control,
                existing_temporary.as_deref(),
                move |progress| {
                    publish_transfer_progress(
                        &progress_inner,
                        task_id,
                        progress.downloaded_bytes,
                        progress.total_bytes,
                        1,
                        None,
                        None,
                    );
                },
            )
            .await;
        match outcome {
            Err(error) if should_retry_transfer(attempt, &error) => {
                let delay = transfer_retry_delay(attempt);
                warn!(
                    event = "download.single_stream_retry.scheduled",
                    %correlation_id,
                    ?task_id,
                    reason,
                    failed_attempt = attempt,
                    next_attempt = attempt + 1,
                    delay_ms = delay.as_millis(),
                    error_kind = error.kind(),
                    "transient single-stream failure scheduled for retry"
                );
                attempt += 1;
                if let Some(directive) = control.wait_for_stop_or_timeout(delay).await {
                    let (downloaded_bytes, temporary_path) = {
                        let tasks = inner.lock_tasks()?;
                        let state = tasks
                            .get(&task_id)
                            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
                        (
                            state.transfer.downloaded_bytes,
                            state
                                .transfer
                                .temporary_path
                                .clone()
                                .ok_or(DownloadEngineError::MissingTemporaryPath(task_id))?,
                        )
                    };
                    break match directive {
                        TransferDirective::Pause => Ok(PreparedDownloadOutcome::Paused {
                            temporary_path,
                            downloaded_bytes,
                        }),
                        TransferDirective::Cancel => {
                            remove_path_if_exists(&temporary_path)?;
                            Ok(PreparedDownloadOutcome::Cancelled { downloaded_bytes })
                        }
                        TransferDirective::Running => {
                            unreachable!("wait_for_stop_or_timeout only returns stop directives")
                        }
                    };
                }
            }
            terminal => break terminal,
        }
    }?;

    match outcome {
        PreparedDownloadOutcome::Ready(mut ready) => {
            let downloaded_bytes = ready.downloaded_bytes;
            {
                let mut tasks = inner.lock_tasks()?;
                let state = tasks
                    .get_mut(&task_id)
                    .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
                let resolved_final =
                    super::task_mutation::resolve_commit_final_path(state, ready.final_path);
                ready.final_path = resolved_final.clone();
                state.transfer.final_path = Some(resolved_final);
                state.transfer.downloaded_bytes = ready.downloaded_bytes;
                state.transfer.prepared_size_bytes = Some(ready.downloaded_bytes);
                state
                    .task
                    .transition_to(DownloadStatus::Finalizing, now_unix_ms())?;
                inner.persist(state)?;
                inner.emit(DownloadEvent::TaskChanged {
                    task: Box::new(state.task.clone()),
                });
            }
            if request.media.is_none() {
                let file_name_hint = request
                    .file_name
                    .as_deref()
                    .or_else(|| ready.final_path.file_name().and_then(|name| name.to_str()));
                if let Some(archive_kind) =
                    detect_archive_kind(&ready.temporary_path, file_name_hint).await?
                {
                    match verify_prepared_archive(
                        inner,
                        task_id,
                        correlation_id,
                        &ready.temporary_path,
                        archive_kind,
                    )
                    .await?
                    {
                        DownloadArchiveVerifyOutcome::Verified
                        | DownloadArchiveVerifyOutcome::SkippedEncrypted
                        | DownloadArchiveVerifyOutcome::SkippedUnsupported => {}
                        DownloadArchiveVerifyOutcome::Corrupt { message, .. } => {
                            return Err(DownloadEngineError::ArchiveCorrupt(message));
                        }
                    }
                }
            }
            http.commit_prepared(ready).await?;
            commit_completed_state(inner, task_id)?;
            info!(
                event = "download.single_stream.completed",
                %correlation_id,
                ?task_id,
                proxy_mode = proxy_mode_name(http.network_proxy_mode()),
                proxy_source = http.network_proxy_source(),
                reason,
                downloaded_bytes,
                elapsed_ms = started_at.elapsed().as_millis(),
                "single-stream transfer completed"
            );
        }
        PreparedDownloadOutcome::Paused {
            downloaded_bytes, ..
        } => {
            let mut tasks = inner.lock_tasks()?;
            let state = tasks
                .get_mut(&task_id)
                .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
            state.transfer.downloaded_bytes = downloaded_bytes;
            state
                .task
                .transition_to(DownloadStatus::Paused, now_unix_ms())?;
            inner.persist(state)?;
            state.control = None;
            inner.emit(DownloadEvent::TaskChanged {
                task: Box::new(state.task.clone()),
            });
            info!(
                event = "download.single_stream.paused",
                %correlation_id,
                ?task_id,
                proxy_mode = proxy_mode_name(http.network_proxy_mode()),
                proxy_source = http.network_proxy_source(),
                reason,
                downloaded_bytes,
                elapsed_ms = started_at.elapsed().as_millis(),
                "single-stream transfer paused"
            );
        }
        PreparedDownloadOutcome::Cancelled { downloaded_bytes } => {
            let mut tasks = inner.lock_tasks()?;
            let state = tasks
                .get_mut(&task_id)
                .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
            state.transfer.downloaded_bytes = downloaded_bytes;
            state
                .task
                .transition_to(DownloadStatus::Cancelled, now_unix_ms())?;
            inner.persist(state)?;
            state.control = None;
            inner.emit(DownloadEvent::TaskChanged {
                task: Box::new(state.task.clone()),
            });
            info!(
                event = "download.single_stream.cancelled",
                %correlation_id,
                ?task_id,
                proxy_mode = proxy_mode_name(http.network_proxy_mode()),
                proxy_source = http.network_proxy_source(),
                reason,
                downloaded_bytes,
                elapsed_ms = started_at.elapsed().as_millis(),
                "single-stream transfer cancelled"
            );
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_segmented_task(
    inner: &Arc<DownloadEngineInner>,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    request: &DownloadRequest,
    probe: &DownloadProbe,
    control: &DownloadTransferControl,
    http: &HttpDownloadClient,
    temporary_path: PathBuf,
    final_path: PathBuf,
) -> Result<(), DownloadEngineError> {
    run_segmented_task_with_repair(
        inner,
        task_id,
        correlation_id,
        request,
        probe,
        control,
        http,
        temporary_path,
        final_path,
        0,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_segmented_task_with_repair(
    inner: &Arc<DownloadEngineInner>,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    request: &DownloadRequest,
    probe: &DownloadProbe,
    control: &DownloadTransferControl,
    http: &HttpDownloadClient,
    temporary_path: PathBuf,
    final_path: PathBuf,
    repair_attempts: u8,
) -> Result<(), DownloadEngineError> {
    let total_bytes = probe
        .total_bytes
        .ok_or(DownloadEngineError::MissingSegmentedLength(task_id))?;
    tokio::fs::create_dir_all(&request.save_directory).await?;
    if tokio::fs::try_exists(&final_path).await? {
        return Err(HttpDownloadError::DestinationExists(final_path).into());
    }

    let (segments, artifact, use_if_range) = match inner.store.load_transfer_plan(task_id)? {
        Some(mut plan) => {
            if plan.protocol() != TransferProtocol::Http
                || !plan.supports_ranges()
                || !probe.supports_ranges
                || plan.total_bytes() != probe.total_bytes
            {
                return Err(DownloadEngineError::ResourceChanged(task_id));
            }
            if plan.segments().is_empty() {
                return Err(DownloadEngineError::EmptySegmentLayout(task_id));
            }
            let has_downloaded_bytes = plan
                .segments()
                .iter()
                .any(|segment| segment.downloaded_bytes() > 0);
            if plan.validator() != &probe.validator {
                let both_strong_mismatch =
                    plan.validator().if_range().is_some() && probe.validator.if_range().is_some();
                if has_downloaded_bytes && temporary_path.exists() {
                    let overlap_bytes = verify_resumed_byte_continuity(
                        task_id,
                        http,
                        request,
                        probe,
                        &plan,
                        &temporary_path,
                    )
                    .await?;
                    if both_strong_mismatch {
                        info!(
                            event = "download.resume.validator_drifted_bytes_matched",
                            %correlation_id,
                            ?task_id,
                            overlap_bytes,
                            "validator drifted across resume but overlapping bytes matched; continuing"
                        );
                    }
                } else if both_strong_mismatch {
                    return Err(DownloadEngineError::ResourceChanged(task_id));
                }
                plan = TransferPlan::new(
                    plan.protocol(),
                    probe.final_url.clone(),
                    plan.total_bytes(),
                    plan.supports_ranges(),
                    probe.validator.clone(),
                    plan.segments().to_vec(),
                )?;
                inner.store.save_transfer_plan(task_id, &plan)?;
            }
            let use_if_range = has_downloaded_bytes && plan.validator().if_range().is_some();
            let mut restored = Vec::with_capacity(plan.segments().len());
            for segment in plan.segments() {
                let state = if segment.state == DownloadSegmentState::Completed {
                    DownloadSegmentState::Completed
                } else {
                    DownloadSegmentState::Waiting
                };
                let restored_segment = DownloadSegment::new(
                    segment.index(),
                    segment.start_byte(),
                    segment.end_byte(),
                    segment.downloaded_bytes(),
                    state,
                )?;
                if state == DownloadSegmentState::Waiting {
                    inner
                        .store
                        .save_segment_checkpoint(task_id, &restored_segment)?;
                    info!(
                        event = "download.segment_checkpoint.restored",
                        %correlation_id,
                        ?task_id,
                        segment_index = restored_segment.index(),
                        downloaded_bytes = restored_segment.downloaded_bytes(),
                        "persisted segment checkpoint restored to the waiting queue"
                    );
                }
                restored.push(restored_segment);
            }
            let artifact = SegmentedArtifact::open_existing(&temporary_path, total_bytes)
                .await
                .map_err(HttpDownloadError::from)?;
            if artifact.allocation() == ArtifactAllocation::Normal {
                inner.volume_space.mark_preallocated_full(task_id);
            }
            (restored, artifact, use_if_range)
        }
        None => {
            let max_connections = request.connection_limit.unwrap_or(1).clamp(1, 64);
            let segments = create_initial_segments(total_bytes, Some(max_connections))?;
            let artifact = SegmentedArtifact::create(&temporary_path, total_bytes)
                .await
                .map_err(HttpDownloadError::from)?;
            if artifact.allocation() == ArtifactAllocation::Normal {
                inner.volume_space.mark_preallocated_full(task_id);
            }
            match artifact.allocation() {
                ArtifactAllocation::Sparse => info!(
                    event = "download.artifact.sparse_enabled",
                    %correlation_id,
                    ?task_id,
                    total_bytes,
                    "segmented temporary artifact created with sparse allocation"
                ),
                ArtifactAllocation::Normal => warn!(
                    event = "download.artifact.sparse_fallback",
                    %correlation_id,
                    ?task_id,
                    total_bytes,
                    reason = "unsupported_or_unavailable",
                    "segmented temporary artifact uses ordinary allocation"
                ),
            }
            let plan = TransferPlan::new(
                TransferProtocol::Http,
                probe.final_url.clone(),
                Some(total_bytes),
                true,
                probe.validator.clone(),
                segments.clone(),
            )?;
            inner.store.save_transfer_plan(task_id, &plan)?;
            info!(
                event = "download.transfer_plan.created",
                %correlation_id,
                ?task_id,
                segment_count = segments.len(),
                total_bytes,
                "segmented transfer plan persisted"
            );
            (segments, artifact, false)
        }
    };

    let progress_by_segment = Arc::new(Mutex::new(
        segments
            .iter()
            .map(|segment| (segment.index(), segment.downloaded_bytes()))
            .collect::<HashMap<_, _>>(),
    ));
    let segment_lengths = Arc::new(Mutex::new(
        segments
            .iter()
            .map(|segment| (segment.index(), (segment.start_byte(), segment.len())))
            .collect::<HashMap<_, _>>(),
    ));
    let first_error = super::segment_workers::run(
        inner,
        http,
        task_id,
        correlation_id,
        request,
        probe,
        control,
        &artifact,
        &segments,
        &progress_by_segment,
        &segment_lengths,
        use_if_range,
    )
    .await?;
    let cancelled = control.current_directive() == TransferDirective::Cancel;
    let paused = control.current_directive() == TransferDirective::Pause;

    let observed_downloaded_bytes = progress_by_segment
        .lock()
        .map_err(|_| DownloadEngineError::LockPoisoned)?
        .values()
        .copied()
        .sum::<u64>();
    let final_plan = inner
        .store
        .load_transfer_plan(task_id)?
        .ok_or(DownloadEngineError::EmptySegmentLayout(task_id))?;
    let durable_downloaded_bytes = final_plan
        .segments()
        .iter()
        .map(DownloadSegment::downloaded_bytes)
        .sum();

    if cancelled {
        remove_path_if_exists(&temporary_path)?;
        transition_transfer_to_terminal(
            inner,
            task_id,
            DownloadStatus::Cancelled,
            durable_downloaded_bytes,
        )?;
        return Ok(());
    }
    if paused {
        transition_transfer_to_terminal(
            inner,
            task_id,
            DownloadStatus::Paused,
            durable_downloaded_bytes,
        )?;
        return Ok(());
    }
    if let Some(error) = first_error {
        if use_if_range && error.allows_fresh_segmented_restart_after_resume() {
            warn!(
                event = "download.segment_resume.fresh_restart",
                %correlation_id,
                ?task_id,
                reason = error.kind(),
                segment_count = final_plan.segments().len(),
                discarded_durable_bytes = durable_downloaded_bytes,
                discarded_observed_bytes = observed_downloaded_bytes,
                "conditional Range resume was rejected; discarding the old segmented artifact and retrying with fresh Range requests"
            );
            inner.store.clear_transfer_plan(task_id)?;
            remove_path_if_exists(&temporary_path)?;
            {
                let mut tasks = inner.lock_tasks()?;
                let state = tasks
                    .get_mut(&task_id)
                    .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
                state.transfer.downloaded_bytes = 0;
                inner.persist(state)?;
            }
            return Box::pin(run_segmented_task(
                inner,
                task_id,
                correlation_id,
                request,
                probe,
                control,
                http,
                temporary_path,
                final_path,
            ))
            .await;
        }
        if !use_if_range && error.allows_clean_single_stream_fallback() {
            warn!(
                event = "download.segment_transfer.fallback",
                %correlation_id,
                ?task_id,
                reason = error.kind(),
                segment_count = final_plan.segments().len(),
                discarded_downloaded_bytes = observed_downloaded_bytes,
                "range transfers rejected for a fresh task; discarding segmented work and restarting as a single stream"
            );
            inner.store.clear_transfer_plan(task_id)?;
            remove_path_if_exists(&temporary_path)?;
            let mut fallback_probe = probe.clone();
            fallback_probe.supports_ranges = false;
            {
                let mut tasks = inner.lock_tasks()?;
                let state = tasks
                    .get_mut(&task_id)
                    .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
                state.transfer.probe = Some(fallback_probe.clone());
                state.transfer.downloaded_bytes = 0;
                inner.persist(state)?;
            }
            return run_single_stream_task(
                inner,
                task_id,
                correlation_id,
                request,
                &fallback_probe,
                control,
                http,
                "range_validation_fallback",
            )
            .await;
        }
        {
            let mut tasks = inner.lock_tasks()?;
            let state = tasks
                .get_mut(&task_id)
                .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
            // Progress callbacks are intentionally optimistic. On failure, publish and persist
            // only bytes covered by a durable segment checkpoint so a later resume never appears
            // to move backwards.
            state.transfer.downloaded_bytes = durable_downloaded_bytes;
            inner.persist(state)?;
        }
        return Err(error.into());
    }

    if final_plan.segments().iter().any(|segment| {
        segment.state != DownloadSegmentState::Completed
            || segment.downloaded_bytes() != segment.len()
    }) || durable_downloaded_bytes != total_bytes
    {
        return Err(DownloadEngineError::IncompleteSegmentLayout(task_id));
    }

    let commit_final_path = {
        let mut tasks = inner.lock_tasks()?;
        let state = tasks
            .get_mut(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        let resolved_final = super::task_mutation::resolve_commit_final_path(state, final_path);
        state.transfer.final_path = Some(resolved_final.clone());
        state.transfer.downloaded_bytes = total_bytes;
        state.transfer.prepared_size_bytes = Some(total_bytes);
        state
            .task
            .transition_to(DownloadStatus::Finalizing, now_unix_ms())?;
        inner.persist(state)?;
        inner.emit(DownloadEvent::TaskChanged {
            task: Box::new(state.task.clone()),
        });
        resolved_final
    };
    if request.media.is_none() {
        let file_name_hint = request
            .file_name
            .as_deref()
            .or_else(|| commit_final_path.file_name().and_then(|name| name.to_str()));
        if let Some(archive_kind) = detect_archive_kind(&temporary_path, file_name_hint).await? {
            match verify_prepared_archive(
                inner,
                task_id,
                correlation_id,
                &temporary_path,
                archive_kind,
            )
            .await?
            {
                DownloadArchiveVerifyOutcome::Verified
                | DownloadArchiveVerifyOutcome::SkippedEncrypted
                | DownloadArchiveVerifyOutcome::SkippedUnsupported => {}
                DownloadArchiveVerifyOutcome::Corrupt {
                    corrupt_span,
                    message,
                } => {
                    if archive_kind == DownloadArchiveKind::Zip
                        && probe.supports_ranges
                        && repair_attempts < MAX_ARCHIVE_REPAIR_ATTEMPTS
                        && let Some((span_start, span_end_inclusive)) = corrupt_span
                        && try_trigger_zip_segment_repair(
                            inner,
                            task_id,
                            correlation_id,
                            &final_plan,
                            span_start,
                            span_end_inclusive,
                            repair_attempts + 1,
                        )?
                    {
                        return Box::pin(run_segmented_task_with_repair(
                            inner,
                            task_id,
                            correlation_id,
                            request,
                            probe,
                            control,
                            http,
                            temporary_path,
                            commit_final_path,
                            repair_attempts + 1,
                        ))
                        .await;
                    }
                    return Err(DownloadEngineError::ArchiveCorrupt(message));
                }
            }
        }
    }
    http.commit_prepared(PreparedDownload {
        temporary_path,
        final_path: commit_final_path,
        downloaded_bytes: total_bytes,
    })
    .await?;
    commit_completed_state(inner, task_id)?;
    Ok(())
}

async fn detect_archive_kind(
    path: &Path,
    file_name_hint: Option<&str>,
) -> Result<Option<DownloadArchiveKind>, DownloadEngineError> {
    let path = path.to_path_buf();
    let is_zip_ext = file_name_hint
        .and_then(|name| Path::new(name).extension())
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
    tokio::task::spawn_blocking(move || -> std::io::Result<Option<DownloadArchiveKind>> {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let mut file = std::fs::File::open(&path)?;
        let file_len = file.metadata()?.len();
        if file_len == 0 {
            return Ok(None);
        }
        let mut head = [0_u8; 30];
        let head_read = file.read(&mut head)?;
        let header = &head[..head_read];
        if header.starts_with(b"7z\xbc\xaf\x27\x1c") {
            return Ok(Some(DownloadArchiveKind::SevenZ));
        }
        if header.starts_with(b"Rar!\x1a\x07\x00") || header.starts_with(b"Rar!\x1a\x07\x01\x00") {
            return Ok(Some(DownloadArchiveKind::Rar));
        }
        if header.starts_with(b"PK\x05\x06") && file_len >= 22 {
            return Ok(Some(DownloadArchiveKind::Zip));
        }
        let starts_local_zip = header.starts_with(b"PK\x03\x04");
        if starts_local_zip && head_read >= 30 {
            let method = u16::from_le_bytes([head[8], head[9]]);
            let name_len = u16::from_le_bytes([head[26], head[27]]);
            if matches!(method, 0 | 8 | 9 | 12 | 14 | 93 | 98 | 99) && name_len > 0 {
                return Ok(Some(DownloadArchiveKind::Zip));
            }
        }
        if (starts_local_zip || is_zip_ext) && file_len >= 22 {
            let tail_len = file_len.min(65_558) as usize;
            let tail_start = file_len - tail_len as u64;
            file.seek(SeekFrom::Start(tail_start))?;
            let mut tail = vec![0_u8; tail_len];
            file.read_exact(&mut tail)?;
            if tail
                .windows(4)
                .enumerate()
                .any(|(idx, window)| window == b"PK\x05\x06" && idx + 22 <= tail.len())
            {
                return Ok(Some(DownloadArchiveKind::Zip));
            }
        }
        Ok(None)
    })
    .await
    .map_err(|error| DownloadEngineError::Io(std::io::Error::other(error)))?
    .map_err(DownloadEngineError::Io)
}

async fn verify_prepared_archive(
    inner: &Arc<DownloadEngineInner>,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    temporary_path: &Path,
    archive_kind: DownloadArchiveKind,
) -> Result<DownloadArchiveVerifyOutcome, DownloadEngineError> {
    {
        let mut tasks = inner.lock_tasks()?;
        let state = tasks
            .get_mut(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        state
            .task
            .transition_to(DownloadStatus::Verifying, now_unix_ms())?;
        inner.persist(state)?;
        inner.emit(DownloadEvent::TaskChanged {
            task: Box::new(state.task.clone()),
        });
    }
    publish_finishing_progress(
        inner,
        task_id,
        DownloadFinishingProgress {
            stage: DownloadFinishingStage::Verifying,
            completed: 0,
            total: Some(1),
        },
        true,
    );
    info!(
        event = "download.archive.verify_started",
        %correlation_id,
        ?task_id,
        format = archive_kind.as_str(),
        "archive integrity verification started"
    );
    let verify_started = Instant::now();
    let verifier = inner.archive_verifier()?;
    let outcome = verifier
        .verify_archive(temporary_path, archive_kind)
        .await?;
    let outcome_label = match &outcome {
        DownloadArchiveVerifyOutcome::Verified => "verified",
        DownloadArchiveVerifyOutcome::SkippedEncrypted => "skipped_encrypted",
        DownloadArchiveVerifyOutcome::SkippedUnsupported => "skipped_unsupported",
        DownloadArchiveVerifyOutcome::Corrupt { .. } => "corrupt",
    };
    info!(
        event = "download.archive.verify_finished",
        %correlation_id,
        ?task_id,
        format = archive_kind.as_str(),
        outcome = outcome_label,
        elapsed_ms = verify_started.elapsed().as_millis() as u64,
        "archive integrity verification finished"
    );
    Ok(outcome)
}

fn try_trigger_zip_segment_repair(
    inner: &Arc<DownloadEngineInner>,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    plan: &TransferPlan,
    span_start: u64,
    span_end_inclusive: u64,
    repair_attempt: u8,
) -> Result<bool, DownloadEngineError> {
    let mut affected_segment_indices = Vec::new();
    let mut repaired_segments = Vec::with_capacity(plan.segments().len());
    let mut repaired_downloaded_bytes = 0_u64;
    for segment in plan.segments() {
        if segment.start_byte() <= span_end_inclusive && segment.end_byte() >= span_start {
            affected_segment_indices.push(segment.index());
            repaired_segments.push(DownloadSegment::new(
                segment.index(),
                segment.start_byte(),
                segment.end_byte(),
                0,
                DownloadSegmentState::Waiting,
            )?);
        } else {
            repaired_downloaded_bytes += segment.downloaded_bytes();
            repaired_segments.push(segment.clone());
        }
    }
    if affected_segment_indices.is_empty() {
        return Ok(false);
    }
    let repaired_plan = TransferPlan::new(
        plan.protocol(),
        plan.final_url().to_owned(),
        plan.total_bytes(),
        plan.supports_ranges(),
        plan.validator().clone(),
        repaired_segments,
    )?;
    inner.store.save_transfer_plan(task_id, &repaired_plan)?;
    {
        let mut tasks = inner.lock_tasks()?;
        let state = tasks
            .get_mut(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        state.transfer.prepared_size_bytes = None;
        state.transfer.downloaded_bytes = repaired_downloaded_bytes;
        state
            .task
            .transition_to(DownloadStatus::Downloading, now_unix_ms())?;
        inner.persist(state)?;
        inner.emit(DownloadEvent::TaskChanged {
            task: Box::new(state.task.clone()),
        });
    }
    warn!(
        event = "download.archive.repair_triggered",
        %correlation_id,
        ?task_id,
        corrupt_start = span_start,
        corrupt_end = span_end_inclusive,
        ?affected_segment_indices,
        repair_attempt,
        "corrupt ZIP span mapped to targeted segment repair"
    );
    Ok(true)
}

pub(crate) fn transfer_retry_delay(failed_attempt: u32) -> Duration {
    TRANSFER_RETRY_BASE_DELAY.saturating_mul(1 << failed_attempt.saturating_sub(1).min(6))
}

pub(crate) fn should_retry_transfer(failed_attempt: u32, error: &HttpDownloadError) -> bool {
    failed_attempt < MAX_TRANSFER_ATTEMPTS && error.is_retryable_transfer()
}

pub(crate) fn create_initial_segments(
    total_bytes: u64,
    connection_limit: Option<u16>,
) -> Result<Vec<DownloadSegment>, DownloadSegmentError> {
    let requested = u64::from(connection_limit.unwrap_or(1).clamp(1, 64));
    let useful = total_bytes.div_ceil(MIN_INITIAL_SEGMENT_BYTES).max(1);
    let segment_count = requested.min(useful);
    let base_length = total_bytes / segment_count;
    let remainder = total_bytes % segment_count;
    let mut start_byte = 0_u64;
    let mut segments = Vec::with_capacity(segment_count as usize);
    for index in 0..segment_count {
        let length = base_length + u64::from(index < remainder);
        let end_byte = start_byte + length - 1;
        segments.push(DownloadSegment::new(
            index as u32,
            start_byte,
            end_byte,
            0,
            DownloadSegmentState::Active,
        )?);
        start_byte = end_byte + 1;
    }
    Ok(segments)
}

async fn verify_resumed_byte_continuity(
    task_id: DownloadTaskId,
    http: &HttpDownloadClient,
    request: &DownloadRequest,
    probe: &DownloadProbe,
    plan: &TransferPlan,
    temporary_path: &Path,
) -> Result<u64, DownloadEngineError> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    const MAX_SAMPLE_BYTES: u64 = 4_096;
    let total_bytes = plan
        .total_bytes()
        .ok_or(DownloadEngineError::ResourceChanged(task_id))?;
    let mut written_regions = plan
        .segments()
        .iter()
        .filter(|segment| segment.downloaded_bytes() > 0)
        .map(|segment| (segment.start_byte(), segment.downloaded_bytes()))
        .collect::<Vec<_>>();
    written_regions.sort_by_key(|(start, _)| *start);
    if written_regions.is_empty() {
        return Ok(0);
    }
    let (first_start, first_len) = written_regions[0];
    let first_end = first_start + first_len.min(MAX_SAMPLE_BYTES) - 1;
    let mut sample_ranges = vec![(first_start, first_end)];
    let (last_start, last_len) = written_regions[written_regions.len() - 1];
    let last_end = last_start + last_len - 1;
    let tail_start = last_end
        .saturating_sub(MAX_SAMPLE_BYTES - 1)
        .max(last_start);
    if (tail_start, last_end) != (first_start, first_end) {
        sample_ranges.push((tail_start, last_end));
    }
    let mut verified_bytes = 0_u64;
    for (start, end) in sample_ranges {
        let len = usize::try_from(end - start + 1)
            .map_err(|_| DownloadEngineError::ResourceChanged(task_id))?;
        let local_path = temporary_path.to_path_buf();
        let local_bytes = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
            let mut file = std::fs::File::open(&local_path)?;
            let file_len = file.metadata()?.len();
            if end >= file_len || end >= total_bytes {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "partial artifact truncated",
                ));
            }
            let mut buffer = vec![0_u8; len];
            file.seek(SeekFrom::Start(start))?;
            file.read_exact(&mut buffer)?;
            Ok(buffer)
        })
        .await
        .map_err(|_| DownloadEngineError::ResourceChanged(task_id))?
        .map_err(|_| DownloadEngineError::ResourceChanged(task_id))?;
        let remote_bytes = http
            .fetch_validated_range_bytes(
                request,
                &probe.final_url,
                start,
                end,
                total_bytes,
                &crate::ResourceValidator::default(),
            )
            .await
            .map_err(|_| DownloadEngineError::ResourceChanged(task_id))?;
        if remote_bytes != local_bytes {
            return Err(DownloadEngineError::ResourceChanged(task_id));
        }
        verified_bytes = verified_bytes.saturating_add(end - start + 1);
    }
    Ok(verified_bytes)
}
