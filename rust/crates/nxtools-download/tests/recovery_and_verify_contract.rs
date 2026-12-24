use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use nxtools_download::{
    ArchiveVerifyFuture, DOWNLOAD_COMMAND_PROTOCOL_VERSION, DownloadArchiveKind,
    DownloadArchiveVerifier, DownloadArchiveVerifyOutcome, DownloadCommand,
    DownloadCommandEnvelope, DownloadCommandOutcome, DownloadEngine, DownloadEvent,
    DownloadFaultCode, DownloadFinishingProgress, DownloadFinishingStage, DownloadRequest,
    DownloadStatus, DownloadSubmitMode, DownloadTaskAction, RequestOrigin,
};

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, payload) in entries {
        let offset = u32::try_from(out.len()).expect("zip offset fits u32");
        let name_bytes = name.as_bytes();
        let name_len = u16::try_from(name_bytes.len()).expect("name len");
        let crc = crc32fast::hash(payload);
        let size = u32::try_from(payload.len()).expect("entry size fits u32");

        // Local file header
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20_u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0_u16.to_le_bytes()); // flags
        out.extend_from_slice(&0_u16.to_le_bytes()); // method = store
        out.extend_from_slice(&0_u16.to_le_bytes()); // mtime
        out.extend_from_slice(&0_u16.to_le_bytes()); // mdate
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes()); // compressed
        out.extend_from_slice(&size.to_le_bytes()); // uncompressed
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(payload);

        // Central directory header
        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20_u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20_u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0_u16.to_le_bytes()); // flags
        central.extend_from_slice(&0_u16.to_le_bytes()); // method = store
        central.extend_from_slice(&0_u16.to_le_bytes()); // mtime
        central.extend_from_slice(&0_u16.to_le_bytes()); // mdate
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0_u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0_u16.to_le_bytes()); // disk number
        central.extend_from_slice(&0_u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0_u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = u32::try_from(out.len()).expect("cd offset");
    let cd_size = u32::try_from(central.len()).expect("cd size");
    let count = u16::try_from(entries.len()).expect("entry count");
    out.extend_from_slice(&central);

    // End of central directory
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out
}

struct MutableRangeState {
    body: Vec<u8>,
    etag: String,
    corrupt_byte_offset: Option<usize>,
    remaining_corruptions: usize,
    reject_all_requests: bool,
    throttle_chunk_delay: Option<Duration>,
    recorded_ranges: Vec<(u64, u64)>,
    get_count: usize,
}

struct MutableRangeServer {
    address: SocketAddr,
    state: Arc<Mutex<MutableRangeState>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl MutableRangeServer {
    fn start(body: Vec<u8>, etag: &str) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mutable range server");
        listener.set_nonblocking(true).expect("nonblocking");
        let address = listener.local_addr().expect("addr");
        let state = Arc::new(Mutex::new(MutableRangeState {
            body,
            etag: etag.to_owned(),
            corrupt_byte_offset: None,
            remaining_corruptions: 0,
            reject_all_requests: false,
            throttle_chunk_delay: None,
            recorded_ranges: Vec::new(),
            get_count: 0,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let state_ref = Arc::clone(&state);
        let stop_ref = Arc::clone(&stop);
        let worker = std::thread::spawn(move || {
            let mut conns = Vec::new();
            while !stop_ref.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let state = Arc::clone(&state_ref);
                        conns.push(std::thread::spawn(move || {
                            stream.set_nonblocking(false).expect("blocking");
                            stream
                                .set_read_timeout(Some(Duration::from_secs(2)))
                                .expect("read timeout");
                            stream
                                .set_write_timeout(Some(Duration::from_secs(2)))
                                .expect("write timeout");
                            let mut raw = Vec::new();
                            while raw.len() < 8192 && !raw.ends_with(b"\r\n\r\n") {
                                let mut byte = [0_u8; 1];
                                match stream.read(&mut byte) {
                                    Ok(1) => raw.push(byte[0]),
                                    _ => return,
                                }
                            }
                            let req = String::from_utf8_lossy(&raw);
                            let is_head = req.starts_with("HEAD ");
                            let req_lower = req.to_ascii_lowercase();
                            let range_hdr = req_lower
                                .lines()
                                .find_map(|line| line.strip_prefix("range: bytes="))
                                .map(str::trim)
                                .map(str::to_owned);
                            let if_range_hdr = req
                                .lines()
                                .find(|line| line.to_ascii_lowercase().starts_with("if-range:"))
                                .and_then(|line| line.split_once(':'))
                                .map(|(_, value)| value.trim().to_owned());

                            let (status, headers, slice, chunk_delay) = {
                                let mut guard = state.lock().expect("server state");
                                let chunk_delay = if range_hdr.as_deref() == Some("0-0") {
                                    None
                                } else {
                                    guard.throttle_chunk_delay
                                };
                                if guard.reject_all_requests {
                                    (
                                        "503 Service Unavailable",
                                        "Content-Length: 0\r\n".to_owned(),
                                        Vec::new(),
                                        None,
                                    )
                                } else {
                                    if !is_head {
                                        guard.get_count += 1;
                                    }
                                    let total = guard.body.len();
                                    let etag = guard.etag.clone();
                                    let if_range_matches = if_range_hdr
                                        .as_deref()
                                        .is_none_or(|value| value == etag);
                                    if let Some(spec) = range_hdr.as_deref()
                                        && if_range_matches
                                    {
                                        let (s, e) = spec.split_once('-').expect("range pair");
                                        let start: usize = s.parse().expect("start");
                                        let end = e
                                            .parse::<usize>()
                                            .unwrap_or(total - 1)
                                            .min(total - 1);
                                        if spec != "0-0" {
                                            guard.recorded_ranges.push((start as u64, end as u64));
                                        }
                                        let mut bytes = guard.body[start..=end].to_vec();
                                        if spec != "0-0"
                                            && guard.remaining_corruptions > 0
                                            && let Some(corrupt_at) = guard.corrupt_byte_offset
                                            && (start..=end).contains(&corrupt_at)
                                        {
                                            bytes[corrupt_at - start] ^= 0xFF;
                                            guard.remaining_corruptions -= 1;
                                        }
                                        let hdrs = format!(
                                            "Accept-Ranges: bytes\r\nContent-Type: application/octet-stream\r\nETag: {etag}\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\n",
                                            bytes.len()
                                        );
                                        ("206 Partial Content", hdrs, bytes, chunk_delay)
                                    } else {
                                        let hdrs = format!(
                                            "Accept-Ranges: bytes\r\nContent-Type: application/octet-stream\r\nETag: {etag}\r\nContent-Length: {total}\r\n"
                                        );
                                        let body_clone = if is_head {
                                            Vec::new()
                                        } else {
                                            guard.body.clone()
                                        };
                                        ("200 OK", hdrs, body_clone, chunk_delay)
                                    }
                                }
                            };
                            if write!(
                                stream,
                                "HTTP/1.1 {status}\r\nConnection: close\r\n{headers}\r\n"
                            )
                            .is_err()
                                || is_head
                            {
                                return;
                            }
                            if let Some(delay) = chunk_delay {
                                for chunk in slice.chunks(8192) {
                                    if stream.write_all(chunk).is_err() {
                                        break;
                                    }
                                    std::thread::sleep(delay);
                                }
                            } else {
                                let _ = stream.write_all(&slice);
                            }
                        }));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => panic!("accept failed: {error}"),
                }
            }
            for conn in conns {
                let _ = conn.join();
            }
        });
        Self {
            address,
            state,
            stop,
            worker: Some(worker),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }
}

impl Drop for MutableRangeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn make_request(
    url: String,
    save_directory: &Path,
    file_name: &str,
    connections: u16,
) -> DownloadRequest {
    serde_json::from_value(serde_json::json!({
        "source_url": url,
        "save_directory": save_directory,
        "file_name": file_name,
        "connection_limit": connections
    }))
    .expect("valid DownloadRequest")
}

#[tokio::test]
async fn r2_engine_resumes_segmented_download_when_strong_etag_drifts_with_matching_bytes() {
    let payload: Vec<u8> = (0..(256 * 1024))
        .map(|idx| ((idx * 17 + 3) % 251) as u8)
        .collect();
    let server = MutableRangeServer::start(payload.clone(), "\"edge-v1\"");
    server.state.lock().expect("state").throttle_chunk_delay = Some(Duration::from_millis(20));
    let dir = tempfile::tempdir().expect("tempdir");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    let events = engine.take_event_receiver().expect("events");

    let request = make_request(server.url("/artifact.bin"), dir.path(), "artifact.bin", 2);
    let task_id = engine.submit(request, RequestOrigin::Ui).expect("submit");

    // Wait until durable progress > 0, then pause deterministically mid-transfer.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if tokio::time::Instant::now() >= deadline {
            panic!("timed out waiting for partial download progress");
        }
        if let Ok(Ok(envelope)) =
            tokio::time::timeout(Duration::from_millis(50), events.recv()).await
            && let DownloadEvent::TaskProgress { progress } = envelope.event
            && progress.task_id == task_id
            && progress.downloaded_bytes > 0
        {
            let _ = engine.handle_command(DownloadCommandEnvelope {
                protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
                request_id: uuid::Uuid::new_v4(),
                origin: RequestOrigin::Ui,
                command: DownloadCommand::Task {
                    task_id,
                    action: DownloadTaskAction::Pause,
                },
            });
            break;
        }
    }

    for _ in 0..80 {
        let snap = engine.task(task_id).expect("task").expect("exists");
        if snap.task.status() == DownloadStatus::Paused {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let paused = engine.task(task_id).expect("task").expect("exists");
    assert_eq!(paused.task.status(), DownloadStatus::Paused);
    assert!(paused.downloaded_bytes > 0);

    // Switch strong ETag on server without changing bytes and remove throttle.
    {
        let mut guard = server.state.lock().expect("state");
        guard.etag = "\"edge-v2\"".to_owned();
        guard.throttle_chunk_delay = None;
    }
    let res = engine.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: uuid::Uuid::new_v4(),
        origin: RequestOrigin::Ui,
        command: DownloadCommand::Task {
            task_id,
            action: DownloadTaskAction::Resume,
        },
    });
    assert!(
        !matches!(res.outcome, DownloadCommandOutcome::Rejected { .. }),
        "resume rejected: {:?}",
        res.outcome
    );

    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(
        terminal.task.status(),
        DownloadStatus::Completed,
        "unexpected error: {:?}",
        terminal.error
    );
    assert_eq!(
        std::fs::read(dir.path().join("artifact.bin")).expect("read artifact"),
        payload
    );
    engine.shutdown_and_wait().expect("shutdown");
}

#[tokio::test]
async fn r2_engine_rejects_strong_etag_drift_when_overlap_bytes_differ() {
    let dir = tempfile::tempdir().expect("tempdir");
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind slow server");
    listener.set_nonblocking(true).expect("nb");
    let slow_addr = listener.local_addr().expect("addr");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let body_a = Arc::new(vec![0xAA_u8; 256 * 1024]);
    let body_b = Arc::new({
        let mut b = vec![0xAA_u8; 256 * 1024];
        b[0..64].fill(0x55);
        b
    });
    let switch_to_b = Arc::new(AtomicBool::new(false));
    let switch_flag = Arc::clone(&switch_to_b);

    let worker = std::thread::spawn(move || {
        let mut conns = Vec::new();
        while !stop_flag.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let body_a = Arc::clone(&body_a);
                    let body_b = Arc::clone(&body_b);
                    let switch_flag = Arc::clone(&switch_flag);
                    conns.push(std::thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                        let mut raw = Vec::new();
                        while raw.len() < 8192 && !raw.ends_with(b"\r\n\r\n") {
                            let mut byte = [0_u8; 1];
                            if stream.read(&mut byte).unwrap_or(0) != 1 {
                                return;
                            }
                            raw.push(byte[0]);
                        }
                        let req = String::from_utf8_lossy(&raw).to_ascii_lowercase();
                        let is_head = req.starts_with("head ");
                        let range_hdr = req
                            .lines()
                            .find_map(|line| line.strip_prefix("range: bytes="))
                            .map(str::trim)
                            .map(str::to_owned);
                        let use_b = switch_flag.load(Ordering::SeqCst);
                        let body = if use_b { &body_b } else { &body_a };
                        let etag = if use_b { "\"edge-b\"" } else { "\"edge-a\"" };
                        let (status, hdrs, slice) = if let Some(spec) = range_hdr.as_deref() {
                            let (s, e) = spec.split_once('-').expect("range");
                            let start: usize = s.parse().expect("start");
                            let end = e.parse::<usize>().unwrap_or(body.len() - 1).min(body.len() - 1);
                            (
                                "206 Partial Content",
                                format!(
                                    "Accept-Ranges: bytes\r\nETag: {etag}\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\n",
                                    body.len(),
                                    end - start + 1
                                ),
                                &body[start..=end],
                            )
                        } else {
                            (
                                "200 OK",
                                format!(
                                    "Accept-Ranges: bytes\r\nETag: {etag}\r\nContent-Length: {}\r\n",
                                    body.len()
                                ),
                                body.as_slice(),
                            )
                        };
                        if write!(
                            stream,
                            "HTTP/1.1 {status}\r\nConnection: close\r\n{hdrs}\r\n"
                        )
                        .is_err()
                            || is_head
                        {
                            return;
                        }
                        if range_hdr.as_deref() == Some("0-0") || use_b {
                            let _ = stream.write_all(slice);
                        } else {
                            // Stream slowly so pause always catches durable checkpoint mid-transfer.
                            for chunk in slice.chunks(8192) {
                                if stream.write_all(chunk).is_err() {
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(20));
                            }
                        }
                    }));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("{e}"),
            }
        }
        for c in conns {
            let _ = c.join();
        }
    });

    let engine = DownloadEngine::open_in_memory().expect("engine");
    let request = make_request(
        format!("http://{slow_addr}/mismatch.bin"),
        dir.path(),
        "mismatch.bin",
        2,
    );
    let task_id = engine.submit(request, RequestOrigin::Ui).expect("submit");
    // Wait long enough for at least one 8 KiB chunk to flush, then pause.
    tokio::time::sleep(Duration::from_millis(120)).await;
    let _ = engine.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: uuid::Uuid::new_v4(),
        origin: RequestOrigin::Ui,
        command: DownloadCommand::Task {
            task_id,
            action: DownloadTaskAction::Pause,
        },
    });
    for _ in 0..80 {
        let state = engine.task(task_id).expect("task").expect("exists");
        if state.task.status() == DownloadStatus::Paused {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let paused = engine.task(task_id).expect("task").expect("exists");
    assert_eq!(paused.task.status(), DownloadStatus::Paused);
    assert!(paused.downloaded_bytes > 0);

    switch_to_b.store(true, Ordering::SeqCst);
    let _ = engine.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: uuid::Uuid::new_v4(),
        origin: RequestOrigin::Ui,
        command: DownloadCommand::Task {
            task_id,
            action: DownloadTaskAction::Resume,
        },
    });
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(terminal.task.status(), DownloadStatus::Failed);
    let fault = terminal.error.expect("fault");
    assert_eq!(fault.code, DownloadFaultCode::Protocol);
    assert!(!dir.path().join("mismatch.bin").exists());

    stop.store(true, Ordering::SeqCst);
    let _ = worker.join();
    engine.shutdown_and_wait().expect("shutdown");
}

#[tokio::test]
async fn r6_valid_zip_verifies_and_publishes_via_verifying_stage() {
    let part_a = vec![0x41_u8; 96 * 1024];
    let part_b = vec![0x42_u8; 96 * 1024];
    let zip_bytes = build_stored_zip(&[("a.bin", &part_a), ("b.bin", &part_b)]);
    let server = MutableRangeServer::start(zip_bytes.clone(), "\"zip-ok\"");
    let dir = tempfile::tempdir().expect("tempdir");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    let events = engine.take_event_receiver().expect("events");

    let task_id = engine
        .submit(
            make_request(server.url("/bundle.zip"), dir.path(), "bundle.zip", 2),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(
        terminal.task.status(),
        DownloadStatus::Completed,
        "unexpected error: {:?}",
        terminal.error
    );
    assert_eq!(
        std::fs::read(dir.path().join("bundle.zip")).expect("read final zip"),
        zip_bytes
    );

    let mut saw_verifying_status = false;
    let mut saw_verifying_stage = false;
    while let Ok(envelope) = events.try_recv() {
        match envelope.event {
            DownloadEvent::TaskChanged { task }
                if task.id() == task_id && task.status() == DownloadStatus::Verifying =>
            {
                saw_verifying_status = true;
            }
            DownloadEvent::TaskProgress { progress }
                if progress.task_id == task_id
                    && progress.finishing
                        == Some(DownloadFinishingProgress {
                            stage: DownloadFinishingStage::Verifying,
                            completed: 0,
                            total: Some(1),
                        }) =>
            {
                saw_verifying_stage = true;
            }
            _ => {}
        }
    }
    assert!(saw_verifying_status, "expected Verifying task transition");
    assert!(
        saw_verifying_stage,
        "expected DownloadFinishingStage::Verifying progress event"
    );
    engine.shutdown_and_wait().expect("shutdown");
}

#[tokio::test]
async fn r6_corrupt_zip_span_repairs_only_intersecting_segment_and_completes() {
    let part_a = vec![0x41_u8; 140 * 1024];
    let part_b = vec![0x42_u8; 120 * 1024];
    let zip_bytes = build_stored_zip(&[("seg0.bin", &part_a), ("seg1.bin", &part_b)]);
    // Total ~ 260 KiB. With connection_limit=2, seg 0 covers [0..~130 KiB), seg 1 covers [~130 KiB..end).
    // Corrupt inside seg1.bin payload (offset 200_000 is well inside seg1.bin and segment 1!).
    let corrupt_offset = 200_000_usize;
    assert!(corrupt_offset < zip_bytes.len() - 512);
    let server = MutableRangeServer::start(zip_bytes.clone(), "\"zip-repair\"");
    {
        let mut guard = server.state.lock().expect("state");
        guard.corrupt_byte_offset = Some(corrupt_offset);
        guard.remaining_corruptions = 1;
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    let task_id = engine
        .submit(
            make_request(server.url("/repair.zip"), dir.path(), "repair.zip", 2),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(
        terminal.task.status(),
        DownloadStatus::Completed,
        "targeted repair should complete: {:?}",
        terminal.error
    );
    assert_eq!(
        std::fs::read(dir.path().join("repair.zip")).expect("read repaired zip"),
        zip_bytes
    );

    let ranges = server.state.lock().expect("state").recorded_ranges.clone();
    // Initial fetch had 2 segments (segment 0 starting at 0, segment 1 starting > 130_000);
    // targeted repair re-requested ONLY segment 1 (starting > 100_000), NOT segment 0 (start == 0).
    assert_eq!(
        ranges.iter().filter(|(start, _)| *start == 0).count(),
        1,
        "segment 0 must not be re-downloaded when only segment 1 is corrupt: {ranges:?}"
    );
    assert!(
        ranges.iter().filter(|(start, _)| *start > 100_000).count() >= 2,
        "corrupt segment 1 must be re-requested for repair: {ranges:?}"
    );
    engine.shutdown_and_wait().expect("shutdown");
}

#[tokio::test]
async fn r6_unrepairable_zip_fails_protocol_and_preserves_part() {
    let part_a = vec![0x41_u8; 140 * 1024];
    let part_b = vec![0x42_u8; 120 * 1024];
    let zip_bytes = build_stored_zip(&[("seg0.bin", &part_a), ("seg1.bin", &part_b)]);
    let server = MutableRangeServer::start(zip_bytes, "\"zip-bad\"");
    {
        let mut guard = server.state.lock().expect("state");
        guard.corrupt_byte_offset = Some(200_000);
        guard.remaining_corruptions = 100; // Corrupt even on repair attempt!
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    let task_id = engine
        .submit(
            make_request(server.url("/broken.zip"), dir.path(), "broken.zip", 2),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(terminal.task.status(), DownloadStatus::Failed);
    let fault = terminal.error.expect("fault");
    assert_eq!(fault.code, DownloadFaultCode::Protocol);
    assert!(!fault.retryable);
    assert!(!dir.path().join("broken.zip").exists());
    assert!(
        terminal.temporary_path.as_ref().is_some_and(|p| p.exists()),
        "corrupt .part must remain preserved for inspection/manual redownload"
    );
    engine.shutdown_and_wait().expect("shutdown");
}

struct MockSevenZVerifier {
    calls: AtomicUsize,
    outcome: DownloadArchiveVerifyOutcome,
}

impl DownloadArchiveVerifier for MockSevenZVerifier {
    fn verify_archive<'a>(
        &'a self,
        _path: &'a Path,
        format_hint: DownloadArchiveKind,
    ) -> ArchiveVerifyFuture<'a> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let outcome = self.outcome.clone();
        Box::pin(async move {
            assert_eq!(format_hint, DownloadArchiveKind::SevenZ);
            Ok(outcome)
        })
    }
}

#[tokio::test]
async fn r6_injected_verifier_rejects_corrupt_7z_and_admits_encrypted_or_verified() {
    let mut sevenz_bytes = b"7z\xbc\xaf\x27\x1c".to_vec();
    sevenz_bytes.extend_from_slice(&[0_u8; 256]);
    let server = MutableRangeServer::start(sevenz_bytes.clone(), "\"7z-v1\"");

    // 1. Corrupt 7z rejected without publishing
    let dir1 = tempfile::tempdir().expect("dir1");
    let engine1 = DownloadEngine::open_in_memory().expect("engine1");
    let verifier_corrupt = Arc::new(MockSevenZVerifier {
        calls: AtomicUsize::new(0),
        outcome: DownloadArchiveVerifyOutcome::Corrupt {
            corrupt_span: None,
            message: "corrupt 7z payload".to_owned(),
        },
    });
    engine1
        .set_archive_verifier(verifier_corrupt.clone())
        .expect("set verifier");
    let t1 = engine1
        .submit(
            make_request(server.url("/a.7z"), dir1.path(), "a.7z", 1),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let term1 = engine1
        .wait_for_terminal(t1, Duration::from_secs(10))
        .await
        .expect("term1");
    assert_eq!(term1.task.status(), DownloadStatus::Failed);
    assert_eq!(
        term1.error.expect("fault").code,
        DownloadFaultCode::Protocol
    );
    assert_eq!(verifier_corrupt.calls.load(Ordering::SeqCst), 1);
    assert!(!dir1.path().join("a.7z").exists());
    assert!(term1.temporary_path.as_ref().is_some_and(|p| p.exists()));
    engine1.shutdown_and_wait().expect("shutdown");

    // 2. Encrypted 7z skipped and published cleanly
    let dir2 = tempfile::tempdir().expect("dir2");
    let engine2 = DownloadEngine::open_in_memory().expect("engine2");
    let verifier_enc = Arc::new(MockSevenZVerifier {
        calls: AtomicUsize::new(0),
        outcome: DownloadArchiveVerifyOutcome::SkippedEncrypted,
    });
    engine2
        .set_archive_verifier(verifier_enc.clone())
        .expect("set verifier");
    let t2 = engine2
        .submit(
            make_request(server.url("/enc.7z"), dir2.path(), "enc.7z", 1),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let term2 = engine2
        .wait_for_terminal(t2, Duration::from_secs(10))
        .await
        .expect("term2");
    assert_eq!(term2.task.status(), DownloadStatus::Completed);
    assert_eq!(verifier_enc.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        std::fs::read(dir2.path().join("enc.7z")).expect("enc"),
        sevenz_bytes
    );
    engine2.shutdown_and_wait().expect("shutdown");
}

#[cfg(windows)]
struct LockingVerifier {
    lock_on_call: AtomicUsize,
    calls: AtomicUsize,
    held_handle: Mutex<Option<std::fs::File>>,
}

#[cfg(windows)]
impl DownloadArchiveVerifier for LockingVerifier {
    fn verify_archive<'a>(
        &'a self,
        path: &'a Path,
        _format_hint: DownloadArchiveKind,
    ) -> ArchiveVerifyFuture<'a> {
        use std::os::windows::fs::OpenOptionsExt;
        let call_idx = self.calls.fetch_add(1, Ordering::SeqCst);
        let target_call = self.lock_on_call.load(Ordering::SeqCst);
        if call_idx == target_call {
            // Acquire share_mode(1) (FILE_SHARE_READ only; denies DELETE/RENAME -> MoveFileExW hits ERROR_SHARING_VIOLATION=32)
            let file = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(path)
                .expect("acquire exclusive non-delete handle on .part");
            *self.held_handle.lock().expect("lock") = Some(file);
        }
        Box::pin(async move { Ok(DownloadArchiveVerifyOutcome::Verified) })
    }
}

#[cfg(windows)]
struct TransientLockingVerifier {
    hold_duration: Duration,
    calls: AtomicUsize,
}

#[cfg(windows)]
impl DownloadArchiveVerifier for TransientLockingVerifier {
    fn verify_archive<'a>(
        &'a self,
        path: &'a Path,
        _format_hint: DownloadArchiveKind,
    ) -> ArchiveVerifyFuture<'a> {
        use std::os::windows::fs::OpenOptionsExt;
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        let path = path.to_path_buf();
        let hold = self.hold_duration;
        if call == 0 {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&path)
                .expect("acquire transient AV lock handle");
            std::thread::spawn(move || {
                std::thread::sleep(hold);
                drop(file);
            });
        }
        Box::pin(async move { Ok(DownloadArchiveVerifyOutcome::Verified) })
    }
}

#[cfg(windows)]
#[tokio::test]
async fn r7_av_lock_commit_retry_publishes_once_lock_clears() {
    let zip_bytes = build_stored_zip(&[("ok.txt", b"hello archive")]);
    let server = MutableRangeServer::start(zip_bytes.clone(), "\"av-ok\"");
    let dir = tempfile::tempdir().expect("dir");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    engine
        .set_archive_verifier(Arc::new(TransientLockingVerifier {
            hold_duration: Duration::from_millis(320),
            calls: AtomicUsize::new(0),
        }))
        .expect("set verifier");

    let task_id = engine
        .submit(
            make_request(server.url("/av.zip"), dir.path(), "av.zip", 1),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(
        terminal.task.status(),
        DownloadStatus::Completed,
        "commit_prepared should retry past transient 320ms AV lock: {:?}",
        terminal.error
    );
    assert_eq!(
        std::fs::read(dir.path().join("av.zip")).expect("read final"),
        zip_bytes
    );
    engine.shutdown_and_wait().expect("shutdown");
}

#[cfg(windows)]
#[tokio::test]
async fn r7_file_in_use_retains_part_and_recovers_via_retry_without_redownload() {
    let zip_bytes = build_stored_zip(&[
        ("a.bin", &vec![0x51_u8; 96 * 1024]),
        ("b.bin", &vec![0x52_u8; 96 * 1024]),
    ]);
    let server = MutableRangeServer::start(zip_bytes.clone(), "\"lock-retry\"");
    let dir = tempfile::tempdir().expect("dir");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    let verifier = Arc::new(LockingVerifier {
        lock_on_call: AtomicUsize::new(0),
        calls: AtomicUsize::new(0),
        held_handle: Mutex::new(None),
    });
    engine
        .set_archive_verifier(verifier.clone())
        .expect("set verifier");

    let task_id = engine
        .submit(
            make_request(server.url("/locked.zip"), dir.path(), "locked.zip", 2),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let failed = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("failed terminal");
    assert_eq!(failed.task.status(), DownloadStatus::Failed);
    let fault = failed.error.expect("fault");
    assert_eq!(fault.code, DownloadFaultCode::FileInUse);
    assert!(!fault.retryable);
    let part_path = failed.temporary_path.expect("retained part");
    assert!(
        part_path.exists(),
        ".part must stay intact after FileInUse failure"
    );
    assert!(!dir.path().join("locked.zip").exists());

    // Release the OS lock and forbid any new HTTP requests to prove Retry finishes from .part without re-downloading!
    *verifier.held_handle.lock().expect("unlock") = None;
    let gets_before_retry = {
        let mut guard = server.state.lock().expect("state");
        guard.reject_all_requests = true;
        guard.get_count
    };

    let retry_res = engine.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: uuid::Uuid::new_v4(),
        origin: RequestOrigin::Ui,
        command: DownloadCommand::Task {
            task_id,
            action: DownloadTaskAction::Retry,
        },
    });
    assert!(
        !matches!(retry_res.outcome, DownloadCommandOutcome::Rejected { .. }),
        "FileInUse with prepared .part must allow Retry: {:?}",
        retry_res.outcome
    );

    let completed = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("completed terminal");
    assert_eq!(
        completed.task.status(),
        DownloadStatus::Completed,
        "retry error: {:?}",
        completed.error
    );
    assert_eq!(
        std::fs::read(dir.path().join("locked.zip")).expect("read published"),
        zip_bytes
    );
    assert_eq!(
        server.state.lock().expect("state").get_count,
        gets_before_retry
    );
    engine.shutdown_and_wait().expect("shutdown");
}

#[cfg(windows)]
#[tokio::test]
async fn r7_truncated_and_missing_part_recover_cleanly_on_retry() {
    let payload = vec![0x77_u8; 192 * 1024];
    let zip_bytes = build_stored_zip(&[("payload.bin", &payload)]);
    let server = MutableRangeServer::start(zip_bytes.clone(), "\"trunc-v1\"");

    // 1. Truncated .part after FileInUse failure -> clamps segments, re-preallocates, resumes cleanly
    let dir1 = tempfile::tempdir().expect("dir1");
    let engine1 = DownloadEngine::open_in_memory().expect("engine1");
    let verifier1 = Arc::new(LockingVerifier {
        lock_on_call: AtomicUsize::new(0),
        calls: AtomicUsize::new(0),
        held_handle: Mutex::new(None),
    });
    engine1
        .set_archive_verifier(verifier1.clone())
        .expect("set verifier");
    let t1 = engine1
        .submit(
            make_request(server.url("/trunc.zip"), dir1.path(), "trunc.zip", 2),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let failed1 = engine1
        .wait_for_terminal(t1, Duration::from_secs(10))
        .await
        .expect("failed");
    assert_eq!(failed1.task.status(), DownloadStatus::Failed);
    *verifier1.held_handle.lock().expect("unlock") = None;
    let part1 = failed1.temporary_path.expect("part1");
    {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&part1)
            .expect("open part1");
        file.set_len((zip_bytes.len() / 2) as u64)
            .expect("truncate part1");
    }
    let _ = engine1.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: uuid::Uuid::new_v4(),
        origin: RequestOrigin::Ui,
        command: DownloadCommand::Task {
            task_id: t1,
            action: DownloadTaskAction::Retry,
        },
    });
    let done1 = engine1
        .wait_for_terminal(t1, Duration::from_secs(10))
        .await
        .expect("done1");
    assert_eq!(
        done1.task.status(),
        DownloadStatus::Completed,
        "truncated .part recovery failed: {:?}",
        done1.error
    );
    assert_eq!(
        std::fs::read(dir1.path().join("trunc.zip")).expect("read trunc"),
        zip_bytes
    );
    engine1.shutdown_and_wait().expect("shutdown");

    // 2. Missing .part after FileInUse failure -> restarts cleanly
    let dir2 = tempfile::tempdir().expect("dir2");
    let engine2 = DownloadEngine::open_in_memory().expect("engine2");
    let verifier2 = Arc::new(LockingVerifier {
        lock_on_call: AtomicUsize::new(0),
        calls: AtomicUsize::new(0),
        held_handle: Mutex::new(None),
    });
    engine2
        .set_archive_verifier(verifier2.clone())
        .expect("set verifier");
    let t2 = engine2
        .submit(
            make_request(server.url("/missing.zip"), dir2.path(), "missing.zip", 2),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let failed2 = engine2
        .wait_for_terminal(t2, Duration::from_secs(10))
        .await
        .expect("failed2");
    assert_eq!(failed2.task.status(), DownloadStatus::Failed);
    *verifier2.held_handle.lock().expect("unlock") = None;
    let part2 = failed2.temporary_path.expect("part2");
    std::fs::remove_file(&part2).expect("remove part2");

    let _ = engine2.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: uuid::Uuid::new_v4(),
        origin: RequestOrigin::Ui,
        command: DownloadCommand::Task {
            task_id: t2,
            action: DownloadTaskAction::Retry,
        },
    });
    let done2 = engine2
        .wait_for_terminal(t2, Duration::from_secs(10))
        .await
        .expect("done2");
    assert_eq!(
        done2.task.status(),
        DownloadStatus::Completed,
        "missing .part recovery failed: {:?}",
        done2.error
    );
    assert_eq!(
        std::fs::read(dir2.path().join("missing.zip")).expect("read missing"),
        zip_bytes
    );
    engine2.shutdown_and_wait().expect("shutdown");
}

struct SingleResponseServer {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl SingleResponseServer {
    fn start(
        head_content_length: Option<usize>,
        content_type: Option<&'static str>,
        chunked: bool,
        body: Vec<u8>,
    ) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind guard server");
        listener.set_nonblocking(true).expect("nb");
        let address = listener.local_addr().expect("addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_ref = Arc::clone(&stop);
        let body = Arc::new(body);
        let worker = std::thread::spawn(move || {
            while !stop_ref.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                        let mut raw = Vec::new();
                        while raw.len() < 8192 && !raw.ends_with(b"\r\n\r\n") {
                            let mut byte = [0_u8; 1];
                            if stream.read(&mut byte).unwrap_or(0) != 1 {
                                break;
                            }
                            raw.push(byte[0]);
                        }
                        let req = String::from_utf8_lossy(&raw).to_ascii_lowercase();
                        let is_head = req.starts_with("head ");
                        let is_range_probe = req.contains("range: bytes=0-0");
                        let ct = content_type
                            .map(|c| format!("Content-Type: {c}\r\n"))
                            .unwrap_or_default();
                        if is_head || is_range_probe {
                            let len_hdr = head_content_length
                                .map(|n| format!("Content-Length: {n}\r\n"))
                                .unwrap_or_else(|| "Transfer-Encoding: chunked\r\n".to_owned());
                            let _ = write!(
                                stream,
                                "HTTP/1.1 200 OK\r\nConnection: close\r\n{ct}{len_hdr}\r\n"
                            );
                            if !is_head {
                                if head_content_length.is_some() {
                                    let _ = stream.write_all(&body);
                                } else if !body.is_empty() {
                                    let _ = write!(stream, "{:x}\r\n", body.len());
                                    let _ = stream.write_all(&body);
                                    let _ = stream.write_all(b"\r\n0\r\n\r\n");
                                } else {
                                    let _ = stream.write_all(b"0\r\n\r\n");
                                }
                            }
                        } else if chunked {
                            let _ = write!(
                                stream,
                                "HTTP/1.1 200 OK\r\nConnection: close\r\n{ct}Transfer-Encoding: chunked\r\n\r\n"
                            );
                            if !body.is_empty() {
                                let _ = write!(stream, "{:x}\r\n", body.len());
                                let _ = stream.write_all(&body);
                                let _ = stream.write_all(b"\r\n");
                            }
                            let _ = stream.write_all(b"0\r\n\r\n");
                        } else {
                            let _ = write!(
                                stream,
                                "HTTP/1.1 200 OK\r\nConnection: close\r\n{ct}Content-Length: {}\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(&body);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(e) => panic!("{e}"),
                }
            }
        });
        Self {
            address,
            stop,
            worker: Some(worker),
        }
    }
}

impl Drop for SingleResponseServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[tokio::test]
async fn r7_unknown_length_zero_byte_and_probe_mismatch_streams_are_rejected() {
    // 1. Chunked unknown-length ending cleanly at 0 bytes -> rejected
    let empty_server =
        SingleResponseServer::start(None, Some("application/octet-stream"), true, Vec::new());
    let dir1 = tempfile::tempdir().expect("dir1");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    let t1 = engine
        .submit(
            make_request(
                format!("http://{}/empty.bin", empty_server.address),
                dir1.path(),
                "empty.bin",
                1,
            ),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let term1 = engine
        .wait_for_terminal(t1, Duration::from_secs(5))
        .await
        .expect("term1");
    assert_eq!(term1.task.status(), DownloadStatus::Failed);
    assert!(!dir1.path().join("empty.bin").exists());

    // 2. Probe reported 1024 bytes, chunked GET ended at 512 bytes -> rejected (LengthMismatch)
    let trunc_server = SingleResponseServer::start(
        Some(1024),
        Some("application/octet-stream"),
        true,
        vec![0x11_u8; 512],
    );
    let dir2 = tempfile::tempdir().expect("dir2");
    let t2 = engine
        .submit(
            make_request(
                format!("http://{}/short.bin", trunc_server.address),
                dir2.path(),
                "short.bin",
                1,
            ),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let term2 = engine
        .wait_for_terminal(t2, Duration::from_secs(5))
        .await
        .expect("term2");
    assert_eq!(term2.task.status(), DownloadStatus::Failed);
    assert!(!dir2.path().join("short.bin").exists());
    engine.shutdown_and_wait().expect("shutdown");
}

#[tokio::test]
async fn r7_tiny_json_and_xml_error_payloads_rejected_while_text_plain_zip_succeeds() {
    let engine = DownloadEngine::open_in_memory().expect("engine");

    // 1. application/json error content-type
    let json_ct_server = SingleResponseServer::start(
        None,
        Some("application/json"),
        true,
        br#"{"status":"denied"}"#.to_vec(),
    );
    let d1 = tempfile::tempdir().expect("d1");
    let t1 = engine
        .submit(
            make_request(
                format!("http://{}/pkg.zip", json_ct_server.address),
                d1.path(),
                "pkg.zip",
                1,
            ),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let r1 = engine
        .wait_for_terminal(t1, Duration::from_secs(5))
        .await
        .expect("r1");
    assert_eq!(r1.task.status(), DownloadStatus::Failed);
    assert_eq!(
        r1.error.expect("fault").code,
        DownloadFaultCode::UnexpectedWebPage
    );

    // 2. application/octet-stream tiny JSON error body
    let json_body_server = SingleResponseServer::start(
        None,
        Some("application/octet-stream"),
        true,
        br#"  {"error":"expired","code":403}"#.to_vec(),
    );
    let d2 = tempfile::tempdir().expect("d2");
    let t2 = engine
        .submit(
            make_request(
                format!("http://{}/pkg.zip", json_body_server.address),
                d2.path(),
                "pkg.zip",
                1,
            ),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let r2 = engine
        .wait_for_terminal(t2, Duration::from_secs(5))
        .await
        .expect("r2");
    assert_eq!(r2.task.status(), DownloadStatus::Failed);
    assert_eq!(
        r2.error.expect("fault").code,
        DownloadFaultCode::UnexpectedWebPage
    );

    // 3. text/plain chunked tiny XML error body
    let xml_body_server = SingleResponseServer::start(
        None,
        Some("text/plain"),
        true,
        br#"<?xml version="1.0" encoding="UTF-8"?><Error><Code>AccessDenied</Code></Error>"#
            .to_vec(),
    );
    let d3 = tempfile::tempdir().expect("d3");
    let t3 = engine
        .submit(
            make_request(
                format!("http://{}/pkg.zip", xml_body_server.address),
                d3.path(),
                "pkg.zip",
                1,
            ),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let r3 = engine
        .wait_for_terminal(t3, Duration::from_secs(5))
        .await
        .expect("r3");
    assert_eq!(r3.task.status(), DownloadStatus::Failed);
    assert_eq!(
        r3.error.expect("fault").code,
        DownloadFaultCode::UnexpectedWebPage
    );

    // 4. text/plain chunked valid ZIP payload MUST NOT be rejected!
    let valid_zip = build_stored_zip(&[("ok.txt", b"real zip payload")]);
    let plain_zip_server =
        SingleResponseServer::start(None, Some("text/plain"), true, valid_zip.clone());
    let d4 = tempfile::tempdir().expect("d4");
    let t4 = engine
        .submit(
            make_request(
                format!("http://{}/pkg.zip", plain_zip_server.address),
                d4.path(),
                "pkg.zip",
                1,
            ),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let r4 = engine
        .wait_for_terminal(t4, Duration::from_secs(5))
        .await
        .expect("r4");
    assert_eq!(
        r4.task.status(),
        DownloadStatus::Completed,
        "unknown-length text/plain zip must succeed: {:?}",
        r4.error
    );
    assert_eq!(
        std::fs::read(d4.path().join("pkg.zip")).expect("zip"),
        valid_zip
    );
    engine.shutdown_and_wait().expect("shutdown");
}

#[test]
fn r8_submit_command_persists_completion_batch_id_in_completion_snapshot() {
    let dir = tempfile::tempdir().expect("dir");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    let batch_id = uuid::Uuid::new_v4();
    let request = make_request(
        "https://example.test/archive.zip".to_owned(),
        dir.path(),
        "archive.zip",
        1,
    );
    let result = engine.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: uuid::Uuid::new_v4(),
        origin: RequestOrigin::Ui,
        command: DownloadCommand::SubmitWithBatch {
            request,
            mode: DownloadSubmitMode::QueueOnly,
            idempotency_key: None,
            completion_batch_id: Some(batch_id),
        },
    });
    let DownloadCommandOutcome::Accepted {
        task_id: Some(task_id),
    } = result.outcome
    else {
        panic!("expected Accepted outcome, got {:?}", result.outcome);
    };
    let snapshot = engine.completion_snapshot().expect("completion snapshot");
    let entry = snapshot
        .tasks
        .iter()
        .find(|task| task.task_id == task_id)
        .expect("task in completion snapshot");
    assert_eq!(entry.completion_batch_id, Some(batch_id));
    engine.shutdown_and_wait().expect("shutdown");
}

#[tokio::test]
async fn r6_corrupt_zip_offset_zero_magic_triggers_segment_zero_repair() {
    let part_a = vec![0x41_u8; 120 * 1024];
    let part_b = vec![0x42_u8; 140 * 1024];
    let zip_bytes = build_stored_zip(&[("seg0.bin", &part_a), ("seg1.bin", &part_b)]);
    // Corrupt byte 0 ('P' of PK\x03\x04) on the first fetch; EOCD remains intact at tail.
    let server = MutableRangeServer::start(zip_bytes.clone(), "\"zip-seg0-repair\"");
    {
        let mut guard = server.state.lock().expect("state");
        guard.corrupt_byte_offset = Some(0);
        guard.remaining_corruptions = 1;
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    let task_id = engine
        .submit(
            make_request(
                server.url("/repair-seg0.zip"),
                dir.path(),
                "repair-seg0.zip",
                2,
            ),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(
        terminal.task.status(),
        DownloadStatus::Completed,
        "offset-0 ZIP corruption should repair segment 0 and complete: {:?}",
        terminal.error
    );
    assert_eq!(
        std::fs::read(dir.path().join("repair-seg0.zip")).expect("read repaired zip"),
        zip_bytes
    );
    let ranges = server.state.lock().expect("state").recorded_ranges.clone();
    let second_zero_idx = ranges
        .iter()
        .enumerate()
        .filter(|(_, (start, _))| *start == 0)
        .nth(1)
        .map(|(idx, _)| idx)
        .unwrap_or_else(|| {
            panic!("segment 0 must be re-requested after offset-0 corruption: {ranges:?}")
        });
    let seg0_end = (zip_bytes.len() as u64).div_ceil(2) - 1;
    let repair_ranges = &ranges[second_zero_idx..];
    assert!(
        repair_ranges.iter().all(|(_, end)| *end <= seg0_end),
        "repair pass must only re-download segment 0 (<= {seg0_end}), not segment 1: {repair_ranges:?}"
    );
    engine.shutdown_and_wait().expect("shutdown");
}

#[tokio::test]
async fn r6_truncated_eocd_zip_with_unsupported_format_fails_protocol_instead_of_skipping() {
    // Valid local ZIP header (PK\x03\x04, store method, filename "x.bin") but NO EOCD (PK\x05\x06).
    // detect_archive_kind classifies it as Zip; ArchiveEngine::verify_archive returns UnsupportedFormat,
    // which BuiltinArchiveVerifier must treat as Corrupt (never SkippedUnsupported).
    let mut bad_zip = Vec::new();
    bad_zip.extend_from_slice(b"PK\x03\x04");
    bad_zip.extend_from_slice(&20_u16.to_le_bytes());
    bad_zip.extend_from_slice(&0_u16.to_le_bytes());
    bad_zip.extend_from_slice(&0_u16.to_le_bytes()); // method = store
    bad_zip.extend_from_slice(&0_u16.to_le_bytes());
    bad_zip.extend_from_slice(&0_u16.to_le_bytes());
    bad_zip.extend_from_slice(&0_u32.to_le_bytes());
    bad_zip.extend_from_slice(&64_u32.to_le_bytes());
    bad_zip.extend_from_slice(&64_u32.to_le_bytes());
    bad_zip.extend_from_slice(&5_u16.to_le_bytes()); // name_len = 5
    bad_zip.extend_from_slice(&0_u16.to_le_bytes());
    bad_zip.extend_from_slice(b"x.bin");
    bad_zip.extend_from_slice(&[0_u8; 64]);

    let server = MutableRangeServer::start(bad_zip, "\"zip-no-eocd\"");
    let dir = tempfile::tempdir().expect("tempdir");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    let task_id = engine
        .submit(
            make_request(server.url("/no-eocd.zip"), dir.path(), "no-eocd.zip", 1),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(terminal.task.status(), DownloadStatus::Failed);
    let fault = terminal.error.expect("fault");
    assert_eq!(fault.code, DownloadFaultCode::Protocol);
    assert!(!fault.retryable);
    assert!(!dir.path().join("no-eocd.zip").exists());
    engine.shutdown_and_wait().expect("shutdown");
}

#[tokio::test]
async fn r7_probe_nonzero_vs_get_content_length_zero_is_rejected() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind zero-cl server");
    listener.set_nonblocking(true).expect("nb");
    let address = listener.local_addr().expect("addr");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_ref = Arc::clone(&stop);
    let worker = std::thread::spawn(move || {
        while !stop_ref.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    let mut raw = Vec::new();
                    while raw.len() < 8192 && !raw.ends_with(b"\r\n\r\n") {
                        let mut byte = [0_u8; 1];
                        if stream.read(&mut byte).unwrap_or(0) != 1 {
                            break;
                        }
                        raw.push(byte[0]);
                    }
                    let req = String::from_utf8_lossy(&raw).to_ascii_lowercase();
                    if req.starts_with("head ") {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nContent-Length: 1024\r\n\r\n"
                        );
                    } else if req.contains("range: bytes=0-0") {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 405 Method Not Allowed\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                        );
                    } else {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nContent-Length: 0\r\n\r\n"
                        );
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("{e}"),
            }
        }
    });

    let dir = tempfile::tempdir().expect("dir");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    let task_id = engine
        .submit(
            make_request(
                format!("http://{address}/empty-cl.bin"),
                dir.path(),
                "empty-cl.bin",
                1,
            ),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(5))
        .await
        .expect("terminal");
    assert_eq!(terminal.task.status(), DownloadStatus::Failed);
    assert!(!dir.path().join("empty-cl.bin").exists());

    stop.store(true, Ordering::SeqCst);
    let _ = worker.join();
    engine.shutdown_and_wait().expect("shutdown");
}

#[tokio::test]
async fn r6_corrupt_zip_entry_spanning_multi_segment_boundary_repairs_both_segments() {
    // 3 segments across ~384 KiB (with connection_limit = 3, segment size ~128 KiB each):
    // - entry 0 ("head.bin"): 40 KiB (inside seg 0)
    // - entry 1 ("cross.bin"): 200 KiB (spans seg 0 [~40 KiB..~128 KiB] AND seg 1 [~128 KiB..~240 KiB])
    // - entry 2 ("tail.bin"): 144 KiB (inside seg 2 [~256 KiB..end])
    let head_data = vec![0x11_u8; 40 * 1024];
    let cross_data = vec![0x22_u8; 200 * 1024];
    let tail_data = vec![0x33_u8; 144 * 1024];
    let zip_bytes = build_stored_zip(&[
        ("head.bin", &head_data),
        ("cross.bin", &cross_data),
        ("tail.bin", &tail_data),
    ]);
    // Corrupt inside segment 1's portion of cross.bin (~offset 180_000).
    let corrupt_offset = 180_000_usize;
    let server = MutableRangeServer::start(zip_bytes.clone(), "\"zip-span-boundary\"");
    {
        let mut guard = server.state.lock().expect("state");
        guard.corrupt_byte_offset = Some(corrupt_offset);
        guard.remaining_corruptions = 1;
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    let task_id = engine
        .submit(
            make_request(server.url("/spanning.zip"), dir.path(), "spanning.zip", 3),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(
        terminal.task.status(),
        DownloadStatus::Completed,
        "multi-segment spanning repair failed: {:?}",
        terminal.error
    );
    assert_eq!(
        std::fs::read(dir.path().join("spanning.zip")).expect("read final"),
        zip_bytes
    );

    let ranges = server.state.lock().expect("state").recorded_ranges.clone();
    let seg_len = zip_bytes.len() as u64 / 3;
    let seg1_start_min = seg_len - 4096;
    let seg2_start_threshold = seg_len * 2 - 4096;
    let seg0_starts: Vec<usize> = ranges
        .iter()
        .enumerate()
        .filter_map(|(idx, (s, _))| (*s == 0).then_some(idx))
        .collect();
    assert!(
        seg0_starts.len() >= 2,
        "seg 0 (intersecting entry 1 start) must be re-requested: {ranges:?}"
    );
    let seg1_initial_start = ranges
        .iter()
        .find_map(|(s, _)| (*s >= seg1_start_min && *s < seg2_start_threshold).then_some(*s))
        .unwrap_or_else(|| panic!("seg 1 initial range missing: {ranges:?}"));
    let seg1_starts: Vec<usize> = ranges
        .iter()
        .enumerate()
        .filter_map(|(idx, (s, _))| (*s == seg1_initial_start).then_some(idx))
        .collect();
    assert!(
        seg1_starts.len() >= 2,
        "seg 1 (intersecting entry 1 body) must be re-requested: {ranges:?}"
    );
    let seg2_initial_start = ranges
        .iter()
        .find_map(|(s, _)| (*s >= seg2_start_threshold).then_some(*s))
        .unwrap_or_else(|| panic!("seg 2 initial range missing: {ranges:?}"));
    assert_eq!(
        ranges
            .iter()
            .filter(|(s, _)| *s == seg2_initial_start)
            .count(),
        1,
        "seg 2 initial start must not be re-requested for repair: {ranges:?}"
    );
    let repair_start_idx = seg0_starts[1].min(seg1_starts[1]);
    let repair_ranges = &ranges[repair_start_idx..];
    assert!(
        repair_ranges
            .iter()
            .all(|(s, e)| *s < seg2_initial_start && *e < seg2_initial_start),
        "repair pass must not re-download seg 2 (>= {seg2_initial_start}): {repair_ranges:?} (all: {ranges:?})"
    );
    engine.shutdown_and_wait().expect("shutdown");
}

#[tokio::test]
async fn r6_encrypted_zip_downloaded_through_engine_skips_decoding_and_completes() {
    let fixture_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../nxtools-archive/tests/fixtures/independent-ae2-256.zip");
    let enc_zip = std::fs::read(&fixture_path).expect("read encrypted zip fixture");
    let server = MutableRangeServer::start(enc_zip.clone(), "\"enc-zip\"");
    let dir = tempfile::tempdir().expect("tempdir");
    let engine = DownloadEngine::open_in_memory().expect("engine");

    let task_id = engine
        .submit(
            make_request(server.url("/secret.zip"), dir.path(), "secret.zip", 1),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(
        terminal.task.status(),
        DownloadStatus::Completed,
        "encrypted ZIP should pass Verifying as SkippedEncrypted: {:?}",
        terminal.error
    );
    assert_eq!(
        std::fs::read(dir.path().join("secret.zip")).expect("read secret.zip"),
        enc_zip
    );
    engine.shutdown_and_wait().expect("shutdown");
}

#[tokio::test]
async fn r7_unknown_length_midstream_chunked_reset_never_marks_completed() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind reset server");
    listener.set_nonblocking(true).expect("nb");
    let address = listener.local_addr().expect("addr");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_ref = Arc::clone(&stop);
    let worker = std::thread::spawn(move || {
        while !stop_ref.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    let mut raw = Vec::new();
                    while raw.len() < 8192 && !raw.ends_with(b"\r\n\r\n") {
                        let mut byte = [0_u8; 1];
                        if stream.read(&mut byte).unwrap_or(0) != 1 {
                            break;
                        }
                        raw.push(byte[0]);
                    }
                    let req = String::from_utf8_lossy(&raw).to_ascii_lowercase();
                    if req.starts_with("head ") {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nTransfer-Encoding: chunked\r\n\r\n"
                        );
                    } else if req.contains("range: bytes=0-0") {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n0123\r\n0\r\n\r\n"
                        );
                    } else {
                        // Send one chunk without final 0\r\n\r\n terminator and drop connection.
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nTransfer-Encoding: chunked\r\n\r\n10\r\n0123456789abcdef\r\n"
                        );
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("{e}"),
            }
        }
    });

    let dir = tempfile::tempdir().expect("dir");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    let task_id = engine
        .submit(
            make_request(
                format!("http://{address}/mid-reset.bin"),
                dir.path(),
                "mid-reset.bin",
                1,
            ),
            RequestOrigin::Ui,
        )
        .expect("submit");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(terminal.task.status(), DownloadStatus::Failed);
    assert!(!dir.path().join("mid-reset.bin").exists());

    stop.store(true, Ordering::SeqCst);
    let _ = worker.join();
    engine.shutdown_and_wait().expect("shutdown");
}
