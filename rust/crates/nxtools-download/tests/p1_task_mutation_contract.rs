use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use nxtools_download::{
    DOWNLOAD_COMMAND_PROTOCOL_VERSION, DownloadCommand, DownloadCommandEnvelope,
    DownloadCommandOutcome, DownloadEngine, DownloadFaultCode, DownloadRequest,
    DownloadRequestMedia, DownloadStatus, DownloadTaskAction, DownloadTaskId, HlsDownloadRequest,
    RequestOrigin,
};
use uuid::Uuid;

fn test_request(source_url: String, save_directory: &Path, file_name: &str) -> DownloadRequest {
    DownloadRequest {
        source_url,
        save_directory: save_directory.to_path_buf(),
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
        expected_total_bytes: None,
        scheduled_at_unix_ms: None,
        adaptive_segment_policy: None,
        media: None,
        category_id: None,
        category_name: None,
        duplicate_strategy: nxtools_download::DownloadDuplicateStrategy::UseDefault,
    }
}

fn send_task_action(
    engine: &DownloadEngine,
    task_id: DownloadTaskId,
    action: DownloadTaskAction,
) -> DownloadCommandOutcome {
    engine
        .handle_command(DownloadCommandEnvelope {
            protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
            request_id: Uuid::new_v4(),
            origin: RequestOrigin::Ui,
            command: DownloadCommand::Task { task_id, action },
        })
        .outcome
}

type GatedRangeServer = (
    String,
    Arc<AtomicUsize>,
    mpsc::Receiver<()>,
    Arc<Mutex<Option<mpsc::Sender<()>>>>,
    Arc<AtomicBool>,
    std::thread::JoinHandle<()>,
);

fn spawn_gated_range_server(payload: Vec<u8>, gate_after_bytes: usize) -> GatedRangeServer {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind gated server");
    listener
        .set_nonblocking(true)
        .expect("configure nonblocking listener");
    let address = listener.local_addr().expect("read local addr");
    let get_count = Arc::new(AtomicUsize::new(0));
    let get_count_thread = Arc::clone(&get_count);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let (reached_tx, reached_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_holder = Arc::new(Mutex::new(Some(release_tx)));
    let gated_once = Arc::new(AtomicBool::new(false));
    let release_rx = Arc::new(Mutex::new(release_rx));

    let handle = std::thread::spawn(move || {
        let mut workers = Vec::new();
        while !stop_thread.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let payload = payload.clone();
                    let get_count = Arc::clone(&get_count_thread);
                    let reached_tx = reached_tx.clone();
                    let release_rx = Arc::clone(&release_rx);
                    let gated_once = Arc::clone(&gated_once);
                    workers.push(std::thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                        let mut buf = [0_u8; 4096];
                        let Ok(n) = stream.read(&mut buf) else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let first_line = req.lines().next().unwrap_or("");
                        let is_head = first_line.starts_with("HEAD ");
                        let range_header = req.lines().find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("range").then(|| v.trim().to_owned())
                        });
                        let total = payload.len();
                        if is_head {
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nAccept-Ranges: bytes\r\nETag: \"p1-mutation-v1\"\r\nConnection: close\r\n\r\n"
                            );
                            let _ = stream.write_all(response.as_bytes());
                            return;
                        }
                        let (start, end, status_line, content_range) = if let Some(range) =
                            range_header.as_deref().and_then(|v| v.strip_prefix("bytes="))
                        {
                            let (s, e) = range.split_once('-').unwrap_or(("0", ""));
                            let start = s.parse::<usize>().unwrap_or(0).min(total.saturating_sub(1));
                            let end = if e.is_empty() {
                                total - 1
                            } else {
                                e.parse::<usize>().unwrap_or(total - 1).min(total - 1)
                            };
                            (
                                start,
                                end,
                                "HTTP/1.1 206 Partial Content",
                                Some(format!("Content-Range: bytes {start}-{end}/{total}\r\n")),
                            )
                        } else {
                            (0, total - 1, "HTTP/1.1 200 OK", None)
                        };
                        let slice = &payload[start..=end];
                        if slice.len() > 1 {
                            get_count.fetch_add(1, Ordering::AcqRel);
                        }
                        let header = format!(
                            "{status_line}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nETag: \"p1-mutation-v1\"\r\n{}Connection: close\r\n\r\n",
                            slice.len(),
                            content_range.as_deref().unwrap_or("")
                        );
                        if stream.write_all(header.as_bytes()).is_err() {
                            return;
                        }
                        let should_gate = gate_after_bytes < slice.len()
                            && !gated_once.swap(true, Ordering::AcqRel);
                        if should_gate {
                            if stream.write_all(&slice[..gate_after_bytes]).is_err() {
                                return;
                            }
                            let _ = stream.flush();
                            let _ = reached_tx.send(());
                            let _ = release_rx
                                .lock()
                                .expect("lock release_rx")
                                .recv_timeout(Duration::from_secs(10));
                            let _ = stream.write_all(&slice[gate_after_bytes..]);
                        } else {
                            let _ = stream.write_all(slice);
                        }
                        let _ = stream.flush();
                    }));
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
        for worker in workers {
            let _ = worker.join();
        }
    });

    (
        format!("http://{address}/archive.bin"),
        get_count,
        reached_rx,
        release_holder,
        stop,
        handle,
    )
}

#[tokio::test]
async fn p1_move_paused_task_directory_migrates_part_file_and_resumes_byte_identical() {
    let payload: Vec<u8> = (0..196_608_u32)
        .map(|i| ((i * 31 + 7) % 251) as u8)
        .collect();
    let (url, _gets, reached_rx, release_tx, stop, server) =
        spawn_gated_range_server(payload.clone(), 65_536);

    let root = tempfile::tempdir().expect("tempdir");
    let database = root.path().join("downloads.sqlite3");
    let dir_a = root.path().join("dir-a");
    let dir_b = root.path().join("dir-b");
    let blocked_file = root.path().join("not-a-dir.txt");
    std::fs::create_dir_all(&dir_a).expect("create dir_a");
    std::fs::write(&blocked_file, b"file-blocking-dir").expect("create blocking file");

    let engine = DownloadEngine::open(&database).expect("open engine");
    let task_id = engine
        .submit(test_request(url, &dir_a, "movable.bin"), RequestOrigin::Ui)
        .expect("submit movable task");

    reached_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("server started streaming first chunk");
    // Wait briefly so the client receives and flushes the first chunk before pause.
    let deadline = Instant::now() + Duration::from_secs(5);
    while engine
        .task(task_id)
        .expect("read task")
        .is_some_and(|t| t.downloaded_bytes == 0)
    {
        assert!(
            Instant::now() < deadline,
            "task never recorded partial bytes"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    engine.pause(task_id).expect("pause task");
    if let Some(tx) = release_tx.lock().expect("lock release").take() {
        let _ = tx.send(());
    }
    let pause_deadline = Instant::now() + Duration::from_secs(5);
    let paused_task = loop {
        let task = engine.task(task_id).expect("read").expect("exists");
        if task.task.status() == DownloadStatus::Paused {
            break task;
        }
        assert!(Instant::now() < pause_deadline, "task did not reach Paused");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let old_temp = paused_task
        .temporary_path
        .clone()
        .expect("paused task has .nxtools-part path");
    assert!(old_temp.starts_with(&dir_a));
    assert!(old_temp.exists(), "paused .nxtools-part exists in dir_a");
    let original_part_bytes = std::fs::read(&old_temp).expect("read original part");

    // 1. Idempotent move to same directory succeeds as a no-op.
    assert!(matches!(
        send_task_action(
            &engine,
            task_id,
            DownloadTaskAction::MoveDirectory {
                target_directory: dir_a.clone(),
            }
        ),
        DownloadCommandOutcome::Accepted { task_id: Some(id) } if id == task_id
    ));
    assert!(old_temp.exists());

    // 2. Invalid/unwritable target (an existing file) fails cleanly and preserves old_temp.
    let failed_outcome = send_task_action(
        &engine,
        task_id,
        DownloadTaskAction::MoveDirectory {
            target_directory: blocked_file,
        },
    );
    assert!(matches!(
        failed_outcome,
        DownloadCommandOutcome::Rejected { fault }
            if matches!(fault.code, DownloadFaultCode::Storage | DownloadFaultCode::Permission)
    ));
    assert_eq!(
        std::fs::read(&old_temp).expect("old part intact after failed move"),
        original_part_bytes
    );

    // 3. Valid move to dir_b migrates .nxtools-part and updates SQLite atomically.
    assert!(matches!(
        send_task_action(
            &engine,
            task_id,
            DownloadTaskAction::MoveDirectory {
                target_directory: dir_b.clone(),
            }
        ),
        DownloadCommandOutcome::Accepted { task_id: Some(id) } if id == task_id
    ));
    assert!(
        !old_temp.exists(),
        "old .nxtools-part should be moved out of dir_a"
    );

    // Drop and reopen engine from SQLite to confirm persistence.
    engine
        .shutdown_and_wait()
        .expect("drain engine before reopen");
    drop(engine);

    let reopened = DownloadEngine::open(&database).expect("reopen engine");
    let moved = reopened.task(task_id).expect("read").expect("task exists");
    assert_eq!(moved.task.request().save_directory, dir_b);
    let new_temp = moved.temporary_path.clone().expect("moved temp path");
    assert!(new_temp.starts_with(&dir_b));
    assert!(new_temp.exists(), "migrated .nxtools-part exists in dir_b");

    // 4. Resume and verify completed file in dir_b is byte-identical.
    reopened.resume(task_id).expect("resume moved task");
    let completed = reopened
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("moved task completes");
    assert_eq!(completed.task.status(), DownloadStatus::Completed);
    let final_path = completed.final_path.expect("final path");
    assert_eq!(final_path, dir_b.join("movable.bin"));
    assert_eq!(
        std::fs::read(&final_path).expect("read final file"),
        payload
    );
    assert!(!dir_a.join("movable.bin").exists());

    stop.store(true, Ordering::Release);
    reopened.shutdown_and_wait().expect("shutdown reopened");
    server.join().expect("join server");
}

#[tokio::test]
async fn p1_rename_active_downloading_task_commits_under_new_name_without_restarting() {
    let payload: Vec<u8> = (0..131_072_u32)
        .map(|i| ((i * 17 + 3) % 253) as u8)
        .collect();
    let (url, get_count, reached_rx, release_tx, stop, server) =
        spawn_gated_range_server(payload.clone(), 32_768);

    let root = tempfile::tempdir().expect("tempdir");
    let save_dir = root.path().join("downloads");
    std::fs::create_dir_all(&save_dir).expect("create save dir");
    let engine = DownloadEngine::open_in_memory().expect("open engine");
    let task_id = engine
        .submit(
            test_request(url, &save_dir, "original-name.bin"),
            RequestOrigin::Ui,
        )
        .expect("submit downloading task");

    reached_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("server entered Downloading stream");
    let deadline = Instant::now() + Duration::from_secs(5);
    while engine
        .task(task_id)
        .expect("read task")
        .is_some_and(|t| t.task.status() != DownloadStatus::Downloading)
    {
        assert!(Instant::now() < deadline, "task never entered Downloading");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // While actively downloading, Moving directory must be rejected.
    let move_rejected = send_task_action(
        &engine,
        task_id,
        DownloadTaskAction::MoveDirectory {
            target_directory: root.path().join("other"),
        },
    );
    assert!(matches!(
        move_rejected,
        DownloadCommandOutcome::Rejected { fault } if fault.code == DownloadFaultCode::InvalidState
    ));

    // While actively downloading, RenameFile is accepted and deferred to Finalizing.
    let rename_outcome = send_task_action(
        &engine,
        task_id,
        DownloadTaskAction::RenameFile {
            file_name: "deferred-renamed.bin".into(),
        },
    );
    assert!(matches!(
        rename_outcome,
        DownloadCommandOutcome::Accepted { task_id: Some(id) } if id == task_id
    ));
    let mid_task = engine.task(task_id).expect("read").expect("exists");
    assert_eq!(mid_task.task.status(), DownloadStatus::Downloading);
    assert_eq!(
        mid_task.task.request().file_name.as_deref(),
        Some("deferred-renamed.bin")
    );

    // Release stream gate and verify completion lands at deferred-renamed.bin without restart.
    if let Some(tx) = release_tx.lock().expect("lock release").take() {
        let _ = tx.send(());
    }
    let completed = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("task completes");
    assert_eq!(completed.task.status(), DownloadStatus::Completed);
    assert_eq!(
        get_count.load(Ordering::Acquire),
        1,
        "deferred rename must not restart the active GET stream"
    );
    let expected_final = save_dir.join("deferred-renamed.bin");
    assert_eq!(
        completed.final_path.as_deref(),
        Some(expected_final.as_path())
    );
    assert!(expected_final.exists(), "renamed file must exist");
    assert!(
        !save_dir.join("original-name.bin").exists(),
        "original file name must not exist"
    );
    assert_eq!(std::fs::read(&expected_final).expect("read final"), payload);

    // Once completed, RenameFile and MoveDirectory are both rejected.
    assert!(matches!(
        send_task_action(
            &engine,
            task_id,
            DownloadTaskAction::RenameFile {
                file_name: "after-complete.bin".into(),
            }
        ),
        DownloadCommandOutcome::Rejected { fault } if fault.code == DownloadFaultCode::InvalidState
    ));
    assert!(matches!(
        send_task_action(
            &engine,
            task_id,
            DownloadTaskAction::MoveDirectory {
                target_directory: root.path().join("other"),
            }
        ),
        DownloadCommandOutcome::Rejected { fault } if fault.code == DownloadFaultCode::InvalidState
    ));

    stop.store(true, Ordering::Release);
    engine.shutdown_and_wait().expect("shutdown");
    server.join().expect("join");
}

#[test]
fn p1_rename_and_move_validation_rejects_illegal_names_and_media_tasks() {
    let root = tempfile::tempdir().expect("tempdir");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    let task_id = engine
        .enqueue(
            test_request(
                "https://example.test/sample.bin".into(),
                root.path(),
                "sample.bin",
            ),
            RequestOrigin::Ui,
        )
        .expect("enqueue");

    for invalid in [
        "",
        "   ",
        ".",
        "..",
        "CON",
        "con.txt",
        "COM1",
        "LPT9.bin",
        "sub/file.bin",
        "sub\\file.bin",
        "bad:name.bin",
        "trailing-dot.",
        "trailing-space ",
        "wild*card.bin",
    ] {
        let outcome = send_task_action(
            &engine,
            task_id,
            DownloadTaskAction::RenameFile {
                file_name: invalid.into(),
            },
        );
        assert!(
            matches!(
                outcome,
                DownloadCommandOutcome::Rejected { fault }
                    if fault.code == DownloadFaultCode::InvalidRequest
            ),
            "expected InvalidRequest for illegal Windows filename {invalid:?}"
        );
    }
    assert_eq!(
        engine
            .task(task_id)
            .expect("read")
            .expect("exists")
            .task
            .request()
            .file_name
            .as_deref(),
        Some("sample.bin")
    );

    // Media (HLS) tasks reject MoveDirectory.
    let mut media_request = test_request(
        "https://example.test/master.m3u8".into(),
        root.path(),
        "video.ts",
    );
    media_request.media = Some(DownloadRequestMedia::Hls(HlsDownloadRequest {
        playlist_url: "https://example.test/1080p.m3u8".into(),
        audio_playlist_url: None,
    }));
    let media_task_id = engine
        .enqueue(media_request, RequestOrigin::Ui)
        .expect("enqueue media");
    let media_move = send_task_action(
        &engine,
        media_task_id,
        DownloadTaskAction::MoveDirectory {
            target_directory: root.path().join("moved-media"),
        },
    );
    assert!(matches!(
        media_move,
        DownloadCommandOutcome::Rejected { fault } if fault.code == DownloadFaultCode::InvalidState
    ));

    // Action serialization round-trip check.
    let move_cmd = DownloadCommand::Task {
        task_id,
        action: DownloadTaskAction::MoveDirectory {
            target_directory: PathBuf::from(r"D:\Moved"),
        },
    };
    let move_json = serde_json::to_string(&move_cmd).expect("serialize move");
    assert_eq!(
        serde_json::from_str::<DownloadCommand>(&move_json).expect("deserialize move"),
        move_cmd
    );
    let rename_cmd = DownloadCommand::Task {
        task_id,
        action: DownloadTaskAction::RenameFile {
            file_name: "clean-name.bin".into(),
        },
    };
    let rename_json = serde_json::to_string(&rename_cmd).expect("serialize rename");
    assert_eq!(
        serde_json::from_str::<DownloadCommand>(&rename_json).expect("deserialize rename"),
        rename_cmd
    );
}
