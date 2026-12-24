mod support;

#[path = "support/b4_url_cases.rs"]
mod lifecycle;
#[path = "support/b4_url.rs"]
mod url_server;
use std::path::Path;
use std::time::Duration;

use nxtools_download::{
    DOWNLOAD_COMMAND_PROTOCOL_VERSION, DownloadCommand, DownloadCommandEnvelope,
    DownloadCommandOutcome, DownloadDuplicateStrategy, DownloadEngine, DownloadRequest,
    DownloadStatus, DownloadTaskId, RequestOrigin, SqliteDownloadStore,
};
use uuid::Uuid;

fn request(source_url: String, directory: &Path) -> DownloadRequest {
    DownloadRequest {
        source_url,
        save_directory: directory.to_owned(),
        save_directory_explicit: false,
        file_name: Some("retained.bin".into()),
        headers: Vec::new(),
        cookie: None,
        referrer: None,
        source_page: None,
        certificate_policy: Default::default(),
        route_override: Default::default(),
        connection_limit: Some(1),
        speed_limit_bytes_per_second: Some(64 * 1024),
        expected_total_bytes: None,
        scheduled_at_unix_ms: None,
        adaptive_segment_policy: None,
        media: None,
        category_id: None,
        category_name: None,
        duplicate_strategy: DownloadDuplicateStrategy::UseDefault,
    }
}

async fn pause_written(
    engine: &DownloadEngine,
    task_id: DownloadTaskId,
) -> nxtools_download::DownloadEngineTask {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let task = engine
            .task(task_id)
            .expect("read task")
            .expect("task exists");
        if task.task.status() == DownloadStatus::Downloading
            && task.downloaded_bytes > 0
            && task
                .total_bytes
                .is_some_and(|total| task.downloaded_bytes < total)
        {
            break;
        }
        assert!(
            !matches!(
                task.task.status(),
                DownloadStatus::Completed | DownloadStatus::Failed | DownloadStatus::Finalizing
            ),
            "transfer ended before a partial checkpoint: {:?}",
            task.error
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "writer must produce partial bytes: {:?}",
            task.error
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    engine.pause(task_id).expect("explicit pause");
    let paused = engine
        .wait_for_terminal(task_id, Duration::from_secs(5))
        .await
        .expect("writer drain");
    assert_eq!(paused.task.status(), DownloadStatus::Paused);
    assert!(
        paused.downloaded_bytes > 0
            && paused.downloaded_bytes < paused.total_bytes.expect("known total")
    );
    engine
        .set_task_speed_limit(task_id, None)
        .expect("remove checkpoint rate limit before replacement");
    engine
        .task(task_id)
        .expect("updated paused task")
        .expect("same paused identity")
}

fn replacement(
    engine: &DownloadEngine,
    task_id: DownloadTaskId,
    old: &str,
    new: &str,
    operation_id: Uuid,
) -> nxtools_download::DownloadCommandResult {
    engine.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: operation_id,
        origin: RequestOrigin::Ui,
        command: DownloadCommand::ReplacePausedUrl(
            nxtools_download::DownloadPausedUrlReplacement {
                task_id,
                operation_id,
                generation: engine.session_generation(),
                expected_revision: engine
                    .paused_url_replacement_revision(task_id)
                    .expect("current attempt revision"),
                expected_source_url: old.to_owned(),
                source_url: new.to_owned(),
                refreshed_context: None,
            },
        ),
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b4_ref08_compatible_replacement_preserves_written_plan_and_reopens() {
    let server = url_server::UrlServer::start().await;
    let directory = tempfile::tempdir().expect("owned output");
    let database = directory.path().join("downloads.sqlite3");
    let old = server.url("/old");
    let new = server.url("/new");
    let engine = DownloadEngine::open(&database).expect("original engine");
    let mut original = request(old.clone(), directory.path());
    original.source_page = Some(nxtools_download::DownloadSourcePage {
        url: "https://page.example.test/original".into(),
        title: "Original page".into(),
    });
    let task_id = engine
        .submit(original, RequestOrigin::Ui)
        .expect("original admission");
    let paused = pause_written(&engine, task_id).await;
    let artifact = paused
        .temporary_path
        .clone()
        .expect("owned partial artifact");
    let partial_bytes = std::fs::read(&artifact).expect("written partial file");
    let store = SqliteDownloadStore::open(&database).expect("original SQLite store");
    let before = store
        .load_transfer_plan(task_id)
        .expect("persisted plan")
        .expect("plan exists");
    assert!(
        before
            .segments()
            .iter()
            .any(|segment| segment.downloaded_bytes() > 0)
    );
    assert!(
        store
            .is_queue_task_user_paused(task_id)
            .expect("explicit pause admission")
    );
    assert!(!store.is_queue_task_eligible(task_id).expect("not queued"));

    let operation_id = Uuid::new_v4();
    let result = replacement(&engine, task_id, &old, &new, operation_id);
    assert_eq!(result.request_id, operation_id);
    assert!(
        matches!(result.outcome, DownloadCommandOutcome::Accepted { task_id: Some(id) } if id == task_id),
        "compatible paused replacement must be accepted: {:?}",
        result.outcome
    );
    let accepted = engine
        .task(task_id)
        .expect("accepted task")
        .expect("same identity");
    let mut expected = paused.task.request().clone();
    expected.source_url = new.clone();
    assert_eq!(
        accepted.task.request(),
        &expected,
        "only source changes in retained context"
    );
    assert_eq!(accepted.task.status(), DownloadStatus::Paused);
    assert_eq!(accepted.downloaded_bytes, paused.downloaded_bytes);
    assert_eq!(accepted.temporary_path.as_ref(), Some(&artifact));
    assert_eq!(
        std::fs::read(&artifact).expect("retained artifact"),
        partial_bytes
    );
    let after = store
        .load_transfer_plan(task_id)
        .expect("committed plan")
        .expect("same plan");
    assert_eq!(
        after.segments(),
        before.segments(),
        "segment identity and checkpoints are retained"
    );
    assert_eq!(after.final_url(), new);
    assert_eq!(after.validator(), before.validator());
    assert_eq!(
        store
            .load_task(task_id)
            .expect("durable task")
            .expect("task exists")
            .request(),
        &expected
    );
    assert!(
        matches!(
            replacement(&engine, task_id, &old, &new, operation_id).outcome,
            DownloadCommandOutcome::Rejected { .. }
        ),
        "repeat confirmation cannot publish again"
    );
    drop(store);
    drop(engine);

    let reopened = DownloadEngine::open(&database).expect("reopen original engine");
    let restored = reopened
        .task(task_id)
        .expect("restored task")
        .expect("same task");
    assert_eq!(restored.task.request(), &expected);
    assert_eq!(restored.downloaded_bytes, paused.downloaded_bytes);
    reopened.resume(task_id).expect("explicit resume");
    let completed = reopened
        .wait_for_terminal(task_id, Duration::from_secs(5))
        .await
        .expect("resumed terminal");
    assert_eq!(
        completed.task.status(),
        DownloadStatus::Completed,
        "{:?}",
        completed.error
    );
    assert_eq!(completed.task.id(), task_id);
    assert_eq!(
        std::fs::read(directory.path().join("retained.bin")).expect("final output"),
        url_server::CONTENT
    );
    assert!(!artifact.exists());
    drop(reopened);
    server.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p0_failed_expired_url_replacement_preserves_partial_bytes_refreshes_cookie_and_resumes() {
    let server = url_server::UrlServer::start().await;
    let directory = tempfile::tempdir().expect("owned output");
    let database = directory.path().join("downloads.sqlite3");
    let old = server.url("/expiring-old");
    let html_login = server.url("/html-login");
    let fresh = server.url("/fresh-auth");
    let engine = DownloadEngine::open(&database).expect("engine");
    let mut original = request(old.clone(), directory.path());
    original.cookie = Some("stale=1".into());
    original.source_page = Some(nxtools_download::DownloadSourcePage {
        url: "https://source.example.test/release".into(),
        title: "Release page".into(),
    });
    let task_id = engine
        .submit(original, RequestOrigin::Ui)
        .expect("submit expiring task");
    let paused = pause_written(&engine, task_id).await;
    let artifact = paused.temporary_path.clone().expect("partial artifact");
    let partial_bytes = std::fs::read(&artifact).expect("partial bytes");

    let client = reqwest::Client::new();
    client
        .get(server.url("/expire-old"))
        .send()
        .await
        .expect("expire old endpoint");

    engine.resume(task_id).expect("resume expired link");
    let failed = engine
        .wait_for_terminal(task_id, Duration::from_secs(5))
        .await
        .expect("failed terminal");
    assert_eq!(failed.task.status(), DownloadStatus::Failed);
    assert!(failed.error.is_some());
    assert_eq!(
        std::fs::read(&artifact).expect("partial kept on failure"),
        partial_bytes
    );

    let html_reject = replacement(&engine, task_id, &old, &html_login, Uuid::new_v4());
    assert!(
        matches!(
            html_reject.outcome,
            DownloadCommandOutcome::Rejected { ref fault }
                if fault.code == nxtools_download::DownloadFaultCode::UnexpectedWebPage
        ),
        "HTML login candidate must fail as UnexpectedWebPage: {:?}",
        html_reject.outcome
    );
    let still_failed = engine.task(task_id).expect("task").expect("exists");
    assert_eq!(still_failed.task.status(), DownloadStatus::Failed);
    assert_eq!(still_failed.task.request().source_url, old);

    let refresh_op = Uuid::new_v4();
    let refreshed = engine.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: refresh_op,
        origin: RequestOrigin::Ui,
        command: DownloadCommand::ReplacePausedUrl(
            nxtools_download::DownloadPausedUrlReplacement {
                task_id,
                operation_id: refresh_op,
                generation: engine.session_generation(),
                expected_revision: engine
                    .paused_url_replacement_revision(task_id)
                    .expect("revision"),
                expected_source_url: old.clone(),
                source_url: fresh.clone(),
                refreshed_context: Some(nxtools_download::DownloadUrlRefreshContext {
                    headers: None,
                    cookie: Some("fresh=2".into()),
                    referrer: Some("https://source.example.test/release".into()),
                }),
            },
        ),
    });
    assert!(
        matches!(refreshed.outcome, DownloadCommandOutcome::Accepted { task_id: Some(id) } if id == task_id),
        "failed expired task must accept compatible refreshed link: {:?}",
        refreshed.outcome
    );

    let recovered = engine.task(task_id).expect("task").expect("exists");
    assert_eq!(recovered.task.status(), DownloadStatus::Paused);
    assert!(recovered.error.is_none());
    assert_eq!(recovered.task.request().source_url, fresh);
    assert_eq!(recovered.task.request().cookie.as_deref(), Some("fresh=2"));
    assert_eq!(recovered.downloaded_bytes, paused.downloaded_bytes);
    assert_eq!(
        std::fs::read(&artifact).expect("partial retained"),
        partial_bytes
    );

    let store = SqliteDownloadStore::open(&database).expect("store");
    assert!(
        store
            .is_queue_task_user_paused(task_id)
            .expect("user paused")
    );
    assert!(
        !store
            .is_queue_task_eligible(task_id)
            .expect("not yet eligible")
    );
    drop(store);

    engine.resume(task_id).expect("resume refreshed task");
    let completed = engine
        .wait_for_terminal(task_id, Duration::from_secs(5))
        .await
        .expect("completed terminal");
    assert_eq!(
        completed.task.status(),
        DownloadStatus::Completed,
        "{:?}",
        completed.error
    );
    assert_eq!(
        std::fs::read(directory.path().join("retained.bin")).expect("final bytes"),
        url_server::CONTENT
    );
    drop(engine);
    server.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p0_failed_zero_bytes_task_and_controlled_handoff_settle_onto_existing_task() {
    let server = url_server::UrlServer::start().await;
    let directory = tempfile::tempdir().expect("owned output");
    let database = directory.path().join("downloads.sqlite3");
    let dead = server.url("/dead-410");
    let fresh = server.url("/new");
    let engine = DownloadEngine::open(&database).expect("engine");
    let task_id = engine
        .submit(request(dead.clone(), directory.path()), RequestOrigin::Ui)
        .expect("submit dead link");
    let failed = engine
        .wait_for_terminal(task_id, Duration::from_secs(5))
        .await
        .expect("failed terminal");
    assert_eq!(failed.task.status(), DownloadStatus::Failed);
    assert_eq!(failed.downloaded_bytes, 0);

    let accepted = replacement(&engine, task_id, &dead, &fresh, Uuid::new_v4());
    assert!(
        matches!(accepted.outcome, DownloadCommandOutcome::Accepted { task_id: Some(id) } if id == task_id),
        "zero-byte failed task must allow URL replacement: {:?}",
        accepted.outcome
    );
    let paused = engine.task(task_id).expect("task").expect("exists");
    assert_eq!(paused.task.status(), DownloadStatus::Paused);
    assert!(paused.error.is_none());

    let dialog_rx = engine
        .take_browser_dialog_receiver()
        .expect("browser dialog receiver");
    let handoff_id = Uuid::new_v4();
    let engine_for_prepare = engine.clone();
    let fresh_req = request(fresh.clone(), directory.path());
    let prepare_task = tokio::task::spawn_blocking(move || {
        engine_for_prepare.handle_command(DownloadCommandEnvelope {
            protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
            request_id: Uuid::new_v4(),
            origin: RequestOrigin::Browser,
            command: DownloadCommand::BrowserPrepareHandoff {
                handoff_id,
                request: fresh_req,
                open_dialog: true,
                mode: nxtools_download::DownloadSubmitMode::StartNow,
            },
        })
    });
    let dialog = tokio::time::timeout(Duration::from_secs(3), dialog_rx.recv())
        .await
        .expect("dialog received")
        .expect("dialog open");
    assert!(matches!(
        dialog.source,
        nxtools_download::BrowserDownloadDialogSource::ControlledDownload(_)
    ));
    dialog
        .completion
        .send(Ok(()))
        .expect("capture handoff into refresh dialog");
    let prepared = prepare_task.await.expect("prepare finished");
    assert!(
        matches!(
            prepared.outcome,
            DownloadCommandOutcome::BrowserHandoff {
                state: nxtools_download::BrowserHandoffState::Pending,
                ..
            }
        ),
        "interactive controlled handoff stays pending until refresh commits: {:?}",
        prepared.outcome
    );

    let held = engine
        .accept_controlled_handoff_for_existing_task(handoff_id, task_id, true)
        .expect("bind controlled handoff to refreshed task");
    assert!(matches!(
        held,
        DownloadCommandOutcome::BrowserHandoff {
            state: nxtools_download::BrowserHandoffState::Held,
            task_id: Some(id),
            ..
        } if id == task_id
    ));

    let committed = engine.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: Uuid::new_v4(),
        origin: RequestOrigin::Browser,
        command: DownloadCommand::BrowserCommitHandoff {
            handoff_id,
            task_id,
        },
    });
    assert!(matches!(
        committed.outcome,
        DownloadCommandOutcome::BrowserHandoff {
            state: nxtools_download::BrowserHandoffState::Committed,
            task_id: Some(id),
            ..
        } if id == task_id
    ));

    let completed = engine
        .wait_for_terminal(task_id, Duration::from_secs(5))
        .await
        .expect("committed task completes");
    assert_eq!(
        completed.task.status(),
        DownloadStatus::Completed,
        "{:?}",
        completed.error
    );
    assert_eq!(
        engine.tasks().expect("tasks").len(),
        1,
        "settling controlled handoff onto refreshed task must not create a duplicate task"
    );
    assert_eq!(
        std::fs::read(directory.path().join("retained.bin")).expect("final bytes"),
        url_server::CONTENT
    );
    drop(engine);
    server.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b4_3c3_paused_and_failed_hls_refresh_url_and_resume_preserves_completed_segments() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let hold_seg1 = Arc::new(AtomicBool::new(true));
    let v1_expired = Arc::new(AtomicBool::new(false));
    let seen_paths = Arc::new(Mutex::new(Vec::<String>::new()));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind HLS server");
    let address = listener.local_addr().expect("addr");
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let hold_flag = Arc::clone(&hold_seg1);
    let expire_flag = Arc::clone(&v1_expired);
    let paths_log = Arc::clone(&seen_paths);

    let server_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break; };
                    let hold_flag = Arc::clone(&hold_flag);
                    let expire_flag = Arc::clone(&expire_flag);
                    let paths_log = Arc::clone(&paths_log);
                    tokio::spawn(async move {
                        let mut buf = Vec::new();
                        while !buf.ends_with(b"\r\n\r\n") {
                            let mut b = [0_u8; 1];
                            if stream.read_exact(&mut b).await.is_err() { return; }
                            buf.push(b[0]);
                        }
                        let req = String::from_utf8_lossy(&buf).to_string();
                        let path = req.split_whitespace().nth(1).unwrap_or("").to_owned();
                        let has_cookie = req.to_ascii_lowercase().contains("cookie: token=ok");
                        paths_log.lock().expect("log").push(path.clone());
                        if path.starts_with("/expired/") || (path.starts_with("/v1/") && expire_flag.load(Ordering::Acquire)) {
                            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                            return;
                        }
                        let (ct, body): (&str, Vec<u8>) = if path == "/v1/index.m3u8" {
                            ("application/vnd.apple.mpegurl", b"#EXTM3U\n#EXTINF:4,\ns0.ts\n#EXTINF:4,\ns1.ts\n#EXT-X-ENDLIST\n".to_vec())
                        } else if path == "/v2/index.m3u8" && has_cookie {
                            ("application/vnd.apple.mpegurl", b"#EXTM3U\n#EXTINF:4,\ns0.ts?auth=2\n#EXTINF:4,\ns1.ts?auth=2\n#EXT-X-ENDLIST\n".to_vec())
                        } else if path == "/incompatible/index.m3u8" {
                            ("application/vnd.apple.mpegurl", b"#EXTM3U\n#EXTINF:4,\ns0.ts\n#EXT-X-ENDLIST\n".to_vec())
                        } else if path.contains("s0.ts") {
                            ("video/mp2t", b"HLS_SEG0_".to_vec())
                        } else if path.contains("s1.ts") {
                            if path.starts_with("/v1/") && hold_flag.load(Ordering::Acquire) {
                                while hold_flag.load(Ordering::Acquire) {
                                    let mut tmp = [0_u8; 1];
                                    tokio::select! {
                                        _ = tokio::time::sleep(Duration::from_millis(5)) => {}
                                        _ = stream.read(&mut tmp) => return,
                                    }
                                }
                                return;
                            }
                            ("video/mp2t", b"HLS_SEG1".to_vec())
                        } else {
                            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                            return;
                        };
                        let headers = format!("HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                        let _ = stream.write_all(headers.as_bytes()).await;
                        let _ = stream.write_all(&body).await;
                    });
                }
            }
        }
    });

    // 1. Paused HLS task -> incompatible playlist rejected -> compatible refreshed URL + cookie completes without re-downloading s0.
    let directory = tempfile::tempdir().expect("dir");
    let database = directory.path().join("downloads.sqlite3");
    let engine = DownloadEngine::open(&database).expect("engine");
    let old_url = format!("http://{address}/v1/index.m3u8");
    let mut req = request(old_url.clone(), directory.path());
    req.file_name = Some("paused-hls.ts".into());
    req.media = Some(nxtools_download::DownloadRequestMedia::Hls(
        nxtools_download::HlsDownloadRequest {
            playlist_url: old_url.clone(),
            audio_playlist_url: None,
        },
    ));
    let task_id = engine.submit(req, RequestOrigin::Ui).expect("submit");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if seen_paths
            .lock()
            .expect("log")
            .iter()
            .any(|p| p == "/v1/s1.ts")
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    engine.pause(task_id).expect("pause");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(task) = engine.task(task_id).expect("task")
            && task.task.status() == DownloadStatus::Paused
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "wait for paused hls");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    v1_expired.store(true, Ordering::Release);
    hold_seg1.store(false, Ordering::Release);

    let bad = engine.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: Uuid::new_v4(),
        origin: RequestOrigin::Ui,
        command: DownloadCommand::ReplacePausedUrl(
            nxtools_download::DownloadPausedUrlReplacement {
                task_id,
                operation_id: Uuid::new_v4(),
                generation: engine.session_generation(),
                expected_revision: 0,
                expected_source_url: old_url.clone(),
                source_url: format!("http://{address}/incompatible/index.m3u8"),
                refreshed_context: None,
            },
        ),
    });
    assert!(matches!(
        bad.outcome,
        DownloadCommandOutcome::Rejected { .. }
    ));

    let ok = engine.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: Uuid::new_v4(),
        origin: RequestOrigin::Ui,
        command: DownloadCommand::ReplacePausedUrl(
            nxtools_download::DownloadPausedUrlReplacement {
                task_id,
                operation_id: Uuid::new_v4(),
                generation: engine.session_generation(),
                expected_revision: engine
                    .paused_url_replacement_revision(task_id)
                    .expect("revision after rejected attempt"),
                expected_source_url: old_url,
                source_url: format!("http://{address}/v2/index.m3u8"),
                refreshed_context: Some(nxtools_download::DownloadUrlRefreshContext {
                    headers: None,
                    cookie: Some("token=ok".into()),
                    referrer: None,
                }),
            },
        ),
    });
    assert!(matches!(
        ok.outcome,
        DownloadCommandOutcome::Accepted { .. }
    ));

    seen_paths.lock().expect("log").clear();
    engine.resume(task_id).expect("resume");
    let completed = engine
        .wait_for_terminal(task_id, Duration::from_secs(5))
        .await
        .expect("completed");
    assert_eq!(completed.task.status(), DownloadStatus::Completed);
    assert_eq!(
        std::fs::read(directory.path().join("paused-hls.ts")).expect("bytes"),
        b"HLS_SEG0_HLS_SEG1"
    );
    let resumed_paths = seen_paths.lock().expect("log").clone();
    assert!(!resumed_paths.iter().any(|p| p.contains("s0.ts")));

    // 2. Failed HLS task (403 expired URL before plan persisted) -> refresh URL -> completes.
    let expired_url = format!("http://{address}/expired/index.m3u8");
    let mut failed_req = request(expired_url.clone(), directory.path());
    failed_req.file_name = Some("failed-hls.ts".into());
    failed_req.media = Some(nxtools_download::DownloadRequestMedia::Hls(
        nxtools_download::HlsDownloadRequest {
            playlist_url: expired_url.clone(),
            audio_playlist_url: None,
        },
    ));
    let failed_id = engine
        .submit(failed_req, RequestOrigin::Ui)
        .expect("submit failed");
    let failed = engine
        .wait_for_terminal(failed_id, Duration::from_secs(5))
        .await
        .expect("failed");
    assert_eq!(failed.task.status(), DownloadStatus::Failed);
    let refreshed_failed = engine.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: Uuid::new_v4(),
        origin: RequestOrigin::Ui,
        command: DownloadCommand::ReplacePausedUrl(
            nxtools_download::DownloadPausedUrlReplacement {
                task_id: failed_id,
                operation_id: Uuid::new_v4(),
                generation: engine.session_generation(),
                expected_revision: 0,
                expected_source_url: expired_url,
                source_url: format!("http://{address}/v2/index.m3u8"),
                refreshed_context: Some(nxtools_download::DownloadUrlRefreshContext {
                    headers: None,
                    cookie: Some("token=ok".into()),
                    referrer: None,
                }),
            },
        ),
    });
    assert!(matches!(
        refreshed_failed.outcome,
        DownloadCommandOutcome::Accepted { .. }
    ));
    engine
        .resume(failed_id)
        .expect("resume recovered failed hls");
    let recovered = engine
        .wait_for_terminal(failed_id, Duration::from_secs(5))
        .await
        .expect("recovered");
    assert_eq!(recovered.task.status(), DownloadStatus::Completed);
    assert_eq!(
        std::fs::read(directory.path().join("failed-hls.ts")).expect("bytes"),
        b"HLS_SEG0_HLS_SEG1"
    );

    drop(engine);
    let _ = shutdown_tx.send(());
    let _ = server_task.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b4_3c3_paused_dash_refresh_url_and_resume_preserves_completed_fragments() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let hold_seg0 = Arc::new(AtomicBool::new(true));
    let mpd1_expired = Arc::new(AtomicBool::new(false));
    let seen_paths = Arc::new(Mutex::new(Vec::<String>::new()));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind DASH server");
    let address = listener.local_addr().expect("addr");
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let hold_flag = Arc::clone(&hold_seg0);
    let expire_flag = Arc::clone(&mpd1_expired);
    let paths_log = Arc::clone(&seen_paths);

    let server_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break; };
                    let hold_flag = Arc::clone(&hold_flag);
                    let expire_flag = Arc::clone(&expire_flag);
                    let paths_log = Arc::clone(&paths_log);
                    tokio::spawn(async move {
                        let mut buf = Vec::new();
                        while !buf.ends_with(b"\r\n\r\n") {
                            let mut b = [0_u8; 1];
                            if stream.read_exact(&mut b).await.is_err() { return; }
                            buf.push(b[0]);
                        }
                        let req = String::from_utf8_lossy(&buf).to_string();
                        let path = req.split_whitespace().nth(1).unwrap_or("").to_owned();
                        let has_cookie = req.to_ascii_lowercase().contains("cookie: dash=fresh");
                        paths_log.lock().expect("log").push(path.clone());
                        if path.starts_with("/mpd1/") && expire_flag.load(Ordering::Acquire) {
                            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                            return;
                        }
                        let (ct, body): (&str, Vec<u8>) = if path == "/mpd1/manifest.mpd" || (path == "/mpd2/manifest.mpd" && has_cookie) {
                            (
                                "application/dash+xml",
                                br#"<MPD type="static" mediaPresentationDuration="PT4S"><Period><AdaptationSet mimeType="video/mp4"><Representation id="v1" bandwidth="1000000"><SegmentTemplate initialization="init.mp4" media="seg-$Number$.m4s" startNumber="1" duration="2" timescale="1"><SegmentTimeline><S t="0" d="2" r="0"/></SegmentTimeline></SegmentTemplate></Representation></AdaptationSet></Period></MPD>"#.to_vec(),
                            )
                        } else if path.ends_with("/init.mp4") {
                            ("video/mp4", b"DASH_INIT_".to_vec())
                        } else if path.ends_with("/seg-1.m4s") {
                            if path.starts_with("/mpd1/") && hold_flag.load(Ordering::Acquire) {
                                while hold_flag.load(Ordering::Acquire) {
                                    let mut tmp = [0_u8; 1];
                                    tokio::select! {
                                        _ = tokio::time::sleep(Duration::from_millis(5)) => {}
                                        _ = stream.read(&mut tmp) => return,
                                    }
                                }
                                return;
                            }
                            ("video/mp4", b"DASH_SEG1".to_vec())
                        } else {
                            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                            return;
                        };
                        let headers = format!("HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                        let _ = stream.write_all(headers.as_bytes()).await;
                        let _ = stream.write_all(&body).await;
                    });
                }
            }
        }
    });

    let directory = tempfile::tempdir().expect("dir");
    let database = directory.path().join("downloads.sqlite3");
    let engine = DownloadEngine::open(&database).expect("engine");
    let old_url = format!("http://{address}/mpd1/manifest.mpd");
    let mut req = request(old_url.clone(), directory.path());
    req.file_name = Some("paused-dash.mp4".into());
    req.media = Some(nxtools_download::DownloadRequestMedia::Dash(
        nxtools_download::DashDownloadRequest {
            manifest_url: old_url.clone(),
            video_representation_id: Some("v1".into()),
            audio_representation_id: None,
        },
    ));
    let task_id = engine.submit(req, RequestOrigin::Ui).expect("submit dash");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if seen_paths
            .lock()
            .expect("log")
            .iter()
            .any(|p| p == "/mpd1/seg-1.m4s")
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    engine.pause(task_id).expect("pause dash");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(task) = engine.task(task_id).expect("task")
            && task.task.status() == DownloadStatus::Paused
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "wait for paused dash");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    mpd1_expired.store(true, Ordering::Release);
    hold_seg0.store(false, Ordering::Release);

    let ok = engine.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: Uuid::new_v4(),
        origin: RequestOrigin::Ui,
        command: DownloadCommand::ReplacePausedUrl(
            nxtools_download::DownloadPausedUrlReplacement {
                task_id,
                operation_id: Uuid::new_v4(),
                generation: engine.session_generation(),
                expected_revision: engine
                    .paused_url_replacement_revision(task_id)
                    .expect("revision after rejected attempt"),
                expected_source_url: old_url,
                source_url: format!("http://{address}/mpd2/manifest.mpd"),
                refreshed_context: Some(nxtools_download::DownloadUrlRefreshContext {
                    headers: None,
                    cookie: Some("dash=fresh".into()),
                    referrer: None,
                }),
            },
        ),
    });
    assert!(matches!(
        ok.outcome,
        DownloadCommandOutcome::Accepted { .. }
    ));

    seen_paths.lock().expect("log").clear();
    engine.resume(task_id).expect("resume dash");
    let completed = engine
        .wait_for_terminal(task_id, Duration::from_secs(5))
        .await
        .expect("completed");
    assert_eq!(completed.task.status(), DownloadStatus::Completed);
    assert_eq!(
        std::fs::read(directory.path().join("paused-dash.mp4")).expect("bytes"),
        b"DASH_INIT_DASH_SEG1"
    );
    let post_paths = seen_paths.lock().expect("log").clone();
    assert!(!post_paths.iter().any(|p| p.ends_with("/init.mp4")));

    drop(engine);
    let _ = shutdown_tx.send(());
    let _ = server_task.await;
}
