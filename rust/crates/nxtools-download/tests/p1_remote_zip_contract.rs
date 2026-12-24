use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use nxtools_download::{
    DOWNLOAD_COMMAND_PROTOCOL_VERSION, DownloadCertificatePolicy, DownloadCommand,
    DownloadCommandEnvelope, DownloadCommandOutcome, DownloadDuplicateStrategy, DownloadEngine,
    DownloadFaultCode, DownloadRequest, DownloadRequestMedia, DownloadStatus, DownloadSubmitMode,
    RemoteZipDownloadRequest, RequestOrigin,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use uuid::Uuid;

#[derive(Clone)]
struct ServerConfig {
    body: Arc<Vec<u8>>,
    supports_ranges: bool,
    etag: String,
    flip_etag_after_range_requests: Option<usize>,
    bytes_sent: Arc<AtomicU64>,
    range_requests: Arc<AtomicUsize>,
    etag_flipped: Arc<AtomicBool>,
}

struct RangeTestServer {
    url: String,
    bytes_sent: Arc<AtomicU64>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl RangeTestServer {
    fn start(
        body: Vec<u8>,
        supports_ranges: bool,
        etag: &str,
        flip_etag_after_range_requests: Option<usize>,
    ) -> Self {
        let bytes_sent = Arc::new(AtomicU64::new(0));
        let config = ServerConfig {
            body: Arc::new(body),
            supports_ranges,
            etag: etag.to_owned(),
            flip_etag_after_range_requests,
            bytes_sent: Arc::clone(&bytes_sent),
            range_requests: Arc::new(AtomicUsize::new(0)),
            etag_flipped: Arc::new(AtomicBool::new(false)),
        };
        let (addr_tx, addr_rx) = std::sync::mpsc::channel();
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel();
        let handle = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("test tokio runtime");
            runtime.block_on(async move {
                let listener = TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("bind test listener");
                let addr = listener.local_addr().expect("local addr");
                let _ = addr_tx.send(addr);
                loop {
                    tokio::select! {
                        _ = &mut shutdown_rx => break,
                        accepted = listener.accept() => {
                            let Ok((mut stream, _)) = accepted else {
                                break;
                            };
                            let config = config.clone();
                            tokio::spawn(async move {
                                let mut buf = vec![0u8; 8192];
                                let Ok(n) = stream.read(&mut buf).await else {
                                    return;
                                };
                                if n == 0 {
                                    return;
                                }
                                let req = String::from_utf8_lossy(&buf[..n]);
                                let first_line = req.lines().next().unwrap_or_default();
                                let is_head = first_line.starts_with("HEAD ");
                                let mut range_header: Option<String> = None;
                                let mut if_range_header: Option<String> = None;
                                for line in req.lines().skip(1) {
                                    if let Some((name, val)) = line.split_once(':') {
                                        if name.eq_ignore_ascii_case("range") {
                                            range_header = Some(val.trim().to_owned());
                                        } else if name.eq_ignore_ascii_case("if-range") {
                                            if_range_header = Some(val.trim().to_owned());
                                        }
                                    }
                                }
                                let total = config.body.len() as u64;
                                let mut current_etag = config.etag.clone();
                                if let Some(threshold) = config.flip_etag_after_range_requests
                                    && range_header.is_some()
                                {
                                    let count = config.range_requests.fetch_add(1, Ordering::AcqRel) + 1;
                                    if count > threshold {
                                        config.etag_flipped.store(true, Ordering::Release);
                                        current_etag = "\"zip-mutated-v2\"".to_owned();
                                    }
                                } else if config.etag_flipped.load(Ordering::Acquire) {
                                    current_etag = "\"zip-mutated-v2\"".to_owned();
                                }

                                let if_range_matches = if_range_header
                                    .as_deref()
                                    .is_none_or(|expected| expected == current_etag);

                                if config.supports_ranges
                                    && if_range_matches
                                    && let Some(range) = range_header
                                    && let Some(spec) = range.strip_prefix("bytes=")
                                    && let Some((start_str, end_str)) = spec.split_once('-')
                                    && let (Ok(start), Ok(end)) =
                                        (start_str.parse::<u64>(), end_str.parse::<u64>())
                                    && start <= end
                                    && end < total
                                {
                                    let slice = &config.body[start as usize..=end as usize];
                                    let headers = format!(
                                        "HTTP/1.1 206 Partial Content\r\n\
                                         Content-Type: application/zip\r\n\
                                         Accept-Ranges: bytes\r\n\
                                         ETag: {current_etag}\r\n\
                                         Content-Range: bytes {start}-{end}/{total}\r\n\
                                         Content-Length: {}\r\n\
                                         Connection: close\r\n\r\n",
                                        slice.len()
                                    );
                                    let _ = stream.write_all(headers.as_bytes()).await;
                                    if !is_head {
                                        let _ = stream.write_all(slice).await;
                                        config
                                            .bytes_sent
                                            .fetch_add(slice.len() as u64, Ordering::AcqRel);
                                    }
                                    let _ = stream.shutdown().await;
                                    return;
                                }

                                let accept_ranges = if config.supports_ranges { "bytes" } else { "none" };
                                let headers = format!(
                                    "HTTP/1.1 200 OK\r\n\
                                     Content-Type: application/zip\r\n\
                                     Accept-Ranges: {accept_ranges}\r\n\
                                     ETag: {current_etag}\r\n\
                                     Content-Length: {total}\r\n\
                                     Connection: close\r\n\r\n"
                                );
                                let _ = stream.write_all(headers.as_bytes()).await;
                                if !is_head {
                                    let _ = stream.write_all(&config.body).await;
                                    config
                                        .bytes_sent
                                        .fetch_add(total, Ordering::AcqRel);
                                }
                                let _ = stream.shutdown().await;
                            });
                        }
                    }
                }
            });
        });
        let addr = addr_rx.recv().expect("server addr");
        Self {
            url: format!("http://{addr}/bundle.zip"),
            bytes_sent,
            shutdown: Some(shutdown_tx),
            handle: Some(handle),
        }
    }

    fn bytes_sent(&self) -> u64 {
        self.bytes_sent.load(Ordering::Acquire)
    }

    fn reset_bytes_sent(&self) {
        self.bytes_sent.store(0, Ordering::Release);
    }
}

impl Drop for RangeTestServer {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct ZipSpecEntry<'a> {
    name: &'a str,
    payload: &'a [u8],
    method: u16,
    flags: u16,
    crc_override: Option<u32>,
}

fn build_zip_archive(entries: &[ZipSpecEntry<'_>], force_zip64: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central_records: Vec<Vec<u8>> = Vec::new();

    for entry in entries {
        let local_offset = out.len() as u64;
        let crc = entry
            .crc_override
            .unwrap_or_else(|| crc32fast::hash(entry.payload));
        let compressed = match entry.method {
            0 => entry.payload.to_vec(),
            8 => {
                let mut encoder =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                encoder.write_all(entry.payload).expect("deflate write");
                encoder.finish().expect("deflate finish")
            }
            other => panic!("unsupported test method {other}"),
        };
        let name_bytes = entry.name.as_bytes();
        let uncomp_len = entry.payload.len() as u64;
        let comp_len = compressed.len() as u64;

        // Local File Header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&(if force_zip64 { 45u16 } else { 20u16 }).to_le_bytes());
        out.extend_from_slice(&entry.flags.to_le_bytes());
        out.extend_from_slice(&entry.method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        if force_zip64 {
            out.extend_from_slice(&u32::MAX.to_le_bytes());
            out.extend_from_slice(&u32::MAX.to_le_bytes());
        } else {
            out.extend_from_slice(&(comp_len as u32).to_le_bytes());
            out.extend_from_slice(&(uncomp_len as u32).to_le_bytes());
        }
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        let lfh_extra = if force_zip64 {
            let mut extra = Vec::with_capacity(20);
            extra.extend_from_slice(&0x0001u16.to_le_bytes());
            extra.extend_from_slice(&16u16.to_le_bytes());
            extra.extend_from_slice(&uncomp_len.to_le_bytes());
            extra.extend_from_slice(&comp_len.to_le_bytes());
            extra
        } else {
            Vec::new()
        };
        out.extend_from_slice(&(lfh_extra.len() as u16).to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&lfh_extra);
        out.extend_from_slice(&compressed);

        // Central Directory Header
        let mut cd = Vec::new();
        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&(if force_zip64 { 45u16 } else { 20u16 }).to_le_bytes());
        cd.extend_from_slice(&(if force_zip64 { 45u16 } else { 20u16 }).to_le_bytes());
        cd.extend_from_slice(&entry.flags.to_le_bytes());
        cd.extend_from_slice(&entry.method.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        if force_zip64 {
            cd.extend_from_slice(&u32::MAX.to_le_bytes());
            cd.extend_from_slice(&u32::MAX.to_le_bytes());
        } else {
            cd.extend_from_slice(&(comp_len as u32).to_le_bytes());
            cd.extend_from_slice(&(uncomp_len as u32).to_le_bytes());
        }
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        let cd_extra = if force_zip64 {
            let mut extra = Vec::with_capacity(28);
            extra.extend_from_slice(&0x0001u16.to_le_bytes());
            extra.extend_from_slice(&24u16.to_le_bytes());
            extra.extend_from_slice(&uncomp_len.to_le_bytes());
            extra.extend_from_slice(&comp_len.to_le_bytes());
            extra.extend_from_slice(&local_offset.to_le_bytes());
            extra
        } else {
            Vec::new()
        };
        cd.extend_from_slice(&(cd_extra.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
        cd.extend_from_slice(&0u16.to_le_bytes()); // disk start
        cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        cd.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        if force_zip64 {
            cd.extend_from_slice(&u32::MAX.to_le_bytes());
        } else {
            cd.extend_from_slice(&(local_offset as u32).to_le_bytes());
        }
        cd.extend_from_slice(name_bytes);
        cd.extend_from_slice(&cd_extra);
        central_records.push(cd);
    }

    let cd_offset = out.len() as u64;
    for cd in &central_records {
        out.extend_from_slice(cd);
    }
    let cd_size = (out.len() as u64) - cd_offset;
    let entry_count = central_records.len() as u64;

    if force_zip64 {
        let zip64_eocd_offset = out.len() as u64;
        // ZIP64 EOCD Record (56 bytes)
        out.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
        out.extend_from_slice(&44u64.to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&entry_count.to_le_bytes());
        out.extend_from_slice(&entry_count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());

        // ZIP64 EOCD Locator (20 bytes)
        out.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&zip64_eocd_offset.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
    }

    // Standard EOCD (22 bytes)
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    if force_zip64 {
        out.extend_from_slice(&u16::MAX.to_le_bytes());
        out.extend_from_slice(&u16::MAX.to_le_bytes());
        out.extend_from_slice(&u32::MAX.to_le_bytes());
        out.extend_from_slice(&u32::MAX.to_le_bytes());
    } else {
        out.extend_from_slice(&(entry_count as u16).to_le_bytes());
        out.extend_from_slice(&(entry_count as u16).to_le_bytes());
        out.extend_from_slice(&(cd_size as u32).to_le_bytes());
        out.extend_from_slice(&(cd_offset as u32).to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn make_request(
    url: &str,
    save_directory: PathBuf,
    media: Option<DownloadRequestMedia>,
) -> DownloadRequest {
    DownloadRequest {
        source_url: url.to_owned(),
        save_directory,
        save_directory_explicit: true,
        file_name: Some("bundle.zip".to_owned()),
        headers: Vec::new(),
        cookie: None,
        referrer: None,
        source_page: None,
        certificate_policy: DownloadCertificatePolicy::Strict,
        route_override: Default::default(),
        connection_limit: Some(2),
        speed_limit_bytes_per_second: None,
        expected_total_bytes: None,
        scheduled_at_unix_ms: None,
        adaptive_segment_policy: None,
        media,
        category_id: None,
        category_name: None,
        duplicate_strategy: DownloadDuplicateStrategy::Reject,
    }
}

fn envelope(command: DownloadCommand) -> DownloadCommandEnvelope {
    DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: Uuid::new_v4(),
        origin: RequestOrigin::Ui,
        command,
    }
}

#[tokio::test]
async fn p1_remote_zip_preview_and_selective_extraction_uses_range_only_for_stored_deflate_and_zip64()
 {
    let readme_bytes = b"NxTools Remote ZIP Stored Entry\nLine 2\n".to_vec();
    let payload_bytes: Vec<u8> = (0..16_384).map(|i| ((i * 31 + 7) % 251) as u8).collect();
    let big_unused_bytes: Vec<u8> = (0..600_000).map(|i| ((i * 17 + 3) % 256) as u8).collect();

    let archive = build_zip_archive(
        &[
            ZipSpecEntry {
                name: "big-unused.bin",
                payload: &big_unused_bytes,
                method: 0,
                flags: 0,
                crc_override: None,
            },
            ZipSpecEntry {
                name: "docs/readme.txt",
                payload: &readme_bytes,
                method: 0,
                flags: 0,
                crc_override: None,
            },
            ZipSpecEntry {
                name: "nested/data/payload.bin",
                payload: &payload_bytes,
                method: 8,
                flags: 0,
                crc_override: None,
            },
            ZipSpecEntry {
                name: "../evil.txt",
                payload: b"escape",
                method: 0,
                flags: 0,
                crc_override: None,
            },
            ZipSpecEntry {
                name: "secret/locked.txt",
                payload: b"encrypted",
                method: 0,
                flags: 0x0001,
                crc_override: None,
            },
        ],
        false,
    );
    let archive_size = archive.len() as u64;
    let server = RangeTestServer::start(archive, true, "\"zip-v1\"", None);
    let dir = tempfile::tempdir().expect("tempdir");
    let engine = DownloadEngine::open_in_memory().expect("engine");
    let base_request = make_request(&server.url, dir.path().to_path_buf(), None);

    // 1. Standard Probe + RemoteZip tail-range preview
    let probe = match engine
        .handle_command(envelope(DownloadCommand::Probe {
            request: base_request.clone(),
        }))
        .outcome
    {
        DownloadCommandOutcome::Probe(probe) => probe,
        other => panic!("expected Probe outcome, got {other:?}"),
    };
    assert!(probe.supports_ranges);
    assert_eq!(probe.total_bytes, Some(archive_size));

    server.reset_bytes_sent();
    let preview = match engine
        .handle_command(envelope(DownloadCommand::ProbeRemoteZip {
            request: base_request.clone(),
            probe,
        }))
        .outcome
    {
        DownloadCommandOutcome::RemoteZipPreview(preview) => *preview,
        other => panic!("expected RemoteZipPreview outcome, got {other:?}"),
    };
    assert!(!preview.zip64);
    assert_eq!(preview.entries.len(), 5);
    assert!(
        server.bytes_sent() < archive_size / 4,
        "preview must fetch only tail range, fetched {} of {} bytes",
        server.bytes_sent(),
        archive_size
    );

    let readme_entry = preview
        .entries
        .iter()
        .find(|e| e.path == "docs/readme.txt")
        .expect("readme entry");
    assert!(readme_entry.supported);
    let payload_entry = preview
        .entries
        .iter()
        .find(|e| e.path == "nested/data/payload.bin")
        .expect("payload entry");
    assert!(payload_entry.supported);
    let evil_entry = preview
        .entries
        .iter()
        .find(|e| e.path == "../evil.txt")
        .expect("evil entry");
    assert!(!evil_entry.supported);
    let locked_entry = preview
        .entries
        .iter()
        .find(|e| e.path == "secret/locked.txt")
        .expect("locked entry");
    assert!(!locked_entry.supported);
    assert!(locked_entry.encrypted);

    // 2. Selective extraction of Stored + Deflate entries
    server.reset_bytes_sent();
    let selective_request = make_request(
        &server.url,
        dir.path().to_path_buf(),
        Some(DownloadRequestMedia::RemoteZip(RemoteZipDownloadRequest {
            entry_paths: vec![
                "docs/readme.txt".to_owned(),
                "nested/data/payload.bin".to_owned(),
            ],
        })),
    );
    let task_id = engine
        .submit(selective_request, RequestOrigin::Ui)
        .expect("submit selective zip task");
    let finished = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("wait for selective extraction");
    assert_eq!(finished.task.status(), DownloadStatus::Completed);
    assert_eq!(
        std::fs::read(dir.path().join("docs").join("readme.txt")).expect("read readme"),
        readme_bytes
    );
    assert_eq!(
        std::fs::read(dir.path().join("nested").join("data").join("payload.bin"))
            .expect("read payload"),
        payload_bytes
    );
    assert!(!dir.path().join("big-unused.bin").exists());
    assert!(
        server.bytes_sent() < archive_size / 2,
        "selective download must skip big-unused.bin, sent {} of {} bytes",
        server.bytes_sent(),
        archive_size
    );

    // 3. ZIP64 preview + extraction
    let zip64_payload = b"ZIP64 verified content!".repeat(128);
    let zip64_archive = build_zip_archive(
        &[
            ZipSpecEntry {
                name: "padding/unused.bin",
                payload: &big_unused_bytes,
                method: 0,
                flags: 0,
                crc_override: None,
            },
            ZipSpecEntry {
                name: "z64/hello.txt",
                payload: &zip64_payload,
                method: 8,
                flags: 0,
                crc_override: None,
            },
        ],
        true,
    );
    let z64_server = RangeTestServer::start(zip64_archive, true, "\"z64-v1\"", None);
    let z64_dir = tempfile::tempdir().expect("z64 tempdir");
    let z64_req = make_request(&z64_server.url, z64_dir.path().to_path_buf(), None);
    let z64_probe = match engine
        .handle_command(envelope(DownloadCommand::Probe {
            request: z64_req.clone(),
        }))
        .outcome
    {
        DownloadCommandOutcome::Probe(probe) => probe,
        other => panic!("expected z64 probe, got {other:?}"),
    };
    let z64_preview = match engine
        .handle_command(envelope(DownloadCommand::ProbeRemoteZip {
            request: z64_req,
            probe: z64_probe,
        }))
        .outcome
    {
        DownloadCommandOutcome::RemoteZipPreview(preview) => *preview,
        other => panic!("expected z64 preview, got {other:?}"),
    };
    assert!(z64_preview.zip64);
    assert_eq!(z64_preview.entries.len(), 2);

    let z64_task_id = engine
        .submit(
            make_request(
                &z64_server.url,
                z64_dir.path().to_path_buf(),
                Some(DownloadRequestMedia::RemoteZip(RemoteZipDownloadRequest {
                    entry_paths: vec!["z64/hello.txt".to_owned()],
                })),
            ),
            RequestOrigin::Ui,
        )
        .expect("submit zip64 task");
    let z64_done = engine
        .wait_for_terminal(z64_task_id, Duration::from_secs(10))
        .await
        .expect("wait z64 task");
    assert_eq!(z64_done.task.status(), DownloadStatus::Completed);
    assert_eq!(
        std::fs::read(z64_dir.path().join("z64").join("hello.txt")).expect("read z64 output"),
        zip64_payload
    );

    // 4. Ordinary .zip download (media = None) remains untouched
    let plain_dir = tempfile::tempdir().expect("plain tempdir");
    let plain_task_id = engine
        .submit(
            make_request(&server.url, plain_dir.path().to_path_buf(), None),
            RequestOrigin::Ui,
        )
        .expect("submit plain zip task");
    let plain_done = engine
        .wait_for_terminal(plain_task_id, Duration::from_secs(10))
        .await
        .expect("wait plain zip");
    assert_eq!(plain_done.task.status(), DownloadStatus::Completed);
    let full_zip_path = plain_dir.path().join("bundle.zip");
    assert_eq!(
        std::fs::metadata(&full_zip_path)
            .expect("plain zip metadata")
            .len(),
        archive_size
    );
    let _ = Cursor::new(std::fs::read(&full_zip_path).expect("read plain zip"));
}

#[tokio::test]
async fn p1_remote_zip_rejects_bad_crc_changed_etag_zip_slip_encrypted_and_non_range_without_pollution()
 {
    let engine = DownloadEngine::open_in_memory().expect("engine");

    // 1. Corrupt CRC-32 fails cleanly with zero output files or temp files
    let bad_crc_archive = build_zip_archive(
        &[ZipSpecEntry {
            name: "corrupt/file.txt",
            payload: b"hello world corrupted crc",
            method: 8,
            flags: 0,
            crc_override: Some(0xDEAD_BEEF),
        }],
        false,
    );
    let bad_crc_server = RangeTestServer::start(bad_crc_archive, true, "\"crc-v1\"", None);
    let bad_crc_dir = tempfile::tempdir().expect("crc tempdir");
    let task_id = engine
        .submit(
            make_request(
                &bad_crc_server.url,
                bad_crc_dir.path().to_path_buf(),
                Some(DownloadRequestMedia::RemoteZip(RemoteZipDownloadRequest {
                    entry_paths: vec!["corrupt/file.txt".to_owned()],
                })),
            ),
            RequestOrigin::Ui,
        )
        .expect("submit bad crc task");
    let failed = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("wait bad crc");
    assert_eq!(failed.task.status(), DownloadStatus::Failed);
    assert_eq!(
        failed.error.as_ref().map(|fault| fault.code),
        Some(DownloadFaultCode::Protocol)
    );
    assert!(!bad_crc_dir.path().join("corrupt").join("file.txt").exists());
    let leftovers: Vec<_> = std::fs::read_dir(bad_crc_dir.path().join("corrupt"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files must be cleaned on CRC failure"
    );

    // 2. Remote ETag changes mid-extraction -> If-Range mismatch returns 200 OK -> rejected cleanly
    let valid_archive = build_zip_archive(
        &[
            ZipSpecEntry {
                name: "docs/a.txt",
                payload: b"file a content",
                method: 0,
                flags: 0,
                crc_override: None,
            },
            ZipSpecEntry {
                name: "secret/locked.txt",
                payload: b"encrypted",
                method: 0,
                flags: 0x0001,
                crc_override: None,
            },
        ],
        false,
    );
    // Range request #1 = probe(0-0), #2 = tail EOCD/CD, #3 = LFH (mutated ETag triggers 200 OK)
    let mutating_server =
        RangeTestServer::start(valid_archive.clone(), true, "\"zip-v1\"", Some(2));
    let mut_dir = tempfile::tempdir().expect("mutating tempdir");
    let mut_task_id = engine
        .submit(
            make_request(
                &mutating_server.url,
                mut_dir.path().to_path_buf(),
                Some(DownloadRequestMedia::RemoteZip(RemoteZipDownloadRequest {
                    entry_paths: vec!["docs/a.txt".to_owned()],
                })),
            ),
            RequestOrigin::Ui,
        )
        .expect("submit mutating etag task");
    let mut_failed = engine
        .wait_for_terminal(mut_task_id, Duration::from_secs(10))
        .await
        .expect("wait mutating etag");
    assert_eq!(mut_failed.task.status(), DownloadStatus::Failed);
    assert_eq!(
        mut_failed.error.as_ref().map(|fault| fault.code),
        Some(DownloadFaultCode::Protocol)
    );
    assert!(!mut_dir.path().join("docs").join("a.txt").exists());

    // 3. Zip-Slip path traversal rejected at request validation boundary
    let zip_slip_dir = tempfile::tempdir().expect("zip slip tempdir");
    let zip_slip_submit = engine.handle_command(envelope(DownloadCommand::Submit {
        request: make_request(
            &bad_crc_server.url,
            zip_slip_dir.path().to_path_buf(),
            Some(DownloadRequestMedia::RemoteZip(RemoteZipDownloadRequest {
                entry_paths: vec!["../evil.txt".to_owned()],
            })),
        ),
        mode: DownloadSubmitMode::StartNow,
        idempotency_key: None,
    }));
    match zip_slip_submit.outcome {
        DownloadCommandOutcome::Rejected { fault } => {
            assert_eq!(fault.code, DownloadFaultCode::InvalidRequest);
        }
        other => panic!("expected Zip-Slip submission rejected, got {other:?}"),
    }

    // 4. Encrypted entry rejected cleanly without writing output
    let stable_server = RangeTestServer::start(valid_archive.clone(), true, "\"zip-v1\"", None);
    let enc_dir = tempfile::tempdir().expect("encrypted tempdir");
    let enc_task_id = engine
        .submit(
            make_request(
                &stable_server.url,
                enc_dir.path().to_path_buf(),
                Some(DownloadRequestMedia::RemoteZip(RemoteZipDownloadRequest {
                    entry_paths: vec!["secret/locked.txt".to_owned()],
                })),
            ),
            RequestOrigin::Ui,
        )
        .expect("submit encrypted task");
    let enc_failed = engine
        .wait_for_terminal(enc_task_id, Duration::from_secs(10))
        .await
        .expect("wait encrypted task");
    assert_eq!(enc_failed.task.status(), DownloadStatus::Failed);
    assert_eq!(
        enc_failed.error.as_ref().map(|fault| fault.code),
        Some(DownloadFaultCode::InvalidRequest)
    );
    assert!(!enc_dir.path().join("secret").join("locked.txt").exists());

    // 5. Non-Range server rejected on ProbeRemoteZip without transferring archive
    let no_range_server = RangeTestServer::start(valid_archive, false, "\"zip-v1\"", None);
    let no_range_dir = tempfile::tempdir().expect("no range tempdir");
    let no_range_req = make_request(
        &no_range_server.url,
        no_range_dir.path().to_path_buf(),
        None,
    );
    let no_range_probe = match engine
        .handle_command(envelope(DownloadCommand::Probe {
            request: no_range_req.clone(),
        }))
        .outcome
    {
        DownloadCommandOutcome::Probe(probe) => probe,
        other => panic!("expected probe, got {other:?}"),
    };
    assert!(!no_range_probe.supports_ranges);
    no_range_server.reset_bytes_sent();
    match engine
        .handle_command(envelope(DownloadCommand::ProbeRemoteZip {
            request: no_range_req,
            probe: no_range_probe,
        }))
        .outcome
    {
        DownloadCommandOutcome::Rejected { fault } => {
            assert_eq!(fault.code, DownloadFaultCode::InvalidRequest);
        }
        other => panic!("expected RangeUnsupported rejection, got {other:?}"),
    }
    assert_eq!(
        no_range_server.bytes_sent(),
        0,
        "non-Range ZIP preview must not issue any payload transfer"
    );
}
