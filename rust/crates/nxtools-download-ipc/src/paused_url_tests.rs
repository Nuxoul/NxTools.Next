use super::*;
use nxtools_download::{
    DownloadCommandOutcome, DownloadPausedUrlReplacement, DownloadRequest, DownloadSubmitMode,
    DownloadTaskId, SqliteDownloadStore,
};

#[path = "../../nxtools-download/tests/support/b4_url.rs"]
mod url_fixture;

#[test]
fn b4_e1_draining_pipe_cancels_held_candidate_and_preserves_written_task() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("owned HTTP runtime");
    let server = runtime.block_on(url_fixture::UrlServer::start());
    let directory = tempfile::tempdir().expect("owned downloads");
    let database = directory.path().join("downloads.sqlite3");
    let engine = DownloadEngine::open(&database).expect("original engine");
    let pipe_name = format!(r"\\.\pipe\nxtools-b4-e1-{}", uuid::Uuid::new_v4());
    let activity = DownloadHostActivity::default();
    let host_engine = engine.clone();
    let host_activity = activity.clone();
    let host_name = pipe_name.clone();
    std::thread::spawn(move || {
        run_download_host(&host_name, host_engine, host_activity).expect("original host");
    });
    let mut cleanup = DownloadIpcClient::connect(&pipe_name, Duration::from_secs(3))
        .expect("original cleanup client");
    let mut request: DownloadRequest = serde_json::from_value(serde_json::json!({
        "source_url": server.url("/partial-old"),
        "save_directory": directory.path(),
        "file_name": "retained.bin",
        "connection_limit": 1
    }))
    .expect("ordinary download request");
    request.expected_total_bytes = None;
    let admitted = cleanup
        .command(command_envelope(DownloadCommand::Submit {
            request,
            mode: DownloadSubmitMode::StartNow,
            idempotency_key: None,
        }))
        .expect("original pipe admission");
    let task_id: DownloadTaskId = match admitted.outcome {
        DownloadCommandOutcome::Accepted {
            task_id: Some(task_id),
        } => task_id,
        other => panic!("original admission: {other:?}"),
    };
    let paused = runtime.block_on(async {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let task = engine.task(task_id).expect("task").expect("identity");
            if task.downloaded_bytes > 0 {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "real partial writer");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        engine.pause(task_id).expect("explicit pause");
        engine
            .wait_for_terminal(task_id, Duration::from_secs(5))
            .await
            .expect("writer drain")
    });
    assert_eq!(paused.task.status(), DownloadStatus::Paused);
    assert!(
        paused.downloaded_bytes > 0 && paused.downloaded_bytes < url_fixture::CONTENT.len() as u64
    );
    let store = SqliteDownloadStore::open(&database).expect("original store");
    let plan = store
        .load_transfer_plan(task_id)
        .expect("plan")
        .expect("written plan");
    let artifact = paused.temporary_path.as_ref().expect("artifact");
    let bytes = std::fs::read(artifact).expect("written bytes");
    let detail = cleanup
        .command(command_envelope(DownloadCommand::TaskDetail { task_id }))
        .expect("freshness over original pipe");
    let revision = match detail.outcome {
        DownloadCommandOutcome::TaskDetail(detail) => detail.paused_url_revision,
        other => panic!("original detail: {other:?}"),
    };
    assert_eq!(revision, 0);
    let operation_id = uuid::Uuid::new_v4();
    let replacement = DownloadPausedUrlReplacement {
        task_id,
        operation_id,
        generation: engine.session_generation(),
        expected_revision: revision,
        expected_source_url: paused.task.request().source_url.clone(),
        source_url: server.url("/held"),
        refreshed_context: None,
    };
    let attempt = command_envelope(DownloadCommand::ReplacePausedUrl(replacement.clone()));
    let attempt_correlation = attempt.request_id;
    let mut candidate = DownloadIpcClient::connect(&pipe_name, Duration::from_secs(3))
        .expect("concurrent original candidate client");
    let (finished, terminal) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = candidate
            .command(attempt)
            .expect("candidate terminal over original pipe");
        drop(candidate);
        finished.send(result).expect("terminal observation");
    });
    runtime.block_on(server.wait_held());
    assert!(
        server.hold.load(Ordering::Acquire),
        "fixture has not released candidate"
    );
    assert!(terminal.try_recv().is_err(), "probe is physically held");
    activity.begin_draining();
    assert_eq!(activity.readiness(), DownloadHostReadiness::Draining);
    let requests_before = server.requests.lock().expect("HTTP facts").len();
    let refused = cleanup
        .command(command_envelope(DownloadCommand::ReplacePausedUrl(
            DownloadPausedUrlReplacement {
                operation_id: uuid::Uuid::new_v4(),
                expected_revision: revision + 1,
                source_url: server.url("/same"),
                ..replacement
            },
        )))
        .expect("draining refusal");
    assert!(
        matches!(refused.outcome, DownloadCommandOutcome::Rejected { fault } if fault.code == DownloadFaultCode::Unavailable)
    );
    assert_eq!(
        server.requests.lock().expect("HTTP facts").len(),
        requests_before
    );
    let cancel = command_envelope(DownloadCommand::CancelPausedUrlReplacement {
        task_id,
        operation_id,
    });
    let cancel_correlation = cancel.request_id;
    let acknowledged = cleanup
        .command(cancel.clone())
        .expect("precise cancellation while draining");
    assert_eq!(acknowledged.request_id, cancel_correlation);
    assert!(matches!(
        acknowledged.outcome,
        DownloadCommandOutcome::Accepted { .. }
    ));
    let retired = terminal
        .recv_timeout(Duration::from_secs(5))
        .expect("candidate physically returns");
    assert_eq!(retired.request_id, attempt_correlation);
    assert!(
        matches!(retired.outcome, DownloadCommandOutcome::Rejected { fault } if fault.code == DownloadFaultCode::Cancelled)
    );
    worker.join().expect("candidate caller exited");
    runtime.block_on(server.wait_drained());
    let retired_cancel = cleanup
        .command(cancel)
        .expect("lease retirement observation");
    assert!(
        matches!(retired_cancel.outcome, DownloadCommandOutcome::Rejected { fault } if fault.code == DownloadFaultCode::InvalidState)
    );
    let current = engine.task(task_id).expect("task").expect("same identity");
    assert_eq!(current.task, paused.task);
    assert_eq!(current.probe, paused.probe);
    assert_eq!(current.downloaded_bytes, paused.downloaded_bytes);
    assert_eq!(current.temporary_path, paused.temporary_path);
    assert_eq!(
        store.load_task(task_id).expect("durable task").as_ref(),
        Some(&paused.task)
    );
    assert_eq!(
        store
            .load_transfer_plan(task_id)
            .expect("retained plan")
            .as_ref(),
        Some(&plan)
    );
    assert_eq!(std::fs::read(artifact).expect("retained artifact"), bytes);
    assert!(
        store
            .is_queue_task_user_paused(task_id)
            .expect("explicit user pause")
    );
    assert!(!store.is_queue_task_eligible(task_id).expect("not eligible"));
    assert_eq!(
        engine
            .paused_url_replacement_revision(task_id)
            .expect("retired revision"),
        1
    );
    drop(cleanup);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while activity.connected_clients() != 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "all original pipe clients drain"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let address = server.address;
    runtime.block_on(server.close());
    assert!(
        std::net::TcpStream::connect(address).is_err(),
        "owned HTTP listener exited"
    );
}

#[test]
fn b4_3c3_ipc_replace_paused_url_refreshes_hls_task_and_resumes() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("owned HLS runtime");

    let hold_seg1 = Arc::new(AtomicBool::new(true));
    let v1_expired = Arc::new(AtomicBool::new(false));
    let seen_paths = Arc::new(Mutex::new(Vec::<String>::new()));

    let hold_flag = Arc::clone(&hold_seg1);
    let expire_flag = Arc::clone(&v1_expired);
    let paths_log = Arc::clone(&seen_paths);

    let (address, server_task, shutdown_tx) = runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind HLS server");
        let address = listener.local_addr().expect("addr");
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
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
                            let has_fresh_cookie = req.to_ascii_lowercase().contains("cookie: hls=fresh");
                            paths_log.lock().expect("log").push(path.clone());
                            if path.starts_with("/v1/") && expire_flag.load(Ordering::Acquire) {
                                let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                                return;
                            }
                            let (ct, body): (&str, Vec<u8>) = if path == "/v1/index.m3u8" {
                                ("application/vnd.apple.mpegurl", b"#EXTM3U\n#EXTINF:4,\ns0.ts\n#EXTINF:4,\ns1.ts\n#EXT-X-ENDLIST\n".to_vec())
                            } else if path == "/v2/index.m3u8?token=fresh" && has_fresh_cookie {
                                ("application/vnd.apple.mpegurl", b"#EXTM3U\n#EXTINF:4,\ns0.ts?token=fresh\n#EXTINF:4,\ns1.ts?token=fresh\n#EXT-X-ENDLIST\n".to_vec())
                            } else if path.contains("s0.ts") {
                                ("video/mp2t", b"SEG0_BYTES_".to_vec())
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
                                ("video/mp2t", b"SEG1_BYTES".to_vec())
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
        (address, task, shutdown_tx)
    });

    let directory = tempfile::tempdir().expect("temp dir");
    let database = directory.path().join("downloads.sqlite3");
    let engine = DownloadEngine::open(&database).expect("engine");
    let pipe_name = format!(r"\\.\pipe\nxtools-3c3-hls-{}", uuid::Uuid::new_v4());
    let activity = DownloadHostActivity::default();
    let host_engine = engine.clone();
    let host_activity = activity.clone();
    let host_name = pipe_name.clone();
    std::thread::spawn(move || {
        run_download_host(&host_name, host_engine, host_activity).expect("host");
    });
    let mut client =
        DownloadIpcClient::connect(&pipe_name, Duration::from_secs(3)).expect("client");

    let old_url = format!("http://{address}/v1/index.m3u8");
    let request: DownloadRequest = serde_json::from_value(serde_json::json!({
        "source_url": old_url,
        "save_directory": directory.path(),
        "file_name": "movie.ts",
        "connection_limit": 1,
        "media": {
            "kind": "hls",
            "data": { "playlist_url": format!("http://{address}/v1/index.m3u8") }
        }
    }))
    .expect("hls request");
    let admitted = client
        .command(command_envelope(DownloadCommand::Submit {
            request,
            mode: DownloadSubmitMode::StartNow,
            idempotency_key: None,
        }))
        .expect("submit");
    let task_id = match admitted.outcome {
        DownloadCommandOutcome::Accepted { task_id: Some(id) } => id,
        other => panic!("expected accepted: {other:?}"),
    };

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
        assert!(
            std::time::Instant::now() < deadline,
            "wait for s0 complete and s1 in flight"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    engine.pause(task_id).expect("pause hls");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let paused = loop {
        if let Some(task) = engine.task(task_id).expect("task")
            && task.task.status() == nxtools_download::DownloadStatus::Paused
        {
            break task;
        }
        assert!(std::time::Instant::now() < deadline, "wait for paused hls");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(paused.downloaded_bytes > 0);
    v1_expired.store(true, Ordering::Release);
    hold_seg1.store(false, Ordering::Release);

    let new_url = format!("http://{address}/v2/index.m3u8?token=fresh");
    let replace_reply = client
        .command(command_envelope(DownloadCommand::ReplacePausedUrl(
            DownloadPausedUrlReplacement {
                task_id,
                operation_id: uuid::Uuid::new_v4(),
                generation: engine.session_generation(),
                expected_revision: 0,
                expected_source_url: old_url,
                source_url: new_url,
                refreshed_context: Some(nxtools_download::DownloadUrlRefreshContext {
                    headers: None,
                    cookie: Some("hls=fresh".into()),
                    referrer: Some("https://video.example.test/".into()),
                }),
            },
        )))
        .expect("replace hls url over IPC");
    assert!(
        matches!(
            replace_reply.outcome,
            DownloadCommandOutcome::Accepted { .. }
        ),
        "IPC HLS replacement must succeed: {:?}",
        replace_reply.outcome
    );

    seen_paths.lock().expect("log").clear();
    let resume_reply = client
        .command(command_envelope(DownloadCommand::Task {
            task_id,
            action: nxtools_download::DownloadTaskAction::Resume,
        }))
        .expect("resume");
    assert!(matches!(
        resume_reply.outcome,
        DownloadCommandOutcome::Accepted { .. }
    ));

    let terminal = runtime
        .block_on(engine.wait_for_terminal(task_id, Duration::from_secs(5)))
        .expect("terminal");
    assert_eq!(
        terminal.task.status(),
        nxtools_download::DownloadStatus::Completed
    );
    assert_eq!(
        std::fs::read(directory.path().join("movie.ts")).expect("movie"),
        b"SEG0_BYTES_SEG1_BYTES"
    );
    let post_resume_paths = seen_paths.lock().expect("log").clone();
    assert!(
        !post_resume_paths.iter().any(|p| p.contains("s0.ts")),
        "completed s0.ts must not be re-downloaded after URL refresh: {post_resume_paths:?}"
    );

    drop(client);
    let _ = shutdown_tx.send(());
    let _ = runtime.block_on(server_task);
}
