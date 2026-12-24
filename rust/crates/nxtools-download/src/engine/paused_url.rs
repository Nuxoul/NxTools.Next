use std::io::{Read, Seek, SeekFrom};

use super::*;
use crate::{
    DownloadPausedUrlReplacement, DownloadResolutionControl, DownloadResolutionOperation,
    DownloadServerObservation,
};

const MAX_CONTINUITY_SAMPLE_BYTES: u64 = 4096;

enum LoadedReplaceablePlan {
    Ordinary(Option<TransferPlan>),
    Hls {
        video: Option<crate::storage::StoredHlsTransferPlan>,
        audio: Option<crate::storage::StoredHlsTransferPlan>,
    },
    Dash(Option<crate::storage::StoredDashTransferPlan>),
}

enum ResolvedReplacement {
    Ordinary {
        probe: DownloadProbe,
        plan: Option<TransferPlan>,
    },
    Hls {
        probe: DownloadProbe,
        media: crate::HlsDownloadRequest,
        video_playlist: crate::hls::HlsMediaPlaylist,
        audio_playlist: Option<crate::hls::HlsMediaPlaylist>,
        has_stored_video: bool,
        has_stored_audio: bool,
    },
    Dash {
        probe: DownloadProbe,
        manifest: crate::dash::DashManifest,
        has_stored_plan: bool,
    },
}

#[derive(Clone)]
pub(super) struct PausedUrlReplacement {
    operation: DownloadResolutionOperation,
    revision: u64,
    pub(super) active: bool,
}

impl EngineTaskState {
    pub(super) fn cancel_paused_url_candidate(&self) {
        if let Some(candidate) = &self.paused_url_replacement
            && candidate.active
        {
            candidate.operation.control.cancel();
        }
    }
}

impl DownloadEngine {
    pub fn paused_url_replacement_revision(
        &self,
        task_id: DownloadTaskId,
    ) -> Result<u64, DownloadEngineError> {
        let tasks = self.inner.lock_tasks()?;
        let state = tasks
            .get(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        Ok(state
            .paused_url_replacement
            .as_ref()
            .map_or(0, |candidate| candidate.revision))
    }

    pub fn replace_paused_url_with_control(
        &self,
        replacement: DownloadPausedUrlReplacement,
        correlation_id: uuid::Uuid,
        control: DownloadResolutionControl,
    ) -> Result<(), DownloadEngineError> {
        let started = Instant::now();
        let task_id = replacement.task_id;
        let operation_id = replacement.operation_id;
        info!(
            event = "download.paused_url.requested",
            %correlation_id, %operation_id, ?task_id,
            generation = replacement.generation,
            "paused download source replacement requested"
        );
        let result = self.replace_paused_url_candidate(replacement, correlation_id, control);
        match &result {
            Ok(()) => info!(
                event = "download.paused_url.completed",
                %correlation_id, %operation_id, ?task_id,
                elapsed_ms = started.elapsed().as_millis(),
                "paused download source replacement committed"
            ),
            Err(error) => warn!(
                event = "download.paused_url.failed",
                %correlation_id, %operation_id, ?task_id,
                fault_code = ?error.fault().code,
                native_error_code = match error {
                    DownloadEngineError::Storage(DownloadStorageError::Sqlite(rusqlite::Error::SqliteFailure(native, _))) => Some(native.extended_code),
                    _ => error.io_error().and_then(std::io::Error::raw_os_error),
                },
                elapsed_ms = started.elapsed().as_millis(),
                "paused download source replacement did not commit"
            ),
        }
        result
    }

    fn run_blocking_http_with_operation<T, F, Fut>(
        &self,
        certificate_policy: crate::DownloadCertificatePolicy,
        route_override: nxtools_core::NetworkRouteOverride,
        operation: &DownloadResolutionOperation,
        work: F,
    ) -> Result<T, DownloadEngineError>
    where
        T: Send + 'static,
        F: FnOnce(HttpDownloadClient) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, HttpDownloadError>> + Send + 'static,
    {
        operation.check()?;
        let (client, _) = self
            .inner
            .http_for_operation_traced_for_route(certificate_policy, route_override)?;
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let inner = Arc::clone(&self.inner);
        let op = operation.clone();
        self.inner.spawn_owned_worker(async move {
            let result = {
                let future = work(client);
                tokio::pin!(future);
                loop {
                    tokio::select! {
                        result = &mut future => break result.map_err(DownloadEngineError::from),
                        () = tokio::time::sleep(Duration::from_millis(10)) => {
                            if inner.draining.load(Ordering::SeqCst) {
                                break Err(DownloadEngineError::Draining);
                            }
                            if let Err(error) = op.check() {
                                break Err(error.into());
                            }
                        }
                    }
                }
            };
            let _ = sender.send(result);
        })?;
        loop {
            match receiver.recv_timeout(Duration::from_millis(10)) {
                Ok(result) => return result,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => operation.check()?,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(DownloadEngineError::Runtime(
                        "HTTP verification worker disconnected".into(),
                    ));
                }
            }
        }
    }

    fn verify_ordinary_byte_continuity(
        &self,
        task_id: DownloadTaskId,
        candidate_request: &DownloadRequest,
        probe: &DownloadProbe,
        plan: &TransferPlan,
        temporary_path: Option<&Path>,
        operation: &DownloadResolutionOperation,
    ) -> Result<(), DownloadEngineError> {
        let total_bytes = plan
            .total_bytes()
            .ok_or(DownloadEngineError::ResourceChanged(task_id))?;
        let written_regions = plan
            .segments()
            .iter()
            .filter(|segment| segment.downloaded_bytes() > 0)
            .map(|segment| (segment.start_byte(), segment.downloaded_bytes()))
            .collect::<Vec<_>>();
        if written_regions.is_empty() {
            let last_modified_matches = plan.validator().last_modified.is_some()
                && plan.validator().last_modified == probe.validator.last_modified;
            let strong_conflict = plan.validator().if_range().is_some()
                && probe.validator.if_range().is_some()
                && plan.validator().etag.is_some()
                && probe.validator.etag.is_some()
                && plan.validator().etag != probe.validator.etag;
            if strong_conflict && !last_modified_matches {
                return Err(DownloadEngineError::ResourceChanged(task_id));
            }
            return Ok(());
        }
        let temp_path = temporary_path.ok_or(DownloadEngineError::ResourceChanged(task_id))?;
        let mut file = std::fs::File::open(temp_path)
            .map_err(|_| DownloadEngineError::ResourceChanged(task_id))?;
        let file_len = file
            .metadata()
            .map_err(|_| DownloadEngineError::ResourceChanged(task_id))?
            .len();

        let (first_start, first_len) = written_regions[0];
        let first_end = first_start + first_len.min(MAX_CONTINUITY_SAMPLE_BYTES) - 1;
        let mut sample_ranges = vec![(first_start, first_end)];

        let (last_start, last_len) = written_regions[written_regions.len() - 1];
        let last_end = last_start + last_len - 1;
        let tail_start = last_end
            .saturating_sub(MAX_CONTINUITY_SAMPLE_BYTES - 1)
            .max(last_start);
        if (tail_start, last_end) != (first_start, first_end) {
            sample_ranges.push((tail_start, last_end));
        }

        for (start, end) in sample_ranges {
            operation.check()?;
            if end >= file_len || end >= total_bytes {
                return Err(DownloadEngineError::ResourceChanged(task_id));
            }
            let len = usize::try_from(end - start + 1)
                .map_err(|_| DownloadEngineError::ResourceChanged(task_id))?;
            let mut local_bytes = vec![0_u8; len];
            file.seek(SeekFrom::Start(start))
                .map_err(|_| DownloadEngineError::ResourceChanged(task_id))?;
            file.read_exact(&mut local_bytes)
                .map_err(|_| DownloadEngineError::ResourceChanged(task_id))?;

            let req_clone = candidate_request.clone();
            let final_url = probe.final_url.clone();
            let remote_bytes = self
                .run_blocking_http_with_operation(
                    candidate_request.certificate_policy,
                    candidate_request.route_override,
                    operation,
                    move |client| async move {
                        client
                            .fetch_validated_range_bytes(
                                &req_clone,
                                &final_url,
                                start,
                                end,
                                total_bytes,
                                &crate::ResourceValidator::default(),
                            )
                            .await
                    },
                )
                .map_err(|error| match error {
                    DownloadEngineError::Resolution(_) | DownloadEngineError::Draining => error,
                    _ => DownloadEngineError::ResourceChanged(task_id),
                })?;
            if remote_bytes != local_bytes {
                return Err(DownloadEngineError::ResourceChanged(task_id));
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_hls_replacement(
        &self,
        task_id: DownloadTaskId,
        correlation_id: uuid::Uuid,
        operation: &DownloadResolutionOperation,
        candidate_request: &DownloadRequest,
        prior_probe: Option<&DownloadProbe>,
        source_changed: bool,
        mut hls: crate::HlsDownloadRequest,
        stored_video: Option<crate::storage::StoredHlsTransferPlan>,
        stored_audio: Option<crate::storage::StoredHlsTransferPlan>,
    ) -> Result<ResolvedReplacement, DownloadEngineError> {
        let try_master_probe = |probe: &DownloadProbe| -> Result<
            Option<(
                crate::HlsDownloadRequest,
                crate::hls::HlsMediaPlaylist,
                Option<crate::hls::HlsMediaPlaylist>,
            )>,
            DownloadEngineError,
        > {
            let Some(crate::DownloadMediaProbe::Hls(hls_probe)) = probe.media.as_ref() else {
                return Err(DownloadEngineError::ResourceChanged(task_id));
            };
            if !hls_probe.is_master {
                if stored_audio.is_some() {
                    return Err(DownloadEngineError::ResourceChanged(task_id));
                }
                let req_clone = candidate_request.clone();
                let url = probe.final_url.clone();
                let (video_playlist, _) =
                    self.run_blocking_http_with_operation(
                        candidate_request.certificate_policy,
                        candidate_request.route_override,
                        operation,
                        move |client| async move {
                            client.load_hls_media_playlist(&req_clone, &url).await
                        },
                    )?;
                if let Some(stored) = stored_video.as_ref()
                    && !hls_plan_is_compatible(stored, &video_playlist)
                {
                    return Err(DownloadEngineError::ResourceChanged(task_id));
                }
                return Ok(Some((
                    crate::HlsDownloadRequest {
                        playlist_url: probe.final_url.clone(),
                        audio_playlist_url: None,
                    },
                    video_playlist,
                    None,
                )));
            }
            let prior_variant = prior_probe.and_then(|probe| match probe.media.as_ref() {
                Some(crate::DownloadMediaProbe::Hls(prior_hls)) => {
                    let stored_final = stored_video.as_ref().map(|p| p.final_url.as_str());
                    prior_hls
                        .variants
                        .iter()
                        .find(|v| {
                            v.playlist_url == hls.playlist_url
                                || stored_final.is_some_and(|u| u == v.playlist_url)
                        })
                        .or_else(|| {
                            let target_path = url_path_key(&hls.playlist_url);
                            target_path.and_then(|key| {
                                prior_hls.variants.iter().find(|v| {
                                    url_path_key(&v.playlist_url).as_deref() == Some(key.as_str())
                                })
                            })
                        })
                }
                _ => None,
            });
            let prior_playlist_path = url_path_key(&hls.playlist_url).or_else(|| {
                stored_video
                    .as_ref()
                    .and_then(|p| url_path_key(&p.final_url))
            });
            let identity_matches = |variant: &crate::HlsVariantProbe| -> bool {
                if let Some(prior) = prior_variant {
                    return variant.bandwidth == prior.bandwidth
                        && variant.resolution == prior.resolution
                        && variant.codecs == prior.codecs
                        && variant.audio_group == prior.audio_group;
                }
                if let Some(prior_path) = prior_playlist_path.as_deref()
                    && let Some(variant_path) = url_path_key(&variant.playlist_url)
                {
                    return variant_path == prior_path;
                }
                false
            };
            let any_identity_match = hls_probe.variants.iter().any(&identity_matches);
            let has_identity_anchor =
                prior_variant.is_some() || (prior_playlist_path.is_some() && any_identity_match);
            let mut fallback_candidates = Vec::new();
            for variant in &hls_probe.variants {
                operation.check()?;
                if ((stored_video.is_some() && has_identity_anchor) || any_identity_match)
                    && !identity_matches(variant)
                {
                    continue;
                }
                let req_clone = candidate_request.clone();
                let variant_url = variant.playlist_url.clone();
                let Ok((video_playlist, _)) = self.run_blocking_http_with_operation(
                    candidate_request.certificate_policy,
                    candidate_request.route_override,
                    operation,
                    move |client| async move {
                        client
                            .load_hls_media_playlist(&req_clone, &variant_url)
                            .await
                    },
                ) else {
                    continue;
                };
                if let Some(stored) = stored_video.as_ref()
                    && !hls_plan_is_compatible(stored, &video_playlist)
                {
                    continue;
                }
                let audio_url = hls_probe
                    .default_audio_track_for_variant(variant)
                    .and_then(|track| track.playlist_url.clone());
                let audio_playlist = match (&stored_audio, &audio_url) {
                    (Some(_), None) => continue,
                    (None, Some(_)) if stored_video.is_some() => continue,
                    (_, Some(url)) => {
                        let req_clone = candidate_request.clone();
                        let audio_u = url.clone();
                        let Ok((audio_pl, _)) = self.run_blocking_http_with_operation(
                            candidate_request.certificate_policy,
                            candidate_request.route_override,
                            operation,
                            move |client| async move {
                                client.load_hls_media_playlist(&req_clone, &audio_u).await
                            },
                        ) else {
                            continue;
                        };
                        if let Some(stored_a) = stored_audio.as_ref()
                            && !hls_plan_is_compatible(stored_a, &audio_pl)
                        {
                            continue;
                        }
                        Some(audio_pl)
                    }
                    (None, None) => None,
                };
                let matched = (
                    crate::HlsDownloadRequest {
                        playlist_url: variant.playlist_url.clone(),
                        audio_playlist_url: audio_url,
                    },
                    video_playlist,
                    audio_playlist,
                );
                if stored_video.is_none() || has_identity_anchor {
                    return Ok(Some(matched));
                }
                fallback_candidates.push(matched);
                if fallback_candidates.len() > 1 {
                    // Ambiguous multi-variant master with no matching variant identity: refuse
                    // rather than silently switching bitrates and corrupting partial segments.
                    return Err(DownloadEngineError::ResourceChanged(task_id));
                }
            }
            if fallback_candidates.len() == 1 {
                return Ok(fallback_candidates.pop());
            }
            Ok(None)
        };

        if source_changed {
            let probe = self.probe_effective_blocking_uncached(
                candidate_request.clone(),
                correlation_id,
                Some(operation.clone()),
            )?;
            operation.check()?;
            if crate::http::probe_returns_unexpected_web_page(
                candidate_request,
                prior_probe,
                &probe,
            ) {
                return Err(DownloadEngineError::Http(
                    crate::HttpDownloadError::UnexpectedWebPage,
                ));
            }
            let Some((updated_media, video_playlist, audio_playlist)) = try_master_probe(&probe)?
            else {
                return Err(DownloadEngineError::ResourceChanged(task_id));
            };
            return Ok(ResolvedReplacement::Hls {
                probe,
                media: updated_media,
                video_playlist,
                audio_playlist,
                has_stored_video: stored_video.is_some(),
                has_stored_audio: stored_audio.is_some(),
            });
        }

        let direct_result = (|| -> Result<
            (
                crate::hls::HlsMediaPlaylist,
                Option<crate::hls::HlsMediaPlaylist>,
                DownloadServerObservation,
            ),
            DownloadEngineError,
        > {
            let req_clone = candidate_request.clone();
            let v_url = hls.playlist_url.clone();
            let (video_playlist, obs) = self.run_blocking_http_with_operation(
                candidate_request.certificate_policy,
                candidate_request.route_override,
                operation,
                move |client| async move { client.load_hls_media_playlist(&req_clone, &v_url).await },
            )?;
            if let Some(stored) = stored_video.as_ref()
                && !hls_plan_is_compatible(stored, &video_playlist)
            {
                return Err(DownloadEngineError::ResourceChanged(task_id));
            }
            let audio_playlist = match hls.audio_playlist_url.as_deref() {
                Some(audio_url) => {
                    let req_clone = candidate_request.clone();
                    let a_url = audio_url.to_owned();
                    let (audio_pl, _) = self.run_blocking_http_with_operation(
                        candidate_request.certificate_policy,
                        candidate_request.route_override,
                        operation,
                        move |client| async move {
                            client.load_hls_media_playlist(&req_clone, &a_url).await
                        },
                    )?;
                    if let Some(stored_a) = stored_audio.as_ref()
                        && !hls_plan_is_compatible(stored_a, &audio_pl)
                    {
                        return Err(DownloadEngineError::ResourceChanged(task_id));
                    }
                    Some(audio_pl)
                }
                None => None,
            };
            Ok((video_playlist, audio_playlist, obs))
        })();

        match direct_result {
            Ok((video_playlist, audio_playlist, obs)) => {
                let probe = DownloadProbe {
                    final_url: video_playlist.final_url.clone(),
                    file_name: prior_probe.and_then(|p| p.file_name.clone()),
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
                    server_observation: Some(obs),
                };
                Ok(ResolvedReplacement::Hls {
                    probe,
                    media: hls,
                    video_playlist,
                    audio_playlist,
                    has_stored_video: stored_video.is_some(),
                    has_stored_audio: stored_audio.is_some(),
                })
            }
            Err(err) if hls.playlist_url != candidate_request.source_url => {
                let probe = self.probe_effective_blocking_uncached(
                    candidate_request.clone(),
                    correlation_id,
                    Some(operation.clone()),
                )?;
                operation.check()?;
                if crate::http::probe_returns_unexpected_web_page(
                    candidate_request,
                    prior_probe,
                    &probe,
                ) {
                    return Err(DownloadEngineError::Http(
                        crate::HttpDownloadError::UnexpectedWebPage,
                    ));
                }
                let Some((updated_media, video_playlist, audio_playlist)) =
                    try_master_probe(&probe)?
                else {
                    return Err(err);
                };
                hls = updated_media;
                Ok(ResolvedReplacement::Hls {
                    probe,
                    media: hls,
                    video_playlist,
                    audio_playlist,
                    has_stored_video: stored_video.is_some(),
                    has_stored_audio: stored_audio.is_some(),
                })
            }
            Err(err) => Err(err),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_dash_replacement(
        &self,
        task_id: DownloadTaskId,
        operation: &DownloadResolutionOperation,
        candidate_request: &DownloadRequest,
        prior_probe: Option<&DownloadProbe>,
        dash: &crate::DashDownloadRequest,
        stored_plan: Option<crate::storage::StoredDashTransferPlan>,
    ) -> Result<ResolvedReplacement, DownloadEngineError> {
        let req_clone = candidate_request.clone();
        let manifest_url = dash.manifest_url.clone();
        let (manifest, server_observation) = self.run_blocking_http_with_operation(
            candidate_request.certificate_policy,
            candidate_request.route_override,
            operation,
            move |client| async move { client.load_dash_manifest(&req_clone, &manifest_url).await },
        )?;
        let mut selected_tracks = Vec::new();
        for (kind, identity) in [
            (
                crate::dash::DashTrackKind::Video,
                dash.video_representation_id.as_deref(),
            ),
            (
                crate::dash::DashTrackKind::Audio,
                dash.audio_representation_id.as_deref(),
            ),
        ] {
            let Some(identity) = identity else {
                continue;
            };
            let track = manifest
                .tracks
                .iter()
                .find(|track| track.kind == kind && track.representation_id == identity)
                .cloned()
                .ok_or(DownloadEngineError::ResourceChanged(task_id))?;
            selected_tracks.push(track);
        }
        if selected_tracks.is_empty() {
            return Err(DownloadEngineError::ResourceChanged(task_id));
        }
        let selected_manifest = crate::dash::DashManifest {
            final_url: manifest.final_url.clone(),
            tracks: selected_tracks,
        };
        if let Some(stored) = stored_plan.as_ref()
            && !dash_plan_is_compatible(stored, &selected_manifest)
        {
            return Err(DownloadEngineError::ResourceChanged(task_id));
        }
        let probe = DownloadProbe {
            final_url: selected_manifest.final_url.clone(),
            file_name: prior_probe.and_then(|p| p.file_name.clone()),
            total_bytes: None,
            supports_ranges: false,
            content_type: Some("application/dash+xml".into()),
            validator: crate::ResourceValidator::default(),
            media: prior_probe.and_then(|p| p.media.clone()).or_else(|| {
                Some(crate::DownloadMediaProbe::Dash(crate::DashProbe {
                    video_tracks: Vec::new(),
                    audio_tracks: Vec::new(),
                }))
            }),
            resolution: None,
            server_observation: Some(server_observation),
        };
        Ok(ResolvedReplacement::Dash {
            probe,
            manifest: selected_manifest,
            has_stored_plan: stored_plan.is_some(),
        })
    }

    fn replace_paused_url_candidate(
        &self,
        replacement: DownloadPausedUrlReplacement,
        correlation_id: uuid::Uuid,
        control: DownloadResolutionControl,
    ) -> Result<(), DownloadEngineError> {
        let task_id = replacement.task_id;
        let operation = DownloadResolutionOperation {
            operation_id: replacement.operation_id,
            correlation_id,
            session_generation: self.session_generation(),
            deadline: Instant::now() + control.timeout(),
            control,
        };
        operation.check()?;
        let (
            retained_request,
            candidate_request,
            prior_probe,
            loaded_plan,
            temporary_path,
            refreshed_context,
            source_changed,
        ) = {
            let _scheduler = self
                .inner
                .scheduler_gate
                .lock()
                .map_err(|_| DownloadEngineError::LockPoisoned)?;
            let mut tasks = self.inner.lock_tasks()?;
            let state = tasks
                .get_mut(&task_id)
                .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
            self.require_replaceable_source(state)?;
            let revision = state
                .paused_url_replacement
                .as_ref()
                .map_or(0, |candidate| candidate.revision);
            if replacement.generation != self.session_generation()
                || replacement.operation_id.is_nil()
                || replacement.expected_revision != revision
                || replacement.expected_source_url != state.task.request().source_url
                || (replacement.source_url == replacement.expected_source_url
                    && replacement.refreshed_context.is_none())
                || state
                    .paused_url_replacement
                    .as_ref()
                    .is_some_and(|candidate| {
                        candidate.active
                            || candidate.operation.operation_id == replacement.operation_id
                    })
            {
                return Err(DownloadEngineError::InvalidAction {
                    task_id,
                    action: "replace_paused_url",
                    status: state.task.status(),
                });
            }
            let retained = state.task.request().clone();
            let refreshed_context = replacement.refreshed_context.clone();
            let source_changed = replacement.source_url != replacement.expected_source_url;
            let mut request = retained.clone();
            request.source_url = replacement.source_url;
            if let Some(DownloadRequestMedia::Dash(dash)) = request.media.as_mut() {
                dash.manifest_url = request.source_url.clone();
            }
            if let Some(context) = &refreshed_context {
                if let Some(headers) = &context.headers {
                    request.headers = headers.clone();
                }
                if let Some(cookie) = &context.cookie {
                    request.cookie = Some(cookie.clone());
                }
                if let Some(referrer) = &context.referrer {
                    request.referrer = Some(referrer.clone());
                }
            }
            request.validate()?;
            let loaded_plan = match request.media.as_ref() {
                None => {
                    let loaded = self.inner.store.load_transfer_plan(task_id)?;
                    let plan = match loaded {
                        Some(plan) => Some(plan),
                        None if state.task.status() == DownloadStatus::Failed
                            && state.transfer.downloaded_bytes == 0
                            && state
                                .transfer
                                .temporary_path
                                .as_ref()
                                .is_none_or(|path| !path.exists()) =>
                        {
                            None
                        }
                        None => return Err(DownloadEngineError::ResourceChanged(task_id)),
                    };
                    LoadedReplaceablePlan::Ordinary(plan)
                }
                Some(DownloadRequestMedia::Hls(_)) => LoadedReplaceablePlan::Hls {
                    video: self.inner.store.load_hls_transfer_plan(task_id)?,
                    audio: self.inner.store.load_hls_audio_transfer_plan(task_id)?,
                },
                Some(DownloadRequestMedia::Dash(_)) => {
                    LoadedReplaceablePlan::Dash(self.inner.store.load_dash_transfer_plan(task_id)?)
                }
                Some(
                    DownloadRequestMedia::RemoteZip(_) | DownloadRequestMedia::PairedTracks(_),
                ) => {
                    return Err(DownloadEngineError::InvalidAction {
                        task_id,
                        action: "replace_paused_url",
                        status: state.task.status(),
                    });
                }
            };
            let prior_probe = state.transfer.probe.clone();
            let temporary_path = state.transfer.temporary_path.clone();
            let revision = revision
                .checked_add(1)
                .ok_or(DownloadEngineError::InvalidAction {
                    task_id,
                    action: "replace_paused_url",
                    status: state.task.status(),
                })?;
            state.paused_url_replacement = Some(PausedUrlReplacement {
                operation: operation.clone(),
                revision,
                active: true,
            });
            (
                retained,
                request,
                prior_probe,
                loaded_plan,
                temporary_path,
                refreshed_context,
                source_changed,
            )
        };
        info!(
            event = "download.paused_url.started",
            %correlation_id, operation_id = %operation.operation_id, ?task_id,
            has_plan = !matches!(loaded_plan, LoadedReplaceablePlan::Ordinary(None)),
            has_refreshed_context = refreshed_context.is_some(),
            "download source replacement candidate probe started"
        );
        let result = (|| -> Result<(), DownloadEngineError> {
            let resolved = match loaded_plan {
                LoadedReplaceablePlan::Hls { video, audio } => {
                    let Some(DownloadRequestMedia::Hls(hls)) = candidate_request.media.clone()
                    else {
                        return Err(DownloadEngineError::ResourceChanged(task_id));
                    };
                    self.resolve_hls_replacement(
                        task_id,
                        correlation_id,
                        &operation,
                        &candidate_request,
                        prior_probe.as_ref(),
                        source_changed,
                        hls,
                        video,
                        audio,
                    )?
                }
                LoadedReplaceablePlan::Dash(stored_dash) => {
                    let Some(DownloadRequestMedia::Dash(dash)) = candidate_request.media.as_ref()
                    else {
                        return Err(DownloadEngineError::ResourceChanged(task_id));
                    };
                    self.resolve_dash_replacement(
                        task_id,
                        &operation,
                        &candidate_request,
                        prior_probe.as_ref(),
                        dash,
                        stored_dash,
                    )?
                }
                LoadedReplaceablePlan::Ordinary(plan) => {
                    let probe = self.probe_effective_blocking_uncached(
                        candidate_request.clone(),
                        correlation_id,
                        Some(operation.clone()),
                    )?;
                    operation.check()?;
                    if crate::http::probe_returns_unexpected_web_page(
                        &candidate_request,
                        prior_probe.as_ref(),
                        &probe,
                    ) {
                        return Err(DownloadEngineError::Http(
                            crate::HttpDownloadError::UnexpectedWebPage,
                        ));
                    }
                    let updated_plan = match plan {
                        Some(plan) => {
                            if probe.media.is_some()
                                || !plan.supports_ranges()
                                || !probe.supports_ranges
                                || plan.total_bytes().is_none()
                                || plan.total_bytes() != probe.total_bytes
                            {
                                return Err(DownloadEngineError::ResourceChanged(task_id));
                            }
                            let strong_exact_match = plan.validator().if_range().is_some()
                                && plan.validator() == &probe.validator;
                            let chosen_validator = if strong_exact_match {
                                plan.validator().clone()
                            } else {
                                self.verify_ordinary_byte_continuity(
                                    task_id,
                                    &candidate_request,
                                    &probe,
                                    &plan,
                                    temporary_path.as_deref(),
                                    &operation,
                                )?;
                                probe.validator.clone()
                            };
                            Some(TransferPlan::new(
                                plan.protocol(),
                                probe.final_url.clone(),
                                plan.total_bytes(),
                                true,
                                chosen_validator,
                                plan.segments().to_vec(),
                            )?)
                        }
                        None => {
                            if probe.media.is_some() {
                                return Err(DownloadEngineError::ResourceChanged(task_id));
                            }
                            None
                        }
                    };
                    ResolvedReplacement::Ordinary {
                        probe,
                        plan: updated_plan,
                    }
                }
            };
            {
                let _scheduler = self
                    .inner
                    .scheduler_gate
                    .lock()
                    .map_err(|_| DownloadEngineError::LockPoisoned)?;
                let mut tasks = self.inner.lock_tasks()?;
                let state = tasks
                    .get_mut(&task_id)
                    .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
                self.require_replaceable_source(state)?;
                if state.task.request() != &retained_request
                    || !state
                        .paused_url_replacement
                        .as_ref()
                        .is_some_and(|candidate| {
                            candidate.active
                                && candidate.operation.operation_id == operation.operation_id
                        })
                {
                    return Err(DownloadEngineError::InvalidAction {
                        task_id,
                        action: "commit_replaced_url",
                        status: state.task.status(),
                    });
                }
                operation.check()?;
                let now = now_unix_ms();
                let mut committed = state.clone();
                let was_failed = committed.task.status() == DownloadStatus::Failed;
                if was_failed {
                    committed.task.transition_to(DownloadStatus::Paused, now)?;
                    committed.transfer.error = None;
                }
                committed.task.apply_refreshed_source(
                    candidate_request.source_url,
                    refreshed_context,
                    now,
                );
                match resolved {
                    ResolvedReplacement::Ordinary { probe, plan } => {
                        committed.transfer.probe = Some(probe);
                        self.inner.store.save_paused_url_replacement(
                            &committed.task,
                            &committed.transfer,
                            plan.as_ref()
                                .map(crate::storage::PausedUrlPlanUpdate::Ordinary)
                                .unwrap_or(crate::storage::PausedUrlPlanUpdate::None),
                            was_failed,
                        )?;
                    }
                    ResolvedReplacement::Hls {
                        probe,
                        media,
                        video_playlist,
                        audio_playlist,
                        has_stored_video,
                        has_stored_audio,
                    } => {
                        committed
                            .task
                            .set_media(DownloadRequestMedia::Hls(media), now);
                        committed.transfer.probe = Some(probe);
                        self.inner.store.save_paused_url_replacement(
                            &committed.task,
                            &committed.transfer,
                            crate::storage::PausedUrlPlanUpdate::Hls {
                                video: has_stored_video.then_some(&video_playlist),
                                audio: has_stored_audio
                                    .then_some(audio_playlist.as_ref())
                                    .flatten(),
                            },
                            was_failed,
                        )?;
                    }
                    ResolvedReplacement::Dash {
                        probe,
                        manifest,
                        has_stored_plan,
                    } => {
                        if let Some(media) = candidate_request.media {
                            committed.task.set_media(media, now);
                        }
                        committed.transfer.probe = Some(probe);
                        self.inner.store.save_paused_url_replacement(
                            &committed.task,
                            &committed.transfer,
                            if has_stored_plan {
                                crate::storage::PausedUrlPlanUpdate::Dash(&manifest)
                            } else {
                                crate::storage::PausedUrlPlanUpdate::None
                            },
                            was_failed,
                        )?;
                    }
                }
                *state = committed;
            }
            self.inner.emit_task(task_id);
            Ok(())
        })();
        if let Ok(mut tasks) = self.inner.lock_tasks()
            && let Some(state) = tasks.get_mut(&task_id)
            && let Some(candidate) = state.paused_url_replacement.as_mut()
            && candidate.operation.operation_id == operation.operation_id
        {
            candidate.active = false;
        }
        result
    }

    fn require_replaceable_source(
        &self,
        state: &EngineTaskState,
    ) -> Result<(), DownloadEngineError> {
        let task_id = state.task.id();
        if state.control.is_some()
            || matches!(
                state.task.request().media.as_ref(),
                Some(DownloadRequestMedia::RemoteZip(_) | DownloadRequestMedia::PairedTracks(_))
            )
            || self.inner.store.is_queue_task_eligible(task_id)?
        {
            return Err(DownloadEngineError::InvalidAction {
                task_id,
                action: "replace_paused_url",
                status: state.task.status(),
            });
        }
        match state.task.status() {
            DownloadStatus::Paused if self.inner.store.is_queue_task_user_paused(task_id)? => {
                Ok(())
            }
            DownloadStatus::Failed if !state.transfer.final_committed => Ok(()),
            status => Err(DownloadEngineError::InvalidAction {
                task_id,
                action: "replace_paused_url",
                status,
            }),
        }
    }

    pub(super) fn cancel_paused_url_replacement(
        &self,
        task_id: DownloadTaskId,
        operation_id: uuid::Uuid,
    ) -> Result<(), DownloadEngineError> {
        let tasks = self.inner.lock_tasks()?;
        let state = tasks
            .get(&task_id)
            .ok_or(DownloadEngineError::TaskNotFound(task_id))?;
        let candidate = state
            .paused_url_replacement
            .as_ref()
            .filter(|candidate| {
                candidate.active && candidate.operation.operation_id == operation_id
            })
            .ok_or(DownloadEngineError::InvalidAction {
                task_id,
                action: "cancel_replaced_url",
                status: state.task.status(),
            })?;
        candidate.operation.control.cancel();
        info!(
            event = "download.paused_url.cancel_requested",
            correlation_id = %candidate.operation.correlation_id, %operation_id, ?task_id,
            "paused download candidate cancellation requested"
        );
        Ok(())
    }
}

fn url_path_key(raw: &str) -> Option<String> {
    url::Url::parse(raw)
        .ok()
        .map(|parsed| parsed.path().to_owned())
}
