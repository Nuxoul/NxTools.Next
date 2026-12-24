mod support;

use std::path::PathBuf;
use std::time::Duration;

use nxtools_download::{
    DownloadMediaProbe, DownloadProbe, DownloadRequest, DownloadSegment, DownloadSegmentState,
    DownloadSegmentTransferControl, DownloadSegmentTransferOutcome, DownloadSegmentTransferRequest,
    DownloadTaskId, DownloadTransferContext, DownloadTransferControl, DownloadTransferOutcome,
    HttpDownloadClient, HttpDownloadError, ResourceValidator, SegmentedArtifact,
};
use support::{DeterministicHttpServer, concurrent_fixture_bytes};

static HTTP_CONTRACT_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn request(server: &DeterministicHttpServer, path: &str) -> DownloadRequest {
    DownloadRequest {
        source_url: format!("http://{}{path}", server.address()),
        save_directory: PathBuf::from(r"D:\Downloads"),
        save_directory_explicit: false,
        file_name: None,
        headers: Vec::new(),
        cookie: None,
        referrer: None,
        source_page: None,
        certificate_policy: Default::default(),
        route_override: Default::default(),
        connection_limit: Some(1),
        speed_limit_bytes_per_second: None,
        expected_total_bytes: None,
        scheduled_at_unix_ms: None,
        adaptive_segment_policy: None,
        media: None,
        category_id: None,
        category_name: None,
        duplicate_strategy: nxtools_download::DownloadDuplicateStrategy::UseDefault,
    }
}

fn single_stream_probe(request: &DownloadRequest) -> DownloadProbe {
    DownloadProbe {
        final_url: request.source_url.clone(),
        file_name: request.file_name.clone(),
        total_bytes: Some(16),
        supports_ranges: false,
        content_type: None,
        validator: ResourceValidator::default(),
        media: None,
        resolution: None,
        server_observation: None,
    }
}

#[tokio::test]
async fn http1_title_case_headers_preserve_context_across_probe_and_transfers() {
    let _guard = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start_concurrent();
    let directory = tempfile::tempdir().expect("create download destination");
    let mut request = request(&server, "/title-case-headers");
    request.save_directory = directory.path().to_path_buf();
    request.file_name = Some("header-case.bin".into());
    request.headers = [
        ("user-agent", "header-case-fixture/1.0"),
        ("accept", "application/octet-stream"),
        ("x-fixture-context", "preserved"),
    ]
    .into_iter()
    .map(|(name, value)| nxtools_download::DownloadRequestHeader {
        name: name.into(),
        value: value.into(),
    })
    .collect();
    request.cookie = Some("fixture-cookie=1".into());
    request.referrer = Some("https://task.example/".into());
    let client = HttpDownloadClient::new().expect("create HTTP client");
    let probe = client
        .probe(&request)
        .await
        .expect("probe accepts title-case headers with unchanged context");
    assert_eq!(probe.total_bytes, Some(16));
    assert!(probe.supports_ranges);

    let outcome = client
        .download(
            &request,
            &probe,
            DownloadTaskId::new(),
            &DownloadTransferControl::new(),
            |_| {},
        )
        .await
        .expect("single-stream request preserves header presentation and values");
    let DownloadTransferOutcome::Completed {
        final_path,
        downloaded_bytes,
    } = outcome
    else {
        panic!("single-stream transfer must complete");
    };
    assert_eq!(downloaded_bytes, 16);
    assert_eq!(
        tokio::fs::read(final_path)
            .await
            .expect("read completed file"),
        b"0123456789abcdef"
    );

    let artifact = SegmentedArtifact::create(directory.path().join("segment.part"), 16)
        .await
        .expect("create segmented artifact");
    let segment =
        DownloadSegment::new(0, 0, 15, 0, DownloadSegmentState::Active).expect("valid segment");
    let outcome = client
        .download_segment(
            DownloadSegmentTransferRequest::new(
                DownloadTransferContext::new(DownloadTaskId::new(), uuid::Uuid::new_v4()),
                &request,
                &probe,
                &segment,
                &artifact,
                &DownloadSegmentTransferControl::new(DownloadTransferControl::new()),
            ),
            |_| {},
        )
        .await
        .expect("segment request preserves header presentation and values");
    assert_eq!(
        outcome,
        DownloadSegmentTransferOutcome::Completed {
            downloaded_bytes: 16
        }
    );
    assert_eq!(
        tokio::fs::read(artifact.path())
            .await
            .expect("read segmented artifact"),
        b"0123456789abcdef"
    );
}

#[tokio::test]
async fn probe_empty_head_metadata_does_not_discard_a_necessary_range_response() {
    let _guard = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start_concurrent();
    let probe = HttpDownloadClient::new()
        .expect("client")
        .probe(&request(&server, "/head-no-metadata"))
        .await
        .expect("necessary range metadata");
    assert_eq!(probe.total_bytes, Some(16));
    assert!(
        probe.supports_ranges,
        "empty success headers cannot supersede actual Range evidence"
    );
    assert!(probe.validator.etag.is_some());
}

#[tokio::test]
async fn probe_slow_hls_and_dash_bodies_obey_the_existing_read_deadline() {
    let _guard = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start_concurrent();
    let client =
        HttpDownloadClient::with_stall_timeout(Duration::from_millis(150)).expect("bounded client");
    for path in ["/hls/slow-body.m3u8", "/dash/slow-body.mpd"] {
        let started = std::time::Instant::now();
        let result = client.probe(&request(&server, path)).await;
        assert!(
            result.is_err(),
            "slow manifest must not publish incomplete metadata"
        );
        assert!(
            started.elapsed() < Duration::from_millis(700),
            "manifest body deadline: {:?}",
            started.elapsed()
        );
    }
}

#[tokio::test]
async fn probe_resolves_and_orders_hls_master_variants() {
    let _guard = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let client = HttpDownloadClient::new().expect("create HTTP client");

    let probe = client
        .probe(&request(&server, "/hls/master.m3u8"))
        .await
        .expect("probe HLS master playlist");
    let DownloadMediaProbe::Hls(hls) = probe.media.expect("HLS probe metadata") else {
        panic!("expected HLS media probe");
    };

    assert!(hls.is_master);
    assert_eq!(hls.variants.len(), 2);
    assert_eq!(hls.variants[0].resolution, Some((1920, 1080)));
    assert_eq!(hls.variants[0].bandwidth, 4_200_000);
    assert_eq!(hls.variants[0].average_bandwidth, Some(3_900_000));
    assert_eq!(hls.variants[0].frame_rate_milli, Some(60_000));
    assert_eq!(hls.variants[0].codecs, "avc1.640028,mp4a.40.2");
    assert_eq!(
        hls.variants[0].playlist_url,
        format!("http://{}/hls/high/index.m3u8", server.address())
    );
    assert_eq!(hls.variants[1].resolution, Some((640, 360)));
    assert_eq!(hls.variants[1].frame_rate_milli, Some(29_970));
}

#[tokio::test]
async fn probe_exposes_bounded_dash_video_and_audio_tracks() {
    let _guard = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let client = HttpDownloadClient::new().expect("create HTTP client");

    let probe = client
        .probe(&request(&server, "/dash/static.mpd"))
        .await
        .expect("probe static DASH MPD");
    let DownloadMediaProbe::Dash(dash) = probe.media.expect("DASH probe metadata") else {
        panic!("expected DASH media probe");
    };

    assert_eq!(dash.video_tracks.len(), 2);
    assert_eq!(dash.video_tracks[0].representation_id, "v1080");
    assert_eq!(dash.video_tracks[0].resolution, Some((1920, 1080)));
    assert_eq!(dash.video_tracks[0].bandwidth, 4_200_000);
    assert_eq!(dash.video_tracks[0].segment_count, 2);
    assert_eq!(dash.audio_tracks.len(), 1);
    assert_eq!(dash.audio_tracks[0].representation_id, "a128");
    assert_eq!(dash.audio_tracks[0].language.as_deref(), Some("zh"));
    assert_eq!(dash.audio_tracks[0].segment_count, 2);
}

#[tokio::test]
async fn probe_rejects_an_hls_manifest_above_the_bounded_body_limit() {
    let _guard = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let client = HttpDownloadClient::new().expect("create HTTP client");

    let error = client
        .probe(&request(&server, "/hls/too-large.m3u8"))
        .await
        .expect_err("reject oversized HLS manifest");

    assert!(matches!(error, HttpDownloadError::HlsManifestTooLarge));
}

#[tokio::test]
async fn probe_rejects_an_hls_playlist_without_variants_or_media_segments() {
    let _guard = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let client = HttpDownloadClient::new().expect("create HTTP client");

    let error = client
        .probe(&request(&server, "/hls/empty.m3u8"))
        .await
        .expect_err("reject empty HLS playlist");

    assert!(matches!(
        error,
        HttpDownloadError::InvalidHlsManifest("playlist contains no playable entries")
    ));
}

#[tokio::test]
async fn pause_before_single_stream_preparation_creates_no_files() {
    let directory = tempfile::tempdir().expect("create test root");
    let save_directory = directory.path().join("not-created");
    let request = DownloadRequest {
        source_url: "http://127.0.0.1:9/never-requested".into(),
        save_directory: save_directory.clone(),
        save_directory_explicit: false,
        file_name: Some("fixture.bin".into()),
        headers: Vec::new(),
        cookie: None,
        referrer: None,
        source_page: None,
        certificate_policy: Default::default(),
        route_override: Default::default(),
        connection_limit: Some(1),
        speed_limit_bytes_per_second: None,
        expected_total_bytes: Some(16),
        scheduled_at_unix_ms: None,
        adaptive_segment_policy: None,
        media: None,
        category_id: None,
        category_name: None,
        duplicate_strategy: nxtools_download::DownloadDuplicateStrategy::UseDefault,
    };
    let client = HttpDownloadClient::new().expect("create HTTP client");
    let control = DownloadTransferControl::new();
    control.pause();

    let outcome = client
        .download(
            &request,
            &single_stream_probe(&request),
            DownloadTaskId::new(),
            &control,
            |_| {},
        )
        .await
        .expect("honor pause before preparation");

    assert!(matches!(outcome, DownloadTransferOutcome::Paused { .. }));
    assert!(
        !save_directory.exists(),
        "an already-paused transfer must not prepare the destination"
    );
}

#[tokio::test]
async fn cancel_before_single_stream_preparation_creates_no_files() {
    let directory = tempfile::tempdir().expect("create test root");
    let save_directory = directory.path().join("not-created");
    let request = DownloadRequest {
        source_url: "http://127.0.0.1:9/never-requested".into(),
        save_directory: save_directory.clone(),
        save_directory_explicit: false,
        file_name: Some("fixture.bin".into()),
        headers: Vec::new(),
        cookie: None,
        referrer: None,
        source_page: None,
        certificate_policy: Default::default(),
        route_override: Default::default(),
        connection_limit: Some(1),
        speed_limit_bytes_per_second: None,
        expected_total_bytes: Some(16),
        scheduled_at_unix_ms: None,
        adaptive_segment_policy: None,
        media: None,
        category_id: None,
        category_name: None,
        duplicate_strategy: nxtools_download::DownloadDuplicateStrategy::UseDefault,
    };
    let client = HttpDownloadClient::new().expect("create HTTP client");
    let control = DownloadTransferControl::new();
    control.cancel();

    let outcome = client
        .download(
            &request,
            &single_stream_probe(&request),
            DownloadTaskId::new(),
            &control,
            |_| {},
        )
        .await
        .expect("honor cancel before preparation");

    assert!(matches!(outcome, DownloadTransferOutcome::Cancelled { .. }));
    assert!(
        !save_directory.exists(),
        "an already-cancelled transfer must not prepare the destination"
    );
}

#[tokio::test]
async fn download_streams_into_a_task_temporary_file_before_publishing_the_final_path() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let directory = tempfile::tempdir().expect("create destination");
    let mut request = request(&server, "/range");
    request.save_directory = directory.path().to_path_buf();
    request.file_name = Some("fixture.bin".to_owned());
    let client = HttpDownloadClient::new().expect("create HTTP client");
    let probe = client.probe(&request).await.expect("probe fixture");
    let task_id = DownloadTaskId::new();
    let control = DownloadTransferControl::new();

    let outcome = client
        .download(&request, &probe, task_id, &control, |_| {})
        .await
        .expect("download fixture");

    let DownloadTransferOutcome::Completed {
        final_path,
        downloaded_bytes,
    } = outcome
    else {
        panic!("uninterrupted transfer must complete");
    };
    assert_eq!(final_path, directory.path().join("fixture.bin"));
    assert_eq!(downloaded_bytes, 16);
    assert_eq!(
        std::fs::read(&final_path).expect("read completed artifact"),
        b"0123456789abcdef"
    );
    assert_eq!(
        std::fs::read_dir(directory.path())
            .expect("read destination")
            .count(),
        1,
        "temporary artifact must be gone after the final rename"
    );
}

#[tokio::test]
async fn a_valid_partial_response_is_written_only_inside_its_segment_range() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let directory = tempfile::tempdir().expect("create destination");
    let request = request(&server, "/range");
    let client = HttpDownloadClient::new().expect("create HTTP client");
    let probe = client.probe(&request).await.expect("probe fixture");
    let artifact = SegmentedArtifact::create(directory.path().join(".fixture.part"), 16)
        .await
        .expect("create segmented artifact");
    let segment =
        DownloadSegment::new(1, 4, 7, 0, DownloadSegmentState::Active).expect("valid segment");

    let downloaded = client
        .download_segment(
            DownloadSegmentTransferRequest::new(
                DownloadTransferContext::new(DownloadTaskId::new(), uuid::Uuid::new_v4()),
                &request,
                &probe,
                &segment,
                &artifact,
                &DownloadSegmentTransferControl::new(DownloadTransferControl::new()),
            ),
            |_| {},
        )
        .await
        .expect("download valid range");

    assert_eq!(
        downloaded,
        DownloadSegmentTransferOutcome::Completed {
            downloaded_bytes: 4
        }
    );
    assert_eq!(
        tokio::fs::read(artifact.path())
            .await
            .expect("read segmented artifact"),
        [&[0, 0, 0, 0][..], b"4567", &[0, 0, 0, 0, 0, 0, 0, 0][..]].concat()
    );
}

#[tokio::test]
async fn a_fresh_segment_does_not_send_if_range_to_an_incompatible_range_server() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let directory = tempfile::tempdir().expect("create destination");
    let request = request(&server, "/range-if-range-incompatible");
    let client = HttpDownloadClient::new().expect("create HTTP client");
    let probe = client.probe(&request).await.expect("probe fixture");
    let artifact = SegmentedArtifact::create(directory.path().join(".fixture.part"), 16)
        .await
        .expect("create segmented artifact");
    let segment =
        DownloadSegment::new(1, 4, 7, 0, DownloadSegmentState::Active).expect("valid segment");

    let outcome = client
        .download_segment(
            DownloadSegmentTransferRequest::new(
                DownloadTransferContext::new(DownloadTaskId::new(), uuid::Uuid::new_v4()),
                &request,
                &probe,
                &segment,
                &artifact,
                &DownloadSegmentTransferControl::new(DownloadTransferControl::new()),
            ),
            |_| {},
        )
        .await
        .expect("fresh range must not be converted into an incompatible conditional request");

    assert_eq!(
        outcome,
        DownloadSegmentTransferOutcome::Completed {
            downloaded_bytes: 4
        }
    );
    assert_eq!(
        tokio::fs::read(artifact.path())
            .await
            .expect("read segmented artifact"),
        [&[0, 0, 0, 0][..], b"4567", &[0, 0, 0, 0, 0, 0, 0, 0][..]].concat()
    );
}

#[tokio::test]
async fn rebalancing_a_segment_stops_after_a_durable_prefix_without_publishing_completion() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let directory = tempfile::tempdir().expect("create destination");
    let request = request(&server, "/range-concurrent");
    let client = HttpDownloadClient::new().expect("create HTTP client");
    let probe = client.probe(&request).await.expect("probe fixture");
    let expected = concurrent_fixture_bytes();
    let artifact = SegmentedArtifact::create(
        directory.path().join(".rebalance.part"),
        expected.len() as u64,
    )
    .await
    .expect("create segmented artifact");
    let segment = DownloadSegment::new(
        0,
        0,
        expected.len() as u64 - 1,
        0,
        DownloadSegmentState::Active,
    )
    .expect("valid segment");
    let control = DownloadSegmentTransferControl::new(DownloadTransferControl::new());
    let rebalance_control = control.clone();

    let outcome = client
        .download_segment(
            DownloadSegmentTransferRequest::new(
                DownloadTransferContext::new(DownloadTaskId::new(), uuid::Uuid::new_v4()),
                &request,
                &probe,
                &segment,
                &artifact,
                &control,
            ),
            move |progress| {
                if progress.downloaded_bytes > 0 {
                    rebalance_control.request_rebalance();
                }
            },
        )
        .await
        .expect("rebalance segment");

    let DownloadSegmentTransferOutcome::Rebalanced { downloaded_bytes } = outcome else {
        panic!("internal rebalance must not report segment completion");
    };
    assert!(downloaded_bytes > 0);
    assert!(downloaded_bytes < segment.len());
    let artifact_bytes = tokio::fs::read(artifact.path())
        .await
        .expect("read rebalanced artifact");
    assert_eq!(
        &artifact_bytes[..downloaded_bytes as usize],
        &expected[..downloaded_bytes as usize]
    );
    assert!(
        artifact_bytes[downloaded_bytes as usize..]
            .iter()
            .all(|byte| *byte == 0),
        "worker must stop before writing the future split tail"
    );
}

#[tokio::test]
async fn malformed_or_ignored_ranges_are_rejected_before_the_artifact_is_changed() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let directory = tempfile::tempdir().expect("create destination");
    let client = HttpDownloadClient::new().expect("create HTTP client");
    let segment =
        DownloadSegment::new(0, 4, 7, 0, DownloadSegmentState::Active).expect("valid segment");

    for (path, expected_error) in [
        ("/mismatched-content-range", "content_range"),
        ("/advertised-range-ignored", "ignored"),
        ("/missing-content-range", "missing_content_range"),
        ("/mismatched-content-length", "content_length"),
    ] {
        let artifact_path = directory
            .path()
            .join(format!("{}.part", path.trim_start_matches('/')));
        let artifact = SegmentedArtifact::create(&artifact_path, 16)
            .await
            .expect("create segmented artifact");
        let request = request(&server, path);
        let probe = DownloadProbe {
            final_url: request.source_url.clone(),
            file_name: Some("fixture.bin".to_owned()),
            total_bytes: Some(16),
            supports_ranges: true,
            content_type: Some("application/octet-stream".to_owned()),
            validator: if path == "/advertised-range-ignored" {
                ResourceValidator {
                    etag: Some("\"ignored-range\"".to_owned()),
                    last_modified: None,
                }
            } else {
                ResourceValidator::default()
            },
            media: None,
            resolution: None,
            server_observation: None,
        };

        let error = client
            .download_segment(
                DownloadSegmentTransferRequest::new(
                    DownloadTransferContext::new(DownloadTaskId::new(), uuid::Uuid::new_v4()),
                    &request,
                    &probe,
                    &segment,
                    &artifact,
                    &DownloadSegmentTransferControl::new(DownloadTransferControl::new()),
                ),
                |_| {},
            )
            .await
            .expect_err("untrustworthy range must fail");

        match expected_error {
            "content_range" => {
                assert!(matches!(
                    error,
                    HttpDownloadError::ContentRangeMismatch { .. }
                ))
            }
            "ignored" => assert!(matches!(
                error,
                HttpDownloadError::RangeNotHonored { status: 200 }
            )),
            "missing_content_range" => {
                assert!(matches!(error, HttpDownloadError::MissingContentRange))
            }
            "content_length" => {
                assert!(matches!(
                    error,
                    HttpDownloadError::ContentLengthMismatch {
                        expected_bytes: 4,
                        actual_bytes: 5,
                    }
                ))
            }
            _ => unreachable!(),
        }
        assert_eq!(
            tokio::fs::read(&artifact_path)
                .await
                .expect("read unchanged artifact"),
            vec![0; 16]
        );
    }
}

#[tokio::test]
async fn a_changed_resource_validator_is_rejected_before_segment_writes() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let directory = tempfile::tempdir().expect("create destination");
    let request = request(&server, "/range-validator-changed");
    let client = HttpDownloadClient::new().expect("create HTTP client");
    let mut probe = client
        .probe(&request)
        .await
        .expect("probe first resource version");
    probe.validator = ResourceValidator {
        etag: Some("\"fixture-v1\"".to_owned()),
        last_modified: Some("Mon, 27 Jul 2026 00:00:00 GMT".to_owned()),
    };
    let artifact = SegmentedArtifact::create(directory.path().join(".fixture.part"), 16)
        .await
        .expect("create segmented artifact");
    let segment =
        DownloadSegment::new(0, 4, 7, 0, DownloadSegmentState::Active).expect("valid segment");

    let error = client
        .download_segment(
            DownloadSegmentTransferRequest::new(
                DownloadTransferContext::new(DownloadTaskId::new(), uuid::Uuid::new_v4()),
                &request,
                &probe,
                &segment,
                &artifact,
                &DownloadSegmentTransferControl::new(DownloadTransferControl::new()),
            )
            .with_resume_validator(),
            |_| {},
        )
        .await
        .expect_err("changed validator must fail");

    assert!(matches!(
        error,
        HttpDownloadError::ResourceValidatorMismatch {
            validator: "etag",
            ..
        }
    ));
    assert_eq!(
        tokio::fs::read(artifact.path())
            .await
            .expect("read unchanged artifact"),
        vec![0; 16]
    );
}

#[tokio::test]
async fn pause_stops_the_writer_and_preserves_only_the_temporary_artifact() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let directory = tempfile::tempdir().expect("create destination");
    let mut request = request(&server, "/stall");
    request.save_directory = directory.path().to_path_buf();
    request.file_name = Some("paused.bin".to_owned());
    let client = HttpDownloadClient::with_stall_timeout(Duration::from_millis(300))
        .expect("create HTTP client");
    let probe = client.probe(&request).await.expect("probe fixture");
    let task_id = DownloadTaskId::new();
    let control = DownloadTransferControl::new();
    let progress_control = control.clone();

    let outcome = client
        .download(&request, &probe, task_id, &control, move |progress| {
            if progress.downloaded_bytes > 0 {
                progress_control.pause();
            }
        })
        .await
        .expect("pause fixture");

    let DownloadTransferOutcome::Paused {
        temporary_path,
        downloaded_bytes,
    } = outcome
    else {
        panic!("pause request must not publish the final artifact");
    };
    assert!(downloaded_bytes > 0);
    assert!(temporary_path.exists());
    assert_eq!(
        std::fs::metadata(&temporary_path)
            .expect("inspect paused artifact")
            .len(),
        downloaded_bytes
    );
    assert!(!directory.path().join("paused.bin").exists());
}

#[tokio::test]
async fn cancel_stops_the_writer_and_removes_the_temporary_artifact() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let directory = tempfile::tempdir().expect("create destination");
    let mut request = request(&server, "/stall");
    request.save_directory = directory.path().to_path_buf();
    request.file_name = Some("cancelled.bin".to_owned());
    let client = HttpDownloadClient::new().expect("create HTTP client");
    let probe = client.probe(&request).await.expect("probe fixture");
    let control = DownloadTransferControl::new();
    let progress_control = control.clone();

    let outcome = client
        .download(
            &request,
            &probe,
            DownloadTaskId::new(),
            &control,
            move |progress| {
                if progress.downloaded_bytes > 0 {
                    progress_control.cancel();
                }
            },
        )
        .await
        .expect("cancel fixture");

    assert!(matches!(
        outcome,
        DownloadTransferOutcome::Cancelled {
            downloaded_bytes
        } if downloaded_bytes > 0
    ));
    assert_eq!(
        std::fs::read_dir(directory.path())
            .expect("read destination")
            .count(),
        0,
        "cancel must remove the task-owned temporary artifact"
    );
}

#[tokio::test]
async fn a_stalled_response_times_out_without_publishing_the_final_artifact() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let directory = tempfile::tempdir().expect("create destination");
    let mut request = request(&server, "/stall");
    request.save_directory = directory.path().to_path_buf();
    request.file_name = Some("stalled.bin".to_owned());
    let client = HttpDownloadClient::with_stall_timeout(Duration::from_millis(50))
        .expect("create HTTP client");
    let probe = client.probe(&request).await.expect("probe fixture");

    let error = client
        .download(
            &request,
            &probe,
            DownloadTaskId::new(),
            &DownloadTransferControl::new(),
            |_| {},
        )
        .await
        .expect_err("stalled response must fail");

    assert!(matches!(error, HttpDownloadError::Stalled { .. }));
    assert!(!directory.path().join("stalled.bin").exists());
}

#[tokio::test]
async fn a_truncated_response_never_publishes_the_final_artifact() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let directory = tempfile::tempdir().expect("create destination");
    let mut request = request(&server, "/drop");
    request.save_directory = directory.path().to_path_buf();
    request.file_name = Some("truncated.bin".to_owned());
    let client = HttpDownloadClient::new().expect("create HTTP client");
    let probe = client.probe(&request).await.expect("probe fixture");

    let result = client
        .download(
            &request,
            &probe,
            DownloadTaskId::new(),
            &DownloadTransferControl::new(),
            |_| {},
        )
        .await;

    assert!(result.is_err());
    assert!(!directory.path().join("truncated.bin").exists());
    let artifacts = std::fs::read_dir(directory.path())
        .expect("read destination")
        .collect::<Result<Vec<_>, _>>()
        .expect("read destination entries");
    assert_eq!(artifacts.len(), 1);
    assert!(
        artifacts[0]
            .file_name()
            .to_string_lossy()
            .ends_with(".nxtools-part"),
        "failed transfer must remain recoverable as a temporary artifact"
    );
}

#[tokio::test]
async fn probe_follows_redirects_and_returns_real_response_metadata() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let client = HttpDownloadClient::new().expect("create HTTP client");

    let probe = client
        .probe(&request(&server, "/redirect"))
        .await
        .expect("probe redirected fixture");

    assert_eq!(
        probe.final_url,
        format!("http://{}/range", server.address())
    );
    assert_eq!(probe.total_bytes, Some(16));
    assert!(probe.supports_ranges);
    assert_eq!(
        probe.validator,
        ResourceValidator {
            etag: Some("\"fixture-static\"".to_owned()),
            last_modified: Some("Mon, 27 Jul 2026 00:00:00 GMT".to_owned()),
        }
    );
}

#[tokio::test]
async fn probe_prefers_a_safe_content_disposition_name_and_falls_back_when_head_is_rejected() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let client = HttpDownloadClient::new().expect("create HTTP client");

    let named = client
        .probe(&request(&server, "/named/from-url.bin"))
        .await
        .expect("probe named fixture");
    assert_eq!(named.file_name.as_deref(), Some("server-name.bin"));
    assert_eq!(
        named.content_type.as_deref(),
        Some("application/octet-stream")
    );

    let fallback = client
        .probe(&request(&server, "/head-rejected"))
        .await
        .expect("probe fixture with rejected HEAD");
    assert_eq!(fallback.total_bytes, Some(16));
    assert!(fallback.supports_ranges);
}

#[tokio::test]
async fn probe_uses_successful_head_when_the_server_rejects_the_range_probe() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let client = HttpDownloadClient::new().expect("create HTTP client");

    let probe = client
        .probe(&request(&server, "/head-only"))
        .await
        .expect("HEAD metadata must keep the probe usable");

    assert_eq!(probe.total_bytes, Some(16));
    assert!(!probe.supports_ranges);
    assert_eq!(probe.validator.etag.as_deref(), Some("\"head-only\""));
}

#[tokio::test]
async fn probe_falls_back_to_plain_get_when_head_and_range_are_both_rejected() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start();
    let client = HttpDownloadClient::new().expect("create HTTP client");

    let probe = client
        .probe(&request(&server, "/get-only"))
        .await
        .expect("plain GET must be the final metadata fallback");

    assert_eq!(probe.total_bytes, Some(16));
    assert!(!probe.supports_ranges);
    assert_eq!(probe.validator.etag.as_deref(), Some("\"get-only\""));
}

#[tokio::test]
async fn probe_keeps_head_only_metadata_and_bounds_a_slow_head() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    // HEAD sleeps1s while the actual Range response already carries usable metadata.
    // Interactive confirmation must not wait for irrelevant slow HEAD metadata.
    let server = DeterministicHttpServer::start_concurrent();
    let client = HttpDownloadClient::new().expect("create HTTP client");

    let started = std::time::Instant::now();
    let probe = client
        .probe(&request(&server, "/head-slow"))
        .await
        .expect("a slow HEAD still lets the probe complete");

    assert!(
        started.elapsed() < Duration::from_millis(700),
        "usable Range metadata waited for slow HEAD: {:?}",
        started.elapsed()
    );
    assert_eq!(probe.total_bytes, Some(16));
    assert!(probe.supports_ranges);
}

#[tokio::test]
async fn probe_uses_a_content_disposition_that_only_head_carries() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start_concurrent();
    let client = HttpDownloadClient::new().expect("create HTTP client");

    let probe = client
        .probe(&request(&server, "/head-names-the-file"))
        .await
        .expect("probe fixture whose HEAD names the file");

    assert_eq!(
        probe.file_name.as_deref(),
        Some("from-head.bin"),
        "a HEAD-only Content-Disposition must not be lost to the Range response"
    );
}

#[tokio::test]
async fn probe_latency_slow_range_does_not_delay_head_or_claim_unverified_ranges() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start_concurrent();
    let client = HttpDownloadClient::new().expect("client");
    let started = std::time::Instant::now();
    let probe = client
        .probe(&request(&server, "/range-slow"))
        .await
        .expect("HEAD metadata");
    assert!(
        started.elapsed() < Duration::from_millis(700),
        "slow range blocked usable HEAD: {:?}",
        started.elapsed()
    );
    assert_eq!(probe.total_bytes, Some(16));
    assert!(
        probe.supports_ranges,
        "explicit HEAD Accept-Ranges: bytes + Content-Length preserves range support when Range GET times out"
    );

    let started = std::time::Instant::now();
    let unadvertised = client
        .probe(&request(&server, "/range-slow-no-accept-ranges"))
        .await
        .expect("HEAD metadata without Accept-Ranges");
    assert!(
        started.elapsed() < Duration::from_millis(700),
        "slow range blocked usable HEAD without Accept-Ranges: {:?}",
        started.elapsed()
    );
    assert_eq!(unadvertised.total_bytes, Some(16));
    assert!(
        !unadvertised.supports_ranges,
        "cancelled Range without Accept-Ranges: bytes cannot certify range support"
    );
}
#[tokio::test]
async fn probe_latency_bounded_companion_wait_preserves_delayed_head_filename() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let server = DeterministicHttpServer::start_concurrent();
    let client = HttpDownloadClient::new().expect("client");
    let probe = client
        .probe(&request(&server, "/head-delayed-name"))
        .await
        .expect("companion metadata");
    assert_eq!(probe.file_name.as_deref(), Some("delayed-head.bin"));
    assert!(probe.supports_ranges);
    assert_eq!(probe.total_bytes, Some(16));
}

#[tokio::test]
async fn p0_403_browser_header_fallback_recovers_probe_and_range_once() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local 403 fixture");
    let address = listener.local_addr().expect("fixture addr");
    let body = b"0123456789abcdef";
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break };
                    tokio::spawn(async move {
                        let mut raw = Vec::new();
                        while !raw.ends_with(b"\r\n\r\n") {
                            let mut byte = [0_u8; 1];
                            if stream.read_exact(&mut byte).await.is_err() { return; }
                            raw.push(byte[0]);
                        }
                        let text = String::from_utf8_lossy(&raw).to_ascii_lowercase();
                        let head = text.starts_with("head ");
                        let has_sec_fetch = text.contains("sec-fetch-mode:")
                            && text.contains("sec-fetch-dest: video")
                            && text.contains("referer: https://video.example.test/watch");
                        if !has_sec_fetch {
                            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                            let _ = stream.flush().await;
                            let _ = stream.shutdown().await;
                            return;
                        }
                        let range_header = text.lines().find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("range").then(|| v.trim().to_owned())
                        });
                        if let Some(range) = range_header.and_then(|v| v.strip_prefix("bytes=").map(str::to_owned)) {
                            let (s, e) = range.split_once('-').expect("range bounds");
                            let start: usize = s.parse().expect("start");
                            let end: usize = e.parse().expect("end");
                            let slice = &body[start..=end];
                            let header = format!(
                                "HTTP/1.1 206 Partial Content\r\nAccept-Ranges: bytes\r\nETag: \"v1\"\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len(),
                                slice.len()
                            );
                            if stream.write_all(header.as_bytes()).await.is_ok() && !head {
                                let _ = stream.write_all(slice).await;
                            }
                        } else {
                            let header = format!(
                                "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            if stream.write_all(header.as_bytes()).await.is_ok() && !head {
                                let _ = stream.write_all(body).await;
                            }
                        }
                        let _ = stream.flush().await;
                        let _ = stream.shutdown().await;
                    });
                }
            }
        }
    });

    let directory = tempfile::tempdir().expect("tempdir");
    let request = DownloadRequest {
        source_url: format!("http://{address}/clip.mp4"),
        save_directory: directory.path().to_path_buf(),
        save_directory_explicit: false,
        file_name: Some("clip.mp4".into()),
        headers: Vec::new(),
        cookie: None,
        referrer: None,
        source_page: Some(nxtools_download::DownloadSourcePage {
            url: "https://video.example.test/watch#top".into(),
            title: "Watch".into(),
        }),
        certificate_policy: Default::default(),
        route_override: Default::default(),
        connection_limit: Some(1),
        speed_limit_bytes_per_second: None,
        expected_total_bytes: None,
        scheduled_at_unix_ms: None,
        adaptive_segment_policy: None,
        media: None,
        category_id: None,
        category_name: None,
        duplicate_strategy: nxtools_download::DownloadDuplicateStrategy::UseDefault,
    };
    let client = HttpDownloadClient::new().expect("client");
    let probe = client
        .probe(&request)
        .await
        .expect("probe must succeed via 403 browser-header fallback");
    assert_eq!(probe.total_bytes, Some(16));
    assert!(probe.supports_ranges);

    let artifact = SegmentedArtifact::create(directory.path().join(".clip.part"), 16)
        .await
        .expect("artifact");
    let segment = DownloadSegment::new(0, 0, 15, 0, DownloadSegmentState::Active).expect("segment");
    let outcome = client
        .download_segment(
            DownloadSegmentTransferRequest::new(
                DownloadTransferContext::new(DownloadTaskId::new(), uuid::Uuid::new_v4()),
                &request,
                &probe,
                &segment,
                &artifact,
                &DownloadSegmentTransferControl::new(DownloadTransferControl::new()),
            ),
            |_| {},
        )
        .await
        .expect("range transfer must also recover via 403 browser-header fallback");
    assert!(matches!(
        outcome,
        DownloadSegmentTransferOutcome::Completed {
            downloaded_bytes: 16
        }
    ));
    let _ = stop_tx.send(());
    let _ = server.await;
}

#[tokio::test]
async fn p1_site_proxy_rules_bypass_global_proxy_for_direct_and_route_matching_hosts_to_proxy() {
    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let proxy_server = DeterministicHttpServer::start_concurrent();
    let direct_server = DeterministicHttpServer::start_concurrent();

    // 1. Global ManualHttp proxy + site rule `127.0.0.1 -> Direct`:
    //    - Request to direct_server (127.0.0.1) bypasses the proxy and reports Direct.
    //    - Request to remote.invalid goes through proxy_server and reports ManualProxy.
    let global_proxy_policy = nxtools_network::NetworkPolicy::new(nxtools_core::NetworkSettings {
        proxy: nxtools_core::NetworkProxySettings {
            mode: nxtools_core::NetworkProxyMode::ManualHttp,
            host: proxy_server.address().ip().to_string(),
            port: proxy_server.address().port(),
        },
        site_rules: vec![nxtools_core::NetworkSiteProxyRule {
            pattern: "127.0.0.1".into(),
            action: nxtools_core::NetworkSiteProxyAction::Direct,
            enabled: true,
        }],
    })
    .expect("global proxy with direct override");
    let client = HttpDownloadClient::with_stall_timeout_and_network(
        Duration::from_secs(3),
        &global_proxy_policy.snapshot().expect("snapshot"),
    )
    .expect("routed client");

    let direct_probe = client
        .probe(&request(&direct_server, "/head-rejected"))
        .await
        .expect("direct rule probe");
    assert_eq!(
        direct_probe
            .server_observation
            .as_ref()
            .map(|obs| obs.route_kind),
        Some(nxtools_download::DownloadRouteKind::Direct)
    );
    assert_eq!(direct_probe.total_bytes, Some(16));

    let mut proxied_req = request(&direct_server, "/head-rejected");
    proxied_req.source_url = "http://proxied.example.invalid/head-rejected".into();
    let proxied_probe = client
        .probe(&proxied_req)
        .await
        .expect("fallback manual proxy probe");
    assert_eq!(
        proxied_probe
            .server_observation
            .as_ref()
            .map(|obs| obs.route_kind),
        Some(nxtools_download::DownloadRouteKind::ManualProxy)
    );
    assert_eq!(proxied_probe.total_bytes, Some(16));

    // 2. Global Direct + site rule `*.github.invalid -> UseProxy`:
    //    - Request to release.github.invalid routes through proxy_server.
    let global_direct_policy = nxtools_network::NetworkPolicy::new(nxtools_core::NetworkSettings {
        proxy: nxtools_core::NetworkProxySettings {
            mode: nxtools_core::NetworkProxyMode::Direct,
            host: proxy_server.address().ip().to_string(),
            port: proxy_server.address().port(),
        },
        site_rules: vec![nxtools_core::NetworkSiteProxyRule {
            pattern: "*.github.invalid".into(),
            action: nxtools_core::NetworkSiteProxyAction::UseProxy,
            enabled: true,
        }],
    })
    .expect("global direct with use_proxy rule");
    let client = HttpDownloadClient::with_stall_timeout_and_network(
        Duration::from_secs(3),
        &global_direct_policy.snapshot().expect("snapshot"),
    )
    .expect("routed direct client");

    let mut gh_req = request(&direct_server, "/head-rejected");
    gh_req.source_url = "http://release.github.invalid/head-rejected".into();
    let gh_probe = client
        .probe(&gh_req)
        .await
        .expect("wildcard UseProxy rule probe");
    assert_eq!(
        gh_probe
            .server_observation
            .as_ref()
            .map(|obs| obs.route_kind),
        Some(nxtools_download::DownloadRouteKind::ManualProxy)
    );
    assert_eq!(gh_probe.total_bytes, Some(16));
}

#[tokio::test]
async fn manual_403_without_referrer_and_attachment_html_binary_succeed() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let _contract = HTTP_CONTRACT_GATE.lock().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind compatibility fixture");
    let address = listener.local_addr().expect("fixture addr");
    let body = b"PK\x03\x04binary-zip-bytes";
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break };
                    tokio::spawn(async move {
                        let mut raw = Vec::new();
                        while !raw.ends_with(b"\r\n\r\n") {
                            let mut byte = [0_u8; 1];
                            if stream.read_exact(&mut byte).await.is_err() { return; }
                            raw.push(byte[0]);
                        }
                        let text = String::from_utf8_lossy(&raw).to_ascii_lowercase();
                        let head = text.starts_with("head ");
                        let has_sec_fetch = text.contains("sec-fetch-mode: navigate")
                            && text.contains("sec-fetch-dest: document")
                            && text.contains("sec-fetch-user: ?1");
                        if !has_sec_fetch {
                            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                            let _ = stream.shutdown().await;
                            return;
                        }
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Disposition: attachment; filename=\"app:v1.zip\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        if stream.write_all(header.as_bytes()).await.is_ok() && !head {
                            let _ = stream.write_all(body).await;
                        }
                        let _ = stream.shutdown().await;
                    });
                }
            }
        }
    });

    let dir = tempfile::tempdir().expect("tempdir");
    let mut req = DownloadRequest {
        source_url: format!("http://{address}/pkg"),
        save_directory: dir.path().to_path_buf(),
        save_directory_explicit: false,
        file_name: None,
        headers: vec![nxtools_download::DownloadRequestHeader {
            name: "User-Agent".into(),
            value: nxtools_core::LEGACY_DOWNLOAD_USER_AGENT.into(),
        }],
        cookie: None,
        referrer: None,
        source_page: None,
        certificate_policy: Default::default(),
        route_override: Default::default(),
        connection_limit: Some(1),
        speed_limit_bytes_per_second: None,
        expected_total_bytes: None,
        scheduled_at_unix_ms: None,
        adaptive_segment_policy: None,
        media: None,
        category_id: None,
        category_name: None,
        duplicate_strategy: nxtools_download::DownloadDuplicateStrategy::UseDefault,
    };
    let client = HttpDownloadClient::with_stall_timeout(Duration::from_secs(3)).expect("client");
    let probe = client
        .probe(&req)
        .await
        .expect("manual 403 fallback must succeed");
    assert_eq!(probe.file_name.as_deref(), Some("app_v1.zip"));
    req.file_name = probe.file_name.clone();
    let outcome = client
        .download(
            &req,
            &probe,
            DownloadTaskId::new(),
            &DownloadTransferControl::new(),
            |_| {},
        )
        .await
        .expect("attachment binary with text/html Content-Type must not false-positive");
    let DownloadTransferOutcome::Completed {
        final_path,
        downloaded_bytes,
    } = outcome
    else {
        panic!("expected completed transfer");
    };
    assert_eq!(downloaded_bytes, body.len() as u64);
    assert_eq!(std::fs::read(&final_path).expect("read output"), body);
    let _ = stop_tx.send(());
    let _ = server.await;
}
