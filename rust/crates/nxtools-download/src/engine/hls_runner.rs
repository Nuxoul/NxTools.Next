// HLS media transfer runner: playlist planning/compatibility, per-segment
// workers with keyed retry, encryption handling and cancel-artifact cleanup.
use super::*;
use crate::DownloadServerObservation;

struct HlsTrackTransferOutcome {
    completed_segments: usize,
    paused: bool,
    cancelled: bool,
}

#[allow(clippy::too_many_arguments)]
async fn resolve_hls_playlist_plan(
    inner: &Arc<DownloadEngineInner>,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    request: &DownloadRequest,
    playlist_url: &str,
    is_audio: bool,
    http: &HttpDownloadClient,
    started_at: Instant,
) -> Result<
    (
        crate::hls::HlsMediaPlaylist,
        DownloadServerObservation,
        Option<crate::storage::StoredHlsTransferPlan>,
    ),
    DownloadEngineError,
> {
    let stored_plan = match if is_audio {
        inner.store.load_hls_audio_transfer_plan(task_id)
    } else {
        inner.store.load_hls_transfer_plan(task_id)
    } {
        Ok(plan) => plan,
        Err(error) => {
            info!(
                event = "download.hls_playlist.started",
                %correlation_id,
                ?task_id,
                is_audio,
                source = "checkpoint",
                "HLS media playlist resolution started"
            );
            warn!(
                event = "download.hls_playlist.failed",
                %correlation_id,
                ?task_id,
                is_audio,
                source = "checkpoint",
                error_kind = "storage",
                elapsed_ms = started_at.elapsed().as_millis(),
                "HLS media playlist checkpoint could not be loaded"
            );
            return Err(error.into());
        }
    };
    let playlist_source = if stored_plan.is_some() {
        "network_revalidation"
    } else {
        "network"
    };
    info!(
        event = "download.hls_playlist.started",
        %correlation_id,
        ?task_id,
        is_audio,
        source = playlist_source,
        "HLS media playlist resolution started"
    );
    if stored_plan
        .as_ref()
        .is_some_and(|plan| plan.segments.is_empty())
    {
        warn!(
            event = "download.hls_playlist.failed",
            %correlation_id,
            ?task_id,
            is_audio,
            source = playlist_source,
            error_kind = "invalid_checkpoint",
            elapsed_ms = started_at.elapsed().as_millis(),
            "persisted HLS media playlist checkpoint is empty"
        );
        return Err(HttpDownloadError::HlsResourceChanged.into());
    }
    let (playlist, server_observation) =
        match http.load_hls_media_playlist(request, playlist_url).await {
            Ok(result) => result,
            Err(error) => {
                warn!(
                    event = "download.hls_playlist.failed",
                    %correlation_id,
                    ?task_id,
                    is_audio,
                    source = playlist_source,
                    error_kind = error.kind(),
                    retryable = error.is_retryable_transfer(),
                    elapsed_ms = started_at.elapsed().as_millis(),
                    "HLS media playlist resolution failed"
                );
                return Err(error.into());
            }
        };
    let source = if let Some(plan) = stored_plan.as_ref() {
        if !hls_plan_is_compatible(plan, &playlist) {
            warn!(
                event = "download.hls_playlist.failed",
                %correlation_id,
                ?task_id,
                is_audio,
                source = "network_revalidation",
                error_kind = "hls_resource_changed",
                elapsed_ms = started_at.elapsed().as_millis(),
                "HLS media playlist no longer matches the durable transfer plan"
            );
            return Err(HttpDownloadError::HlsResourceChanged.into());
        }
        let refreshed = if is_audio {
            inner
                .store
                .refresh_hls_audio_transfer_plan_urls(task_id, &playlist)
        } else {
            inner
                .store
                .refresh_hls_transfer_plan_urls(task_id, &playlist)
        };
        if let Err(error) = refreshed {
            warn!(
                event = "download.hls_playlist.failed",
                %correlation_id,
                ?task_id,
                is_audio,
                source = "network_revalidation",
                error_kind = "storage",
                elapsed_ms = started_at.elapsed().as_millis(),
                "refreshed HLS media playlist URLs could not be persisted"
            );
            return Err(error.into());
        }
        "network_revalidation"
    } else {
        let saved = if is_audio {
            inner.store.save_hls_audio_transfer_plan(task_id, &playlist)
        } else {
            inner.store.save_hls_transfer_plan(task_id, &playlist)
        };
        if let Err(error) = saved {
            warn!(
                event = "download.hls_playlist.failed",
                %correlation_id,
                ?task_id,
                is_audio,
                source = "network",
                error_kind = "storage",
                elapsed_ms = started_at.elapsed().as_millis(),
                "HLS media transfer plan could not be persisted"
            );
            return Err(error.into());
        }
        info!(
            event = "download.hls_transfer_plan.created",
            %correlation_id,
            ?task_id,
            is_audio,
            segment_count = playlist.segments.len(),
            "HLS media transfer plan persisted"
        );
        "network"
    };
    info!(
        event = "download.hls_playlist.completed",
        %correlation_id,
        ?task_id,
        is_audio,
        source,
        segment_count = playlist.segments.len(),
        route_kind = server_observation.route_kind.diagnostic_name(),
        peer_present = server_observation.peer_ip.is_some(),
        response_ms = server_observation.response_ms,
        elapsed_ms = started_at.elapsed().as_millis(),
        "HLS media playlist resolved and persisted"
    );
    Ok((playlist, server_observation, stored_plan))
}

fn save_hls_checkpoint(
    inner: &DownloadEngineInner,
    task_id: DownloadTaskId,
    is_audio: bool,
    segment_index: u32,
    state: DownloadSegmentState,
    downloaded_bytes: u64,
) -> Result<(), DownloadEngineError> {
    if is_audio {
        inner.store.save_hls_audio_segment_checkpoint(
            task_id,
            segment_index,
            state,
            downloaded_bytes,
        )?;
    } else {
        inner
            .store
            .save_hls_segment_checkpoint(task_id, segment_index, state, downloaded_bytes)?;
    }
    Ok(())
}

fn hls_init_segment_path(working_directory: &Path, is_audio: bool, map_slot: u32) -> PathBuf {
    let prefix = if is_audio { "audio-" } else { "" };
    working_directory.join(format!("{prefix}init-{map_slot:04}.mp4"))
}

#[allow(clippy::too_many_arguments)]
async fn ensure_hls_map_artifacts(
    http: &HttpDownloadClient,
    inner: &Arc<DownloadEngineInner>,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    request: &DownloadRequest,
    control: &DownloadTransferControl,
    working_directory: &Path,
    playlist: &crate::hls::HlsMediaPlaylist,
    is_audio: bool,
    durable_completed_bytes: &Arc<AtomicU64>,
    key_cache: &HlsKeyCache,
) -> Result<Option<TransferDirective>, DownloadEngineError> {
    let prefix = if is_audio { "audio-" } else { "" };
    let mut seen_slots = HashSet::new();
    let mut unique_maps = Vec::new();
    for segment in &playlist.segments {
        if let Some(map) = segment.map.as_ref()
            && seen_slots.insert(map.map_slot)
        {
            unique_maps.push(map);
        }
    }
    for map in unique_maps {
        if let Some(directive) = hls_stop_directive(control) {
            return Ok(Some(directive));
        }
        let is_encrypted = !map.encryption.is_none();
        let target_path = hls_init_segment_path(working_directory, is_audio, map.map_slot);
        match tokio::fs::metadata(&target_path).await {
            Ok(metadata)
                if metadata.len() > 0
                    && map.byte_range.is_none_or(|range| {
                        if is_encrypted {
                            range.length >= metadata.len() && range.length - metadata.len() <= 16
                        } else {
                            metadata.len() == range.length
                        }
                    }) =>
            {
                let total_bytes = durable_completed_bytes
                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                        current.checked_add(metadata.len())
                    })
                    .map(|previous| previous + metadata.len())
                    .map_err(|_| HttpDownloadError::LengthOverflow)?;
                let mut tasks = inner.lock_tasks()?;
                let state = tasks
                    .get_mut(&task_id)
                    .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
                state.transfer.downloaded_bytes = total_bytes;
                inner.persist(state)?;
                continue;
            }
            Ok(_) => {
                remove_async_file_if_exists(&target_path).await?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let staging_path = working_directory.join(format!("{prefix}init-{:04}.part", map.map_slot));
        let ciphertext_path =
            working_directory.join(format!("{prefix}init-{:04}.enc", map.map_slot));
        let mut attempt = 1_u32;
        let outcome = loop {
            let result = download_hls_map_attempt(
                http,
                request,
                map,
                &staging_path,
                &ciphertext_path,
                control,
                key_cache,
            )
            .await;
            match result {
                Err(error) if should_retry_transfer(attempt, &error) => {
                    let delay = transfer_retry_delay(attempt);
                    let _ = remove_async_file_if_exists(&staging_path).await;
                    let _ = remove_async_file_if_exists(&ciphertext_path).await;
                    warn!(
                        event = "download.hls_map_retry.scheduled",
                        %correlation_id,
                        ?task_id,
                        is_audio,
                        map_slot = map.map_slot,
                        failed_attempt = attempt,
                        next_attempt = attempt + 1,
                        delay_ms = delay.as_millis(),
                        error_kind = error.kind(),
                        "transient HLS initialization map failure scheduled for retry"
                    );
                    attempt += 1;
                    let _ = control.wait_for_stop_or_timeout(delay).await;
                }
                other => break other,
            }
        };
        match outcome {
            Ok(HlsSegmentDownloadOutcome::Completed { downloaded_bytes }) => {
                let _ = remove_async_file_if_exists(&ciphertext_path).await;
                tokio::fs::rename(&staging_path, &target_path).await?;
                let total_bytes = durable_completed_bytes
                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                        current.checked_add(downloaded_bytes)
                    })
                    .map(|previous| previous + downloaded_bytes)
                    .map_err(|_| HttpDownloadError::LengthOverflow)?;
                let mut tasks = inner.lock_tasks()?;
                let state = tasks
                    .get_mut(&task_id)
                    .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
                state.transfer.downloaded_bytes = total_bytes;
                inner.persist(state)?;
            }
            Ok(HlsSegmentDownloadOutcome::Paused) => {
                let _ = remove_async_file_if_exists(&staging_path).await;
                let _ = remove_async_file_if_exists(&ciphertext_path).await;
                return Ok(Some(TransferDirective::Pause));
            }
            Ok(HlsSegmentDownloadOutcome::Cancelled) => {
                let _ = remove_async_file_if_exists(&staging_path).await;
                let _ = remove_async_file_if_exists(&ciphertext_path).await;
                return Ok(Some(TransferDirective::Cancel));
            }
            Err(error) => {
                let _ = remove_async_file_if_exists(&staging_path).await;
                let _ = remove_async_file_if_exists(&ciphertext_path).await;
                return Err(error.into());
            }
        }
    }
    Ok(None)
}

async fn download_hls_map_attempt(
    http: &HttpDownloadClient,
    request: &DownloadRequest,
    map: &crate::hls::HlsMapSegment,
    staging_path: &PathBuf,
    ciphertext_path: &PathBuf,
    control: &DownloadTransferControl,
    key_cache: &HlsKeyCache,
) -> Result<HlsSegmentDownloadOutcome, HttpDownloadError> {
    let crate::hls::HlsSegmentEncryption::Aes128 {
        key_url,
        key_slot,
        explicit_iv,
    } = &map.encryption
    else {
        return http
            .download_hls_resource(
                request,
                &map.url,
                map.byte_range,
                staging_path,
                control,
                |_| {},
            )
            .await;
    };
    let iv = explicit_iv.ok_or(HttpDownloadError::HlsResourceChanged)?;
    let cache = key_cache
        .get(key_slot)
        .ok_or(HttpDownloadError::HlsResourceChanged)?;
    let key = {
        let mut cached = cache.lock().await;
        if let Some(key) = *cached {
            key
        } else {
            match http.fetch_hls_aes128_key(request, key_url, control).await? {
                HlsKeyFetchOutcome::Loaded(key) => {
                    *cached = Some(key);
                    key
                }
                HlsKeyFetchOutcome::Paused => return Ok(HlsSegmentDownloadOutcome::Paused),
                HlsKeyFetchOutcome::Cancelled => {
                    return Ok(HlsSegmentDownloadOutcome::Cancelled);
                }
            }
        }
    };
    let downloaded = http
        .download_hls_resource(
            request,
            &map.url,
            map.byte_range,
            ciphertext_path,
            control,
            |_| {},
        )
        .await?;
    if !matches!(downloaded, HlsSegmentDownloadOutcome::Completed { .. }) {
        return Ok(downloaded);
    }
    let decrypted =
        decrypt_hls_aes128_segment(ciphertext_path, staging_path, key, iv, control).await;
    match tokio::fs::remove_file(ciphertext_path).await {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    decrypted
}

#[allow(clippy::too_many_arguments)]
async fn transfer_hls_track(
    inner: &Arc<DownloadEngineInner>,
    http: &HttpDownloadClient,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    request: &DownloadRequest,
    control: &DownloadTransferControl,
    working_directory: &Path,
    playlist: &crate::hls::HlsMediaPlaylist,
    stored_plan: Option<&crate::storage::StoredHlsTransferPlan>,
    is_audio: bool,
    durable_completed_bytes: &Arc<AtomicU64>,
) -> Result<HlsTrackTransferOutcome, DownloadEngineError> {
    let key_cache = Arc::new(
        playlist
            .segments
            .iter()
            .flat_map(|segment| {
                let seg_slot = match segment.encryption {
                    crate::hls::HlsSegmentEncryption::Aes128 { key_slot, .. } => Some(key_slot),
                    crate::hls::HlsSegmentEncryption::None => None,
                };
                let map_slot = segment.map.as_ref().and_then(|map| match map.encryption {
                    crate::hls::HlsSegmentEncryption::Aes128 { key_slot, .. } => Some(key_slot),
                    crate::hls::HlsSegmentEncryption::None => None,
                });
                seg_slot.into_iter().chain(map_slot)
            })
            .map(|key_slot| {
                (
                    key_slot,
                    Arc::new(tokio::sync::Mutex::new(None::<[u8; 16]>)),
                )
            })
            .collect::<HashMap<_, _>>(),
    );
    if let Some(directive) = ensure_hls_map_artifacts(
        http,
        inner,
        task_id,
        correlation_id,
        request,
        control,
        working_directory,
        playlist,
        is_audio,
        durable_completed_bytes,
        &key_cache,
    )
    .await?
    {
        return Ok(HlsTrackTransferOutcome {
            completed_segments: 0,
            paused: directive == TransferDirective::Pause,
            cancelled: directive == TransferDirective::Cancel,
        });
    }
    let track_prefix: &'static str = if is_audio { "audio-" } else { "" };
    let stored_segments = stored_plan
        .map(|plan| {
            plan.segments
                .iter()
                .map(|segment| (segment.media.index, segment.clone()))
                .collect::<HashMap<_, _>>()
        })
        .unwrap_or_else(|| {
            playlist
                .segments
                .iter()
                .map(|segment| {
                    (
                        segment.index,
                        crate::storage::StoredHlsSegment {
                            media: segment.clone(),
                            downloaded_bytes: 0,
                            state: DownloadSegmentState::Waiting,
                        },
                    )
                })
                .collect()
        });
    let mut completed_segments = 0_usize;
    let mut adopted_segments = 0_usize;
    let mut reset_segments = 0_usize;
    let mut pending_segments = VecDeque::new();
    for segment in &playlist.segments {
        let checkpoint = stored_segments.get(&segment.index).ok_or_else(|| {
            DownloadEngineError::Runtime(format!(
                "persisted HLS segment {} is missing",
                segment.index
            ))
        })?;
        let completed_path =
            working_directory.join(format!("{track_prefix}{:08}.segment", segment.index));
        match tokio::fs::metadata(&completed_path).await {
            Ok(metadata)
                if metadata.len() > 0
                    && (checkpoint.state != DownloadSegmentState::Completed
                        || checkpoint.downloaded_bytes == metadata.len()) =>
            {
                durable_completed_bytes
                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                        current.checked_add(metadata.len())
                    })
                    .map_err(|_| HttpDownloadError::LengthOverflow)?;
                completed_segments = completed_segments.saturating_add(1);
                if checkpoint.state != DownloadSegmentState::Completed
                    || checkpoint.downloaded_bytes != metadata.len()
                {
                    save_hls_checkpoint(
                        inner,
                        task_id,
                        is_audio,
                        segment.index,
                        DownloadSegmentState::Completed,
                        metadata.len(),
                    )?;
                    adopted_segments = adopted_segments.saturating_add(1);
                }
                continue;
            }
            Ok(_) => {
                tokio::fs::remove_file(&completed_path).await?;
                reset_segments = reset_segments.saturating_add(1);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        save_hls_checkpoint(
            inner,
            task_id,
            is_audio,
            segment.index,
            DownloadSegmentState::Waiting,
            0,
        )?;
        pending_segments.push_back(segment.clone());
    }
    if adopted_segments > 0 {
        control.statistics.invalidate();
    }
    if adopted_segments > 0 || reset_segments > 0 {
        info!(
            event = "download.hls_checkpoints.reconciled",
            %correlation_id,
            ?task_id,
            is_audio,
            adopted_segments,
            reset_segments,
            segment_count = playlist.segments.len(),
            "HLS segment checkpoints reconciled with durable artifacts"
        );
    }
    let active_progress = Arc::new(Mutex::new(HashMap::<u32, u64>::new()));
    let active_connections = Arc::new(AtomicU16::new(0));
    let max_connections = usize::from(request.connection_limit.unwrap_or(1).clamp(1, 64));
    let mut transfers = tokio::task::JoinSet::new();
    while transfers.len() < max_connections
        && let Some(segment) = pending_segments.pop_front()
    {
        save_hls_checkpoint(
            inner,
            task_id,
            is_audio,
            segment.index,
            DownloadSegmentState::Active,
            0,
        )?;
        spawn_hls_segment_transfer(
            &mut transfers,
            inner,
            http,
            task_id,
            correlation_id,
            request,
            control,
            working_directory,
            track_prefix,
            durable_completed_bytes,
            &active_progress,
            &active_connections,
            &key_cache,
            segment,
        );
    }
    let mut paused = false;
    let mut cancelled = false;
    let mut first_error = None;
    while let Some(joined) = transfers.join_next().await {
        let (segment, staging_path, completed_path, outcome) =
            joined.map_err(|error| DownloadEngineError::Runtime(error.to_string()))?;
        active_progress
            .lock()
            .map_err(|_| DownloadEngineError::LockPoisoned)?
            .remove(&segment.index);
        match outcome {
            Ok(HlsSegmentDownloadOutcome::Completed { downloaded_bytes }) => {
                tokio::fs::rename(&staging_path, &completed_path).await?;
                save_hls_checkpoint(
                    inner,
                    task_id,
                    is_audio,
                    segment.index,
                    DownloadSegmentState::Completed,
                    downloaded_bytes,
                )?;
                let completed_bytes = durable_completed_bytes
                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                        current.checked_add(downloaded_bytes)
                    })
                    .map(|previous| previous + downloaded_bytes)
                    .map_err(|_| HttpDownloadError::LengthOverflow)?;
                completed_segments = completed_segments.saturating_add(1);
                let mut tasks = inner.lock_tasks()?;
                let state = tasks
                    .get_mut(&task_id)
                    .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
                state.transfer.downloaded_bytes = completed_bytes;
                inner.persist(state)?;
            }
            Ok(HlsSegmentDownloadOutcome::Paused) => {
                save_hls_checkpoint(
                    inner,
                    task_id,
                    is_audio,
                    segment.index,
                    DownloadSegmentState::Waiting,
                    0,
                )?;
                paused = true;
            }
            Ok(HlsSegmentDownloadOutcome::Cancelled) => {
                save_hls_checkpoint(
                    inner,
                    task_id,
                    is_audio,
                    segment.index,
                    DownloadSegmentState::Waiting,
                    0,
                )?;
                cancelled = true;
            }
            Err(error) => {
                save_hls_checkpoint(
                    inner,
                    task_id,
                    is_audio,
                    segment.index,
                    DownloadSegmentState::Waiting,
                    0,
                )?;
                first_error.get_or_insert(error);
            }
        }
        if !paused
            && !cancelled
            && first_error.is_none()
            && let Some(next) = pending_segments.pop_front()
        {
            save_hls_checkpoint(
                inner,
                task_id,
                is_audio,
                next.index,
                DownloadSegmentState::Active,
                0,
            )?;
            spawn_hls_segment_transfer(
                &mut transfers,
                inner,
                http,
                task_id,
                correlation_id,
                request,
                control,
                working_directory,
                track_prefix,
                durable_completed_bytes,
                &active_progress,
                &active_connections,
                &key_cache,
                next,
            );
        }
    }
    if let Some(error) = first_error {
        return Err(error.into());
    }
    Ok(HlsTrackTransferOutcome {
        completed_segments,
        paused,
        cancelled,
    })
}

async fn compute_hls_track_assembly_bytes(
    playlist: &crate::hls::HlsMediaPlaylist,
    working_directory: &Path,
    is_audio: bool,
) -> Result<u64, DownloadEngineError> {
    let prefix = if is_audio { "audio-" } else { "" };
    let mut total = 0_u64;
    let mut current_map_slot: Option<u32> = None;
    for segment in &playlist.segments {
        if let Some(map) = segment.map.as_ref()
            && current_map_slot != Some(map.map_slot)
        {
            current_map_slot = Some(map.map_slot);
            total = total
                .checked_add(
                    tokio::fs::metadata(hls_init_segment_path(
                        working_directory,
                        is_audio,
                        map.map_slot,
                    ))
                    .await?
                    .len(),
                )
                .ok_or(HttpDownloadError::LengthOverflow)?;
        }
        total = total
            .checked_add(
                tokio::fs::metadata(
                    working_directory.join(format!("{prefix}{:08}.segment", segment.index)),
                )
                .await?
                .len(),
            )
            .ok_or(HttpDownloadError::LengthOverflow)?;
    }
    Ok(total)
}

#[allow(clippy::too_many_arguments)]
async fn assemble_hls_track_file(
    inner: &Arc<DownloadEngineInner>,
    task_id: DownloadTaskId,
    control: &DownloadTransferControl,
    playlist: &crate::hls::HlsMediaPlaylist,
    working_directory: &Path,
    is_audio: bool,
    output_path: &Path,
    initial_copied: u64,
    total: u64,
) -> Result<(bool, bool, u64), DownloadEngineError> {
    let prefix = if is_audio { "audio-" } else { "" };
    let mut output = tokio::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(output_path)
        .await?;
    let mut buffer = vec![0_u8; 1024 * 1024];
    let mut copied = initial_copied;
    let mut paused = false;
    let mut cancelled = false;
    let mut current_map_slot: Option<u32> = None;
    'merge: for segment in &playlist.segments {
        if let Some(map) = segment.map.as_ref()
            && current_map_slot != Some(map.map_slot)
        {
            current_map_slot = Some(map.map_slot);
            let init_path = hls_init_segment_path(working_directory, is_audio, map.map_slot);
            let mut init_input = tokio::fs::File::open(init_path).await?;
            loop {
                if let Some(directive) = hls_stop_directive(control) {
                    paused = directive == TransferDirective::Pause;
                    cancelled = directive == TransferDirective::Cancel;
                    break 'merge;
                }
                let count = init_input.read(&mut buffer).await?;
                if count == 0 {
                    break;
                }
                output.write_all(&buffer[..count]).await?;
                copied += count as u64;
                publish_finishing_progress(
                    inner,
                    task_id,
                    DownloadFinishingProgress {
                        stage: DownloadFinishingStage::Concatenating,
                        completed: copied,
                        total: Some(total),
                    },
                    false,
                );
            }
        }
        let completed_path =
            working_directory.join(format!("{prefix}{:08}.segment", segment.index));
        let mut input = tokio::fs::File::open(completed_path).await?;
        loop {
            if let Some(directive) = hls_stop_directive(control) {
                paused = directive == TransferDirective::Pause;
                cancelled = directive == TransferDirective::Cancel;
                break 'merge;
            }
            let count = input.read(&mut buffer).await?;
            if count == 0 {
                break;
            }
            if let Some(directive) = hls_stop_directive(control) {
                paused = directive == TransferDirective::Pause;
                cancelled = directive == TransferDirective::Cancel;
                break 'merge;
            }
            output.write_all(&buffer[..count]).await?;
            copied += count as u64;
            publish_finishing_progress(
                inner,
                task_id,
                DownloadFinishingProgress {
                    stage: DownloadFinishingStage::Concatenating,
                    completed: copied,
                    total: Some(total),
                },
                false,
            );
            tokio::task::yield_now().await;
        }
    }
    if !paused && !cancelled {
        output.flush().await?;
        output.sync_all().await?;
    }
    drop(output);
    if let Some(directive) = hls_stop_directive(control) {
        paused = directive == TransferDirective::Pause;
        cancelled = directive == TransferDirective::Cancel;
    }
    Ok((paused, cancelled, copied))
}

pub(crate) async fn run_hls_task(
    inner: Arc<DownloadEngineInner>,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    request: &DownloadRequest,
    hls: &crate::HlsDownloadRequest,
    http: &HttpDownloadClient,
) -> Result<(), DownloadEngineError> {
    let started_at = Instant::now();
    let (playlist, server_observation, stored_plan) = resolve_hls_playlist_plan(
        &inner,
        task_id,
        correlation_id,
        request,
        &hls.playlist_url,
        false,
        http,
        started_at,
    )
    .await?;
    let (audio_playlist, stored_audio_plan) = match hls.audio_playlist_url.as_deref() {
        Some(audio_url) => {
            let (audio_pl, _, stored_audio) = resolve_hls_playlist_plan(
                &inner,
                task_id,
                correlation_id,
                request,
                audio_url,
                true,
                http,
                started_at,
            )
            .await?;
            (Some(audio_pl), stored_audio)
        }
        None => (None, None),
    };
    let encrypted_segment_count = playlist
        .segments
        .iter()
        .filter(|segment| {
            matches!(
                segment.encryption,
                crate::hls::HlsSegmentEncryption::Aes128 { .. }
            )
        })
        .count();
    let key_slot_count = playlist
        .segments
        .iter()
        .filter_map(|segment| match segment.encryption {
            crate::hls::HlsSegmentEncryption::Aes128 { key_slot, .. } => Some(key_slot),
            crate::hls::HlsSegmentEncryption::None => None,
        })
        .collect::<HashSet<_>>()
        .len();
    let explicit_iv_count = playlist
        .segments
        .iter()
        .filter(|segment| {
            matches!(
                segment.encryption,
                crate::hls::HlsSegmentEncryption::Aes128 {
                    explicit_iv: Some(_),
                    ..
                }
            )
        })
        .count();
    if encrypted_segment_count > 0 {
        info!(
            event = "download.hls_encryption.configured",
            %correlation_id,
            ?task_id,
            encrypted_segment_count,
            key_slot_count,
            explicit_iv_count,
            "HLS AES-128 transfer configuration accepted"
        );
    }
    let has_map_segments = playlist
        .segments
        .iter()
        .any(|segment| segment.map.is_some())
        || audio_playlist
            .as_ref()
            .is_some_and(|audio| audio.segments.iter().any(|segment| segment.map.is_some()));
    let default_extension = if audio_playlist.is_some() || has_map_segments {
        "mp4"
    } else {
        "ts"
    };
    let fallback_file_name = url::Url::parse(&playlist.final_url)
        .ok()
        .and_then(|url| {
            Path::new(url.path())
                .file_stem()
                .map(|stem| format!("{}.{default_extension}", stem.to_string_lossy()))
        })
        .unwrap_or_else(|| format!("video.{default_extension}"));
    let mut probe = DownloadProbe {
        final_url: playlist.final_url.clone(),
        file_name: Some(fallback_file_name),
        total_bytes: None,
        supports_ranges: false,
        content_type: Some("application/vnd.apple.mpegurl".into()),
        validator: crate::ResourceValidator::default(),
        media: Some(crate::DownloadMediaProbe::Hls(crate::HlsProbe {
            is_master: false,
            variants: Vec::new(),
            audio_tracks: Vec::new(),
        })),
        resolution: None,
        server_observation: Some(server_observation),
    };
    let effective_request = if has_map_segments
        && stored_plan.is_none()
        && audio_playlist.is_none()
        && let Some(current_name) = request.file_name.as_deref()
        && Path::new(current_name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ts"))
    {
        let mut updated_name = PathBuf::from(current_name);
        updated_name.set_extension("mp4");
        let new_name = updated_name.to_string_lossy().into_owned();
        let mut tasks = inner.lock_tasks()?;
        let state = tasks
            .get_mut(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        state.task.set_file_name(new_name, now_unix_ms());
        inner.persist(state)?;
        state.task.request().clone()
    } else {
        request.clone()
    };
    let request = &effective_request;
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
    let working_directory = hls_working_directory(request, task_id);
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
    let total_segment_count = playlist.segments.len()
        + audio_playlist
            .as_ref()
            .map_or(0, |audio| audio.segments.len());
    info!(
        event = "download.hls_transfer.started",
        %correlation_id,
        ?task_id,
        proxy_mode = proxy_mode_name(http.network_proxy_mode()),
        proxy_source = http.network_proxy_source(),
        segment_count = total_segment_count,
        dual_track = audio_playlist.is_some(),
        has_map_segments,
        requested_connections = request.connection_limit.unwrap_or(1),
        "HLS media transfer started"
    );

    let durable_completed_bytes = Arc::new(AtomicU64::new(0));
    let mut completed_segments = 0_usize;
    let mut paused = false;
    let mut cancelled = false;

    let video_outcome = transfer_hls_track(
        &inner,
        http,
        task_id,
        correlation_id,
        request,
        &control,
        &working_directory,
        &playlist,
        stored_plan.as_ref(),
        false,
        &durable_completed_bytes,
    )
    .await?;
    completed_segments = completed_segments.saturating_add(video_outcome.completed_segments);
    paused |= video_outcome.paused;
    cancelled |= video_outcome.cancelled;

    if !paused
        && !cancelled
        && let Some(audio_pl) = audio_playlist.as_ref()
    {
        let audio_outcome = transfer_hls_track(
            &inner,
            http,
            task_id,
            correlation_id,
            request,
            &control,
            &working_directory,
            audio_pl,
            stored_audio_plan.as_ref(),
            true,
            &durable_completed_bytes,
        )
        .await?;
        completed_segments = completed_segments.saturating_add(audio_outcome.completed_segments);
        paused |= audio_outcome.paused;
        cancelled |= audio_outcome.cancelled;
    }

    let mut completed_bytes = durable_completed_bytes.load(Ordering::Acquire);
    if !paused && !cancelled {
        let mut tasks = inner.lock_tasks()?;
        let state = tasks
            .get_mut(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        match hls_stop_directive(&control) {
            Some(TransferDirective::Pause) => paused = true,
            Some(TransferDirective::Cancel) => cancelled = true,
            Some(TransferDirective::Running) | None => {
                state.transfer.downloaded_bytes = completed_bytes;
                probe.total_bytes = Some(completed_bytes);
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
        let mut total =
            compute_hls_track_assembly_bytes(&playlist, &working_directory, false).await?;
        if let Some(audio_pl) = audio_playlist.as_ref() {
            total = total
                .checked_add(
                    compute_hls_track_assembly_bytes(audio_pl, &working_directory, true).await?,
                )
                .ok_or(HttpDownloadError::LengthOverflow)?;
        }
        let mut copied = 0_u64;
        publish_finishing_progress(
            &inner,
            task_id,
            DownloadFinishingProgress {
                stage: DownloadFinishingStage::Concatenating,
                completed: 0,
                total: Some(total),
            },
            true,
        );
        info!(event = "download.hls_finalize.stage", %correlation_id, ?task_id, stage = "concatenating", "HLS finalization stage changed");
        if let Some(audio_pl) = audio_playlist.as_ref() {
            let video_track_path = working_directory.join("video.track");
            let audio_track_path = working_directory.join("audio.track");
            let (v_paused, v_cancelled, next_copied) = assemble_hls_track_file(
                &inner,
                task_id,
                &control,
                &playlist,
                &working_directory,
                false,
                &video_track_path,
                copied,
                total,
            )
            .await?;
            copied = next_copied;
            paused |= v_paused;
            cancelled |= v_cancelled;
            if !paused && !cancelled {
                let (a_paused, a_cancelled, _) = assemble_hls_track_file(
                    &inner,
                    task_id,
                    &control,
                    audio_pl,
                    &working_directory,
                    true,
                    &audio_track_path,
                    copied,
                    total,
                )
                .await?;
                paused |= a_paused;
                cancelled |= a_cancelled;
            }
            if !paused && !cancelled {
                let finalize_started_at = Instant::now();
                let configured_ffmpeg = inner
                    .ffmpeg_executable
                    .lock()
                    .map_err(|_| DownloadEngineError::LockPoisoned)?
                    .clone();
                let ffmpeg_resolution =
                    crate::media::resolve_ffmpeg_executable(configured_ffmpeg.as_deref())
                        .ok_or(DownloadEngineError::FfmpegUnavailable)?;
                match crate::media::detect_ffmpeg_version(&ffmpeg_resolution.executable, &control)
                    .await
                {
                    Ok(crate::media::MediaProcessOutcome::Completed) => {}
                    Ok(crate::media::MediaProcessOutcome::Paused) => paused = true,
                    Ok(crate::media::MediaProcessOutcome::Cancelled) => cancelled = true,
                    Err(error) => return Err(DownloadEngineError::media_process(error)),
                }
                if !paused && !cancelled {
                    let mux_micros = playlist
                        .segments
                        .iter()
                        .map(|segment| segment.duration_millis)
                        .sum::<u64>();
                    let mux_total = (mux_micros > 0).then_some(mux_micros.saturating_mul(1000));
                    publish_finishing_progress(
                        &inner,
                        task_id,
                        DownloadFinishingProgress {
                            stage: DownloadFinishingStage::Muxing,
                            completed: 0,
                            total: mux_total,
                        },
                        true,
                    );
                    info!(event = "download.hls_finalize.stage", %correlation_id, ?task_id, stage = "muxing", "HLS finalization stage changed");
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
                                    total: mux_total,
                                },
                                force,
                            )
                        },
                    )
                    .await
                    {
                        Ok(crate::media::MediaProcessOutcome::Completed) => {}
                        Ok(crate::media::MediaProcessOutcome::Paused) => paused = true,
                        Ok(crate::media::MediaProcessOutcome::Cancelled) => cancelled = true,
                        Err(error) => {
                            let _ = remove_async_file_if_exists(&temporary_path).await;
                            warn!(
                                event = "download.hls_finalize.failed",
                                %correlation_id,
                                ?task_id,
                                error_kind = error.kind(),
                                exit_code = error.exit_code(),
                                native_error_code = error.native_error_code(),
                                elapsed_ms = finalize_started_at.elapsed().as_millis(),
                                "HLS dual-track FFmpeg stream-copy mux failed"
                            );
                            return Err(DownloadEngineError::media_process(error));
                        }
                    }
                }
            }
        } else {
            let (track_paused, track_cancelled, _) = assemble_hls_track_file(
                &inner,
                task_id,
                &control,
                &playlist,
                &working_directory,
                false,
                &temporary_path,
                copied,
                total,
            )
            .await?;
            paused |= track_paused;
            cancelled |= track_cancelled;
        }
        if !paused && !cancelled {
            publish_finishing_progress(
                &inner,
                task_id,
                DownloadFinishingProgress {
                    stage: DownloadFinishingStage::Concatenating,
                    completed: total,
                    total: Some(total),
                },
                true,
            );
            completed_bytes = tokio::fs::metadata(&temporary_path).await?.len();
        }
        if let Some(directive) = hls_stop_directive(&control) {
            paused = directive == TransferDirective::Pause;
            cancelled = directive == TransferDirective::Cancel;
        }
    }
    if paused {
        remove_hls_cancel_artifact(
            &temporary_path,
            "merge_artifact",
            false,
            task_id,
            correlation_id,
            Instant::now(),
        )
        .await?;
        let mut tasks = inner.lock_tasks()?;
        let state = tasks
            .get_mut(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        state.transfer.downloaded_bytes = completed_bytes;
        state
            .task
            .transition_to(DownloadStatus::Paused, now_unix_ms())?;
        inner.persist(state)?;
        state.control = None;
        inner.emit(DownloadEvent::TaskChanged {
            task: Box::new(state.task.clone()),
        });
        info!(
            event = "download.hls_transfer.paused",
            %correlation_id,
            ?task_id,
            proxy_mode = proxy_mode_name(http.network_proxy_mode()),
            proxy_source = http.network_proxy_source(),
            completed_segments,
            downloaded_bytes = completed_bytes,
            elapsed_ms = started_at.elapsed().as_millis(),
            "HLS media transfer paused"
        );
        return Ok(());
    }
    if cancelled {
        let _ = validate_hls_artifact(&working_directory, true)?;
        let _ = validate_hls_artifact(&temporary_path, false)?;
        let cleanup_started = Instant::now();
        let staging_cleanup = remove_hls_cancel_artifact(
            &working_directory,
            "segment_staging",
            true,
            task_id,
            correlation_id,
            cleanup_started,
        )
        .await;
        let merge_cleanup = remove_hls_cancel_artifact(
            &temporary_path,
            "merge_artifact",
            false,
            task_id,
            correlation_id,
            cleanup_started,
        )
        .await;
        staging_cleanup?;
        merge_cleanup?;
        inner.store.clear_hls_transfer_plan(task_id)?;
        let mut tasks = inner.lock_tasks()?;
        let state = tasks
            .get_mut(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        state.transfer.downloaded_bytes = completed_bytes;
        state
            .task
            .transition_to(DownloadStatus::Cancelled, now_unix_ms())?;
        inner.persist(state)?;
        state.control = None;
        inner.emit(DownloadEvent::TaskChanged {
            task: Box::new(state.task.clone()),
        });
        info!(
            event = "download.hls_transfer.cancelled",
            %correlation_id,
            ?task_id,
            proxy_mode = proxy_mode_name(http.network_proxy_mode()),
            proxy_source = http.network_proxy_source(),
            downloaded_bytes = completed_bytes,
            elapsed_ms = started_at.elapsed().as_millis(),
            "HLS media transfer cancelled"
        );
        return Ok(());
    }

    {
        let prepared_bytes = tokio::fs::metadata(&temporary_path).await?.len();
        let mut tasks = inner.lock_tasks()?;
        let state = tasks
            .get_mut(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        state.transfer.prepared_size_bytes = Some(prepared_bytes);
        inner.persist(state)?;
    }

    if let Some(directive) = hls_stop_directive(&control) {
        remove_hls_cancel_artifact(
            &temporary_path,
            "merge_artifact",
            false,
            task_id,
            correlation_id,
            Instant::now(),
        )
        .await?;
        let status = match directive {
            TransferDirective::Pause => DownloadStatus::Paused,
            TransferDirective::Cancel => {
                remove_hls_cancel_artifact(
                    &working_directory,
                    "segment_staging",
                    true,
                    task_id,
                    correlation_id,
                    Instant::now(),
                )
                .await?;
                inner.store.clear_hls_transfer_plan(task_id)?;
                DownloadStatus::Cancelled
            }
            TransferDirective::Running => unreachable!("stop helper returned Running"),
        };
        transition_transfer_to_terminal(&inner, task_id, status, completed_bytes)?;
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
    info!(event = "download.hls_finalize.stage", %correlation_id, ?task_id, stage = "publishing", "HLS finalization stage changed");
    http.commit_prepared(PreparedDownload {
        temporary_path,
        final_path,
        downloaded_bytes: completed_bytes,
    })
    .await?;
    commit_completed_state(&inner, task_id)?;
    let cleanup_started_at = Instant::now();
    if let Err(error) = tokio::fs::remove_dir_all(&working_directory).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        warn!(
            event = "download.hls_cleanup.failed",
            %correlation_id,
            ?task_id,
            reason = "completed",
            artifact_kind = "segment_directory",
            native_error_code = error.raw_os_error(),
            elapsed_ms = cleanup_started_at.elapsed().as_millis(),
            "HLS task staging cleanup failed"
        );
    }
    info!(
        event = "download.hls_transfer.completed",
        %correlation_id,
        ?task_id,
        proxy_mode = proxy_mode_name(http.network_proxy_mode()),
        proxy_source = http.network_proxy_source(),
        segment_count = playlist.segments.len(),
        downloaded_bytes = completed_bytes,
        elapsed_ms = started_at.elapsed().as_millis(),
        "HLS media transfer completed"
    );
    Ok(())
}

pub(crate) fn hls_plan_is_compatible(
    stored: &crate::storage::StoredHlsTransferPlan,
    current: &crate::hls::HlsMediaPlaylist,
) -> bool {
    stored_hls_plan_is_valid(stored)
        && stored.media_sequence == current.media_sequence
        && stored.segments.len() == current.segments.len()
        && stored
            .segments
            .iter()
            .zip(&current.segments)
            .all(|(stored, current)| {
                stored.media.index == current.index
                    && stored.media.sequence == current.sequence
                    && stored.media.duration_millis == current.duration_millis
                    && hls_encryption_is_compatible(&stored.media.encryption, &current.encryption)
                    && hls_map_is_compatible(stored.media.map.as_ref(), current.map.as_ref())
            })
}

pub(crate) fn hls_map_is_compatible(
    stored: Option<&crate::hls::HlsMapSegment>,
    current: Option<&crate::hls::HlsMapSegment>,
) -> bool {
    match (stored, current) {
        (None, None) => true,
        (Some(stored), Some(current)) => {
            stored.map_slot == current.map_slot
                && stored.byte_range == current.byte_range
                && hls_encryption_is_compatible(&stored.encryption, &current.encryption)
        }
        _ => false,
    }
}

pub(crate) fn hls_encryption_is_compatible(
    stored: &crate::hls::HlsSegmentEncryption,
    current: &crate::hls::HlsSegmentEncryption,
) -> bool {
    match (stored, current) {
        (crate::hls::HlsSegmentEncryption::None, crate::hls::HlsSegmentEncryption::None) => true,
        (
            crate::hls::HlsSegmentEncryption::Aes128 {
                key_slot: stored_slot,
                explicit_iv: stored_iv,
                ..
            },
            crate::hls::HlsSegmentEncryption::Aes128 {
                key_slot: current_slot,
                explicit_iv: current_iv,
                ..
            },
        ) => stored_slot == current_slot && stored_iv == current_iv,
        _ => false,
    }
}

pub(crate) fn stored_hls_plan_is_valid(plan: &crate::storage::StoredHlsTransferPlan) -> bool {
    if plan.segments.is_empty()
        || plan.segments.len() > crate::hls::MAX_HLS_MEDIA_SEGMENTS
        || plan.final_url.len() > crate::MAX_HLS_VARIANT_URL_BYTES
        || url::Url::parse(&plan.final_url)
            .ok()
            .is_none_or(|url| !matches!(url.scheme(), "http" | "https"))
    {
        return false;
    }
    let mut aggregate_url_bytes = 0_usize;
    let mut key_slots = HashMap::<u32, (&str, Option<[u8; 16]>)>::new();
    let mut map_slots = HashMap::<u32, (&str, Option<crate::hls::HlsByteRange>)>::new();
    plan.segments
        .iter()
        .enumerate()
        .all(|(expected_index, segment)| {
            aggregate_url_bytes = aggregate_url_bytes.saturating_add(segment.media.url.len());
            let encryption_is_valid = match &segment.media.encryption {
                crate::hls::HlsSegmentEncryption::None => true,
                crate::hls::HlsSegmentEncryption::Aes128 {
                    key_url,
                    key_slot,
                    explicit_iv,
                } => {
                    aggregate_url_bytes = aggregate_url_bytes.saturating_add(key_url.len());
                    if let Some((known_url, known_iv)) = key_slots.get(key_slot) {
                        *known_url == key_url && *known_iv == *explicit_iv
                    } else {
                        key_slots.insert(*key_slot, (key_url, *explicit_iv));
                        key_url.len() <= crate::MAX_HLS_VARIANT_URL_BYTES
                            && url::Url::parse(key_url)
                                .ok()
                                .is_some_and(|url| matches!(url.scheme(), "http" | "https"))
                    }
                }
            };
            let map_is_valid = match &segment.media.map {
                None => true,
                Some(map) => {
                    aggregate_url_bytes = aggregate_url_bytes.saturating_add(map.url.len());
                    if let Some((known_url, known_range)) = map_slots.get(&map.map_slot) {
                        *known_url == map.url && *known_range == map.byte_range
                    } else {
                        map_slots.insert(map.map_slot, (&map.url, map.byte_range));
                        map.url.len() <= crate::MAX_HLS_VARIANT_URL_BYTES
                            && url::Url::parse(&map.url)
                                .ok()
                                .is_some_and(|url| matches!(url.scheme(), "http" | "https"))
                    }
                }
            };
            encryption_is_valid
                && map_is_valid
                && usize::try_from(segment.media.index).ok() == Some(expected_index)
                && plan
                    .media_sequence
                    .checked_add(u64::from(segment.media.index))
                    == Some(segment.media.sequence)
                && segment.media.url.len() <= crate::MAX_HLS_VARIANT_URL_BYTES
                && aggregate_url_bytes <= crate::hls::MAX_HLS_MEDIA_URL_BYTES
                && url::Url::parse(&segment.media.url)
                    .ok()
                    .is_some_and(|url| matches!(url.scheme(), "http" | "https"))
        })
}

pub(crate) fn hls_stop_directive(control: &DownloadTransferControl) -> Option<TransferDirective> {
    let directive = control.current_directive();
    (directive != TransferDirective::Running).then_some(directive)
}

pub(crate) async fn remove_hls_cancel_artifact(
    path: &Path,
    artifact_kind: &'static str,
    directory: bool,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    started_at: Instant,
) -> Result<(), std::io::Error> {
    let _ = validate_hls_artifact(path, directory)?;
    let result = if directory {
        tokio::fs::remove_dir_all(path).await
    } else {
        tokio::fs::remove_file(path).await
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => {
            warn!(
                event = "download.hls_cleanup.failed",
                %correlation_id,
                ?task_id,
                reason = "cancelled",
                artifact_kind,
                native_error_code = error.raw_os_error(),
                elapsed_ms = started_at.elapsed().as_millis(),
                "HLS cancellation cleanup failed"
            );
            Err(error)
        }
    }
}

pub(crate) async fn cleanup_hls_segment_attempt_files(
    staging_path: &Path,
    ciphertext_path: &Path,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    segment_index: u32,
    reason: &'static str,
) -> Result<(), HttpDownloadError> {
    let _ = validate_hls_artifact(staging_path, false)?;
    let _ = validate_hls_artifact(ciphertext_path, false)?;
    let started_at = Instant::now();
    let mut first_error = None;
    for (path, artifact_kind) in [
        (staging_path, "segment_staging"),
        (ciphertext_path, "segment_ciphertext"),
    ] {
        if let Err(error) = tokio::fs::remove_file(path).await
            && error.kind() != std::io::ErrorKind::NotFound
        {
            warn!(
                event = "download.hls_cleanup.failed",
                %correlation_id,
                ?task_id,
                segment_index,
                reason,
                artifact_kind,
                native_error_code = error.raw_os_error(),
                elapsed_ms = started_at.elapsed().as_millis(),
                "HLS segment staging cleanup failed"
            );
            first_error.get_or_insert(error);
        }
    }
    match first_error {
        Some(error) => Err(error.into()),
        None => Ok(()),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn download_hls_segment_attempt<F>(
    http: &HttpDownloadClient,
    request: &DownloadRequest,
    segment: &crate::hls::HlsMediaSegment,
    staging_path: &PathBuf,
    ciphertext_path: &PathBuf,
    control: &DownloadTransferControl,
    key_cache: &HlsKeyCache,
    on_progress: F,
) -> Result<HlsSegmentDownloadOutcome, HttpDownloadError>
where
    F: FnMut(u64),
{
    let crate::hls::HlsSegmentEncryption::Aes128 {
        key_url,
        key_slot,
        explicit_iv,
    } = &segment.encryption
    else {
        return http
            .download_hls_segment(request, &segment.url, staging_path, control, on_progress)
            .await;
    };
    let cache = key_cache
        .get(key_slot)
        .ok_or(HttpDownloadError::HlsResourceChanged)?;
    let key = {
        let mut cached = cache.lock().await;
        if let Some(key) = *cached {
            key
        } else {
            match http.fetch_hls_aes128_key(request, key_url, control).await? {
                HlsKeyFetchOutcome::Loaded(key) => {
                    *cached = Some(key);
                    key
                }
                HlsKeyFetchOutcome::Paused => return Ok(HlsSegmentDownloadOutcome::Paused),
                HlsKeyFetchOutcome::Cancelled => {
                    return Ok(HlsSegmentDownloadOutcome::Cancelled);
                }
            }
        }
    };
    let downloaded = http
        .download_hls_segment(request, &segment.url, ciphertext_path, control, on_progress)
        .await?;
    if !matches!(downloaded, HlsSegmentDownloadOutcome::Completed { .. }) {
        return Ok(downloaded);
    }
    let iv = explicit_iv.unwrap_or_else(|| hls_sequence_iv(segment.sequence));
    let decrypted =
        decrypt_hls_aes128_segment(ciphertext_path, staging_path, key, iv, control).await;
    match tokio::fs::remove_file(ciphertext_path).await {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    decrypted
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_hls_segment_transfer(
    transfers: &mut tokio::task::JoinSet<HlsSegmentTransferResult>,
    inner: &Arc<DownloadEngineInner>,
    http: &HttpDownloadClient,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    request: &DownloadRequest,
    control: &DownloadTransferControl,
    working_directory: &Path,
    track_prefix: &'static str,
    durable_completed_bytes: &Arc<AtomicU64>,
    active_progress: &Arc<Mutex<HashMap<u32, u64>>>,
    active_connections: &Arc<AtomicU16>,
    key_cache: &HlsKeyCache,
    segment: crate::hls::HlsMediaSegment,
) {
    let http = http.clone();
    let request = request.clone();
    let control = control.clone();
    let progress_inner = Arc::clone(inner);
    let durable_completed_bytes = Arc::clone(durable_completed_bytes);
    let active_progress = Arc::clone(active_progress);
    let active_connections = Arc::clone(active_connections);
    let key_cache = Arc::clone(key_cache);
    let staging_path = working_directory.join(format!("{track_prefix}{:08}.part", segment.index));
    let ciphertext_path =
        working_directory.join(format!("{track_prefix}{:08}.encrypted.part", segment.index));
    let completed_path =
        working_directory.join(format!("{track_prefix}{:08}.segment", segment.index));
    active_connections.fetch_add(1, Ordering::AcqRel);
    transfers.spawn(async move {
        let mut attempt = 1_u32;
        let outcome = loop {
            let callback_inner = Arc::clone(&progress_inner);
            let callback_progress = Arc::clone(&active_progress);
            let callback_completed = Arc::clone(&durable_completed_bytes);
            let callback_active = Arc::clone(&active_connections);
            let outcome = download_hls_segment_attempt(
                &http,
                &request,
                &segment,
                &staging_path,
                &ciphertext_path,
                &control,
                &key_cache,
                move |segment_bytes| {
                    let active_bytes = callback_progress
                        .lock()
                        .map(|mut values| {
                            values.insert(segment.index, segment_bytes);
                            values.values().copied().sum::<u64>()
                        })
                        .unwrap_or_default();
                    publish_transfer_progress(
                        &callback_inner,
                        task_id,
                        callback_completed
                            .load(Ordering::Acquire)
                            .saturating_add(active_bytes),
                        None,
                        callback_active.load(Ordering::Acquire),
                        None,
                        None,
                    );
                },
            )
            .await;
            match outcome {
                Err(error) if should_retry_transfer(attempt, &error) => {
                    if let Ok(mut values) = active_progress.lock() {
                        values.insert(segment.index, 0);
                    }
                    let delay = transfer_retry_delay(attempt);
                    if let Err(cleanup_error) = cleanup_hls_segment_attempt_files(
                        &staging_path,
                        &ciphertext_path,
                        task_id,
                        correlation_id,
                        segment.index,
                        "segment_retry",
                    )
                    .await
                    {
                        break Err(cleanup_error);
                    }
                    warn!(
                        event = "download.hls_segment_retry.scheduled",
                        %correlation_id,
                        ?task_id,
                        segment_index = segment.index,
                        failed_attempt = attempt,
                        next_attempt = attempt + 1,
                        delay_ms = delay.as_millis(),
                        error_kind = error.kind(),
                        "transient HLS segment failure scheduled for retry"
                    );
                    attempt += 1;
                    let _ = control.wait_for_stop_or_timeout(delay).await;
                }
                terminal => {
                    if !matches!(terminal, Ok(HlsSegmentDownloadOutcome::Completed { .. }))
                        && let Err(cleanup_error) = cleanup_hls_segment_attempt_files(
                            &staging_path,
                            &ciphertext_path,
                            task_id,
                            correlation_id,
                            segment.index,
                            "segment_terminal",
                        )
                        .await
                    {
                        break Err(cleanup_error);
                    }
                    break terminal;
                }
            }
        };
        active_connections.fetch_sub(1, Ordering::AcqRel);
        (segment, staging_path, completed_path, outcome)
    });
}

pub(crate) fn hls_working_directory(request: &DownloadRequest, task_id: DownloadTaskId) -> PathBuf {
    request
        .save_directory
        .join(format!(".nxtools-hls-{}", task_id.as_uuid()))
}

fn validate_hls_artifact(path: &Path, directory: bool) -> Result<bool, std::io::Error> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if metadata.is_dir() != directory {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "HLS cleanup artifact has an unexpected type",
        ));
    }
    if metadata.permissions().readonly() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "HLS cleanup artifact is read-only",
        ));
    }
    Ok(true)
}

pub(crate) fn remove_hls_owned_artifacts(
    request: &DownloadRequest,
    task_id: DownloadTaskId,
    temporary_path: Option<&Path>,
    correlation_id: uuid::Uuid,
    reason: &'static str,
    started_at: Instant,
) -> Result<(), std::io::Error> {
    let working_directory = hls_working_directory(request, task_id);
    let _ = validate_hls_artifact(&working_directory, true)?;
    if let Some(path) = temporary_path {
        let _ = validate_hls_artifact(path, false)?;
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
        "segment_directory",
        true,
        task_id,
        correlation_id,
        reason,
        started_at,
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn remove_hls_artifact(
    path: &Path,
    artifact_kind: &'static str,
    directory: bool,
    task_id: DownloadTaskId,
    correlation_id: uuid::Uuid,
    reason: &'static str,
    started_at: Instant,
) -> Result<(), std::io::Error> {
    let result = if directory {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => {
            warn!(
                event = "download.hls_cleanup.failed",
                %correlation_id,
                ?task_id,
                reason,
                artifact_kind,
                native_error_code = error.raw_os_error(),
                elapsed_ms = started_at.elapsed().as_millis(),
                "HLS task-owned artifact cleanup failed"
            );
            Err(error)
        }
    }
}
