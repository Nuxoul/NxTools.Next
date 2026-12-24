use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use flate2::Compression;
use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};
use nxtools_core::{NetworkProxyMode, NetworkSettings};
use nxtools_download::{
    DownloadDuplicateStrategy, DownloadProbe, DownloadRequest, DownloadSegment,
    DownloadSegmentState, DownloadSegmentTransferControl, DownloadSegmentTransferOutcome,
    DownloadSegmentTransferRequest, DownloadTaskId, DownloadTransferContext,
    DownloadTransferControl, DownloadTransferOutcome, HttpDownloadClient, HttpDownloadError,
    NetworkPolicy, ResourceValidator, SegmentedArtifact,
};

fn base_request(url: String, save_dir: &std::path::Path, file_name: &str) -> DownloadRequest {
    DownloadRequest {
        source_url: url,
        save_directory: save_dir.to_path_buf(),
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
        duplicate_strategy: DownloadDuplicateStrategy::UseDefault,
    }
}

struct RecordedRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
}

struct ScriptedServer {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ScriptedServer {
    fn start<F>(handler: F) -> Self
    where
        F: Fn(&RecordedRequest) -> (u16, &'static str, Vec<(String, String)>, Vec<u8>, bool)
            + Send
            + Sync
            + 'static,
    {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind scripted HTTP server");
        listener.set_nonblocking(true).expect("nonblocking");
        let address = listener.local_addr().expect("local addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));

        let reqs_ref = Arc::clone(&requests);
        let stop_ref = Arc::clone(&stop);
        let handler = Arc::new(handler);

        let worker = thread::spawn(move || {
            let mut conns = Vec::new();
            while !stop_ref.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let reqs_ref = Arc::clone(&reqs_ref);
                        let handler = Arc::clone(&handler);
                        conns.push(thread::spawn(move || {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
                            let mut buf = Vec::new();
                            let mut byte = [0_u8; 1];
                            while buf.len() < 16384 {
                                match stream.read(&mut byte) {
                                    Ok(0) | Err(_) => break,
                                    Ok(_) => {
                                        buf.push(byte[0]);
                                        if buf.ends_with(b"\r\n\r\n") {
                                            break;
                                        }
                                    }
                                }
                            }
                            if !buf.ends_with(b"\r\n\r\n") {
                                return;
                            }
                            let text = String::from_utf8_lossy(&buf);
                            let mut lines = text.split("\r\n");
                            let Some(req_line) = lines.next() else {
                                return;
                            };
                            let mut parts = req_line.split_whitespace();
                            let method = parts.next().unwrap_or("").to_owned();
                            let raw_target = parts.next().unwrap_or("/");
                            let path = raw_target
                                .strip_prefix("http://")
                                .and_then(|rest| rest.find('/').map(|i| &rest[i..]))
                                .unwrap_or(raw_target)
                                .to_owned();
                            let mut headers = BTreeMap::new();
                            for line in lines.take_while(|l| !l.is_empty()) {
                                if let Some((k, v)) = line.split_once(':') {
                                    headers
                                        .insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                                }
                            }
                            let req = RecordedRequest {
                                method,
                                path,
                                headers,
                            };
                            let (status, reason, resp_headers, body, raw_mode) = handler(&req);
                            reqs_ref.lock().expect("record").push(req);

                            if raw_mode {
                                let _ = stream.write_all(&body);
                                let _ = stream.flush();
                                return;
                            }

                            let mut head =
                                format!("HTTP/1.1 {status} {reason}\r\nConnection: close\r\n");
                            let has_len = resp_headers.iter().any(|(k, _)| {
                                k.eq_ignore_ascii_case("content-length")
                                    || k.eq_ignore_ascii_case("transfer-encoding")
                            });
                            for (k, v) in resp_headers {
                                head.push_str(&format!("{k}: {v}\r\n"));
                            }
                            if !has_len {
                                head.push_str(&format!("Content-Length: {}\r\n", body.len()));
                            }
                            head.push_str("\r\n");
                            let _ = stream.write_all(head.as_bytes());
                            if !body.is_empty() {
                                let _ = stream.write_all(&body);
                            }
                            let _ = stream.flush();
                        }));
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
            for handle in conns {
                let _ = handle.join();
            }
        });

        Self {
            address,
            requests,
            stop,
            worker: Some(worker),
        }
    }

    fn take_requests(&self) -> Vec<RecordedRequest> {
        std::mem::take(&mut *self.requests.lock().expect("lock"))
    }
}

impl Drop for ScriptedServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.address);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[tokio::test]
async fn r1_redirect_chain_scopes_cookies_per_host_and_isolates_operations() {
    let payload = b"R1_COOKIE_PAYLOAD_0123456789".to_vec();
    let payload_clone = payload.clone();
    let port_holder = Arc::new(Mutex::new(0_u16));
    let port_for_handler = Arc::clone(&port_holder);

    let server = ScriptedServer::start(move |req| {
        let port = *port_for_handler.lock().expect("port");
        let host_hdr = req.headers.get("host").cloned().unwrap_or_default();
        let cookie_hdr = req.headers.get("cookie").cloned().unwrap_or_default();
        match req.path.as_str() {
            "/hop1" => (
                302,
                "Found",
                vec![
                    ("Location".into(), "/hop2".into()),
                    ("Set-Cookie".into(), "hop1_sid=alpha; Path=/".into()),
                ],
                Vec::new(),
                false,
            ),
            "/hop2" => {
                assert!(
                    cookie_hdr.contains("hop1_sid=alpha"),
                    "hop2 on same host must receive hop1_sid, got {cookie_hdr:?}"
                );
                (
                    302,
                    "Found",
                    vec![
                        ("Location".into(), format!("http://localhost:{port}/cross")),
                        ("Set-Cookie".into(), "hop2_host=beta; Path=/".into()),
                    ],
                    Vec::new(),
                    false,
                )
            }
            "/cross" => {
                assert!(
                    host_hdr.starts_with("localhost:"),
                    "expected localhost host, got {host_hdr}"
                );
                assert!(
                    !cookie_hdr.contains("hop1_sid") && !cookie_hdr.contains("hop2_host"),
                    "host-only cookies from 127.0.0.1 must not leak to localhost: {cookie_hdr:?}"
                );
                (
                    302,
                    "Found",
                    vec![
                        ("Location".into(), format!("http://127.0.0.1:{port}/final")),
                        ("Set-Cookie".into(), "cross_tok=gamma; Path=/".into()),
                    ],
                    Vec::new(),
                    false,
                )
            }
            "/final" => {
                assert!(
                    cookie_hdr.contains("hop1_sid=alpha") && cookie_hdr.contains("hop2_host=beta"),
                    "return hop to 127.0.0.1 must carry both 127.0.0.1 cookies: {cookie_hdr:?}"
                );
                assert!(
                    !cookie_hdr.contains("cross_tok"),
                    "localhost cookie must not leak to 127.0.0.1: {cookie_hdr:?}"
                );
                (
                    200,
                    "OK",
                    vec![
                        ("Content-Length".into(), payload_clone.len().to_string()),
                        ("Accept-Ranges".into(), "none".into()),
                    ],
                    if req.method == "HEAD" {
                        Vec::new()
                    } else {
                        payload_clone.clone()
                    },
                    false,
                )
            }
            "/isolated" => {
                assert!(
                    cookie_hdr.is_empty(),
                    "separate operation must not inherit temporary cookies: {cookie_hdr:?}"
                );
                (
                    200,
                    "OK",
                    vec![("Content-Length".into(), payload_clone.len().to_string())],
                    if req.method == "HEAD" {
                        Vec::new()
                    } else {
                        payload_clone.clone()
                    },
                    false,
                )
            }
            other => (404, "Not Found", vec![], other.as_bytes().to_vec(), false),
        }
    });
    *port_holder.lock().expect("set port") = server.address.port();

    let dir = tempfile::tempdir().expect("tempdir");
    let client = HttpDownloadClient::new().expect("client");

    let req1 = base_request(
        format!("http://127.0.0.1:{}/hop1", server.address.port()),
        dir.path(),
        "cookie-redirect.bin",
    );
    let probe = client.probe(&req1).await.expect("probe redirect chain");
    assert_eq!(
        probe.final_url,
        format!("http://127.0.0.1:{}/final", server.address.port())
    );
    let outcome = client
        .download(
            &req1,
            &probe,
            DownloadTaskId::new(),
            &DownloadTransferControl::new(),
            |_| {},
        )
        .await
        .expect("download redirect chain");
    let DownloadTransferOutcome::Completed {
        final_path,
        downloaded_bytes,
    } = outcome
    else {
        panic!("expected completion");
    };
    assert_eq!(downloaded_bytes, payload.len() as u64);
    assert_eq!(std::fs::read(&final_path).expect("read"), payload);

    // Separate operation must have an isolated cookie jar.
    let req2 = base_request(
        format!("http://127.0.0.1:{}/isolated", server.address.port()),
        dir.path(),
        "isolated.bin",
    );
    let probe2 = client.probe(&req2).await.expect("probe isolated");
    let outcome2 = client
        .download(
            &req2,
            &probe2,
            DownloadTaskId::new(),
            &DownloadTransferControl::new(),
            |_| {},
        )
        .await
        .expect("download isolated");
    assert!(matches!(
        outcome2,
        DownloadTransferOutcome::Completed { .. }
    ));
    assert!(!server.take_requests().is_empty());
}

#[tokio::test]
async fn r1_redirect_limit_above_20_is_rejected() {
    let server = ScriptedServer::start(|req| {
        let idx: usize = req.path.trim_start_matches("/r/").parse().unwrap_or(0);
        (
            302,
            "Found",
            vec![("Location".into(), format!("/r/{}", idx + 1))],
            Vec::new(),
            false,
        )
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let client = HttpDownloadClient::new().expect("client");
    let req = base_request(
        format!("http://127.0.0.1:{}/r/0", server.address.port()),
        dir.path(),
        "too-many.bin",
    );
    let err = client
        .probe(&req)
        .await
        .expect_err("21+ redirects must fail");
    assert!(
        matches!(err, HttpDownloadError::RedirectLimitExceeded),
        "expected RedirectLimitExceeded, got {err:?}"
    );
}

#[tokio::test]
async fn r2_validator_drift_continues_when_overlap_matches_and_fails_when_overlap_differs() {
    let total_bytes: usize = 65_536;
    let payload: Vec<u8> = (0..total_bytes)
        .map(|i| ((i * 13 + 7) % 251) as u8)
        .collect();

    for (mode, expect_success) in [
        ("drifted_etag_206", true),
        ("if_range_200_fallback", true),
        ("mismatched_overlap_bytes", false),
    ] {
        let server_payload = payload.clone();
        let server = ScriptedServer::start(move |req| {
            let range = req.headers.get("range").and_then(|v| {
                let (s, e) = v.strip_prefix("bytes=")?.split_once('-')?;
                Some((s.parse::<usize>().ok()?, e.parse::<usize>().ok()?))
            });
            let if_range = req.headers.get("if-range").cloned();
            if mode == "if_range_200_fallback" && if_range.as_deref() == Some("\"v1\"") {
                return (
                    200,
                    "OK",
                    vec![
                        ("ETag".into(), "\"v2\"".into()),
                        ("Content-Length".into(), server_payload.len().to_string()),
                    ],
                    server_payload.clone(),
                    false,
                );
            }
            if let Some((start, end)) = range {
                let slice = server_payload[start..=end].to_vec();
                return (
                    206,
                    "Partial Content",
                    vec![
                        ("ETag".into(), "\"v2\"".into()),
                        (
                            "Content-Range".into(),
                            format!("bytes {start}-{end}/{total_bytes}"),
                        ),
                        ("Content-Length".into(), slice.len().to_string()),
                    ],
                    slice,
                    false,
                );
            }
            (200, "OK", vec![], server_payload.clone(), false)
        });

        let dir = tempfile::tempdir().expect("tempdir");
        let part_path = dir.path().join(".r2.part");
        let artifact = SegmentedArtifact::create(&part_path, total_bytes as u64)
            .await
            .expect("create artifact");

        // Write 8192 bytes for segment 0 as durable prefix.
        let mut disk_prefix = payload[..8192].to_vec();
        if !expect_success {
            // Alter a byte inside the 4096-byte overlap window [4096..8192).
            disk_prefix[5000] ^= 0xFF;
        }
        let seg_seed = DownloadSegment::new(
            0,
            0,
            total_bytes as u64 - 1,
            0,
            DownloadSegmentState::Active,
        )
        .expect("seed segment");
        let mut writer = artifact.open_segment(&seg_seed).await.expect("open writer");
        writer.write_all(&disk_prefix).await.expect("write prefix");
        writer.sync().await.expect("sync prefix");
        drop(writer);

        let request = base_request(
            format!("http://127.0.0.1:{}/file", server.address.port()),
            dir.path(),
            "r2.bin",
        );
        let probe = DownloadProbe {
            final_url: request.source_url.clone(),
            file_name: Some("r2.bin".into()),
            total_bytes: Some(total_bytes as u64),
            supports_ranges: true,
            content_type: Some("application/octet-stream".into()),
            validator: ResourceValidator {
                etag: Some("\"v1\"".into()),
                last_modified: None,
            },
            media: None,
            resolution: None,
            server_observation: None,
        };
        let resumed_segment = DownloadSegment::new(
            0,
            0,
            total_bytes as u64 - 1,
            8192,
            DownloadSegmentState::Active,
        )
        .expect("resumed segment");

        let client = HttpDownloadClient::new().expect("client");
        let result = client
            .download_segment(
                DownloadSegmentTransferRequest::new(
                    DownloadTransferContext::new(DownloadTaskId::new(), uuid::Uuid::new_v4()),
                    &request,
                    &probe,
                    &resumed_segment,
                    &artifact,
                    &DownloadSegmentTransferControl::new(DownloadTransferControl::new()),
                )
                .with_resume_validator(),
                |_| {},
            )
            .await;

        if expect_success {
            let outcome = result.expect("drifted validator with matching overlap must succeed");
            assert_eq!(
                outcome,
                DownloadSegmentTransferOutcome::Completed {
                    downloaded_bytes: total_bytes as u64
                }
            );
            assert_eq!(std::fs::read(&part_path).expect("read artifact"), payload);
        } else {
            let err = result.expect_err("mismatched overlap must fail");
            assert!(
                matches!(err, HttpDownloadError::ResourceValidatorMismatch { .. }),
                "expected ResourceValidatorMismatch, got {err:?}"
            );
        }
    }
}

fn encode_zstd(input: &[u8]) -> Vec<u8> {
    let mut cctx = zstd_safe::CCtx::create();
    let bound = zstd_safe::compress_bound(input.len());
    let mut out = vec![0_u8; bound];
    let written = cctx.compress(&mut out, input, 3).expect("zstd compress");
    out.truncate(written);
    out
}

#[tokio::test]
async fn r3_transparently_decodes_gzip_deflate_brotli_and_zstd() {
    let raw_payload: Vec<u8> = (0..(128 * 1024))
        .map(|i| {
            // Keep first bytes non-'<' so ContentGuard treats as binary.
            let b = ((i * 19 + 11) % 251) as u8;
            if i == 0 && b == b'<' { b'X' } else { b }
        })
        .collect();

    let gz_bytes = {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw_payload)
            .expect("write compressed fixture");
        enc.finish().expect("finish compressed fixture")
    };
    let zlib_deflate_bytes = {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw_payload)
            .expect("write compressed fixture");
        enc.finish().expect("finish compressed fixture")
    };
    let raw_deflate_bytes = {
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw_payload)
            .expect("write compressed fixture");
        enc.finish().expect("finish compressed fixture")
    };
    let br_bytes = {
        let mut out = Vec::new();
        let mut enc = brotli::CompressorWriter::new(&mut out, 4096, 4, 22);
        enc.write_all(&raw_payload)
            .expect("write compressed fixture");
        drop(enc);
        out
    };
    let zstd_bytes = encode_zstd(&raw_payload);

    for (label, enc_header, wire_bytes) in [
        ("gzip", "gzip", gz_bytes),
        ("deflate_zlib", "deflate", zlib_deflate_bytes),
        ("deflate_raw", "deflate", raw_deflate_bytes),
        ("br", "br", br_bytes),
        ("zstd", "zstd", zstd_bytes),
    ] {
        let wire = wire_bytes.clone();
        let server = ScriptedServer::start(move |req| {
            let body = if req.method == "HEAD" {
                Vec::new()
            } else {
                wire.clone()
            };
            (
                200,
                "OK",
                vec![
                    ("Content-Encoding".into(), enc_header.into()),
                    ("Accept-Ranges".into(), "bytes".into()),
                    ("Content-Length".into(), wire.len().to_string()),
                    ("Content-Type".into(), "application/octet-stream".into()),
                ],
                body,
                false,
            )
        });

        let dir = tempfile::tempdir().expect("tempdir");
        let client = HttpDownloadClient::new().expect("client");
        let req = base_request(
            format!("http://127.0.0.1:{}/archive.bin", server.address.port()),
            dir.path(),
            &format!("decoded-{label}.bin"),
        );
        let probe = client.probe(&req).await.expect("probe compressed");
        assert!(
            !probe.supports_ranges,
            "{label}: probe must disable ranges on Content-Encoding"
        );
        assert_eq!(
            probe.total_bytes, None,
            "{label}: probe must clear total_bytes on Content-Encoding"
        );

        let mut progress_totals = Vec::new();
        let outcome = client
            .download(
                &req,
                &probe,
                DownloadTaskId::new(),
                &DownloadTransferControl::new(),
                |p| progress_totals.push(p.total_bytes),
            )
            .await
            .unwrap_or_else(|e| panic!("{label} download failed: {e:?}"));

        let DownloadTransferOutcome::Completed {
            final_path,
            downloaded_bytes,
        } = outcome
        else {
            panic!("{label}: expected Completed");
        };
        assert_eq!(downloaded_bytes, raw_payload.len() as u64, "{label}");
        assert_eq!(
            std::fs::read(&final_path).expect("read decoded"),
            raw_payload,
            "{label}: decoded bytes mismatch"
        );
        assert!(
            progress_totals.iter().all(|t| t.is_none()),
            "{label}: compressed progress total_bytes must stay None"
        );
    }
}

#[tokio::test]
async fn r3_compressed_html_is_rejected_and_truncated_compressed_stream_returns_short_body() {
    let html_gz = {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(b"<!doctype html><html><body>Login</body></html>")
            .expect("write compressed fixture");
        enc.finish().expect("finish compressed fixture")
    };
    let html_server = ScriptedServer::start(move |req| {
        (
            200,
            "OK",
            vec![
                ("Content-Encoding".into(), "gzip".into()),
                ("Content-Type".into(), "application/octet-stream".into()),
                ("Content-Length".into(), html_gz.len().to_string()),
            ],
            if req.method == "HEAD" {
                Vec::new()
            } else {
                html_gz.clone()
            },
            false,
        )
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let client = HttpDownloadClient::new().expect("client");
    let req = base_request(
        format!("http://127.0.0.1:{}/pkg.zip", html_server.address.port()),
        dir.path(),
        "pkg.zip",
    );
    let probe = client.probe(&req).await.expect("probe");
    let err = client
        .download(
            &req,
            &probe,
            DownloadTaskId::new(),
            &DownloadTransferControl::new(),
            |_| {},
        )
        .await
        .expect_err("compressed HTML must be rejected");
    assert!(
        matches!(err, HttpDownloadError::UnexpectedWebPage),
        "expected UnexpectedWebPage, got {err:?}"
    );
    assert!(!dir.path().join("pkg.zip").exists());

    // Truncated compressed stream with matching wire Content-Length must fail with ShortBody.
    let valid_gz = {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(b"truncated compressed body test payload 0123456789")
            .expect("write compressed fixture");
        enc.finish().expect("finish compressed fixture")
    };
    let truncated_gz = valid_gz[..valid_gz.len() - 6].to_vec();
    let trunc_server = ScriptedServer::start(move |req| {
        (
            200,
            "OK",
            vec![
                ("Content-Encoding".into(), "gzip".into()),
                ("Content-Type".into(), "application/octet-stream".into()),
                ("Content-Length".into(), truncated_gz.len().to_string()),
            ],
            if req.method == "HEAD" {
                Vec::new()
            } else {
                truncated_gz.clone()
            },
            false,
        )
    });
    let req_trunc = base_request(
        format!("http://127.0.0.1:{}/trunc.bin", trunc_server.address.port()),
        dir.path(),
        "trunc.bin",
    );
    let probe_trunc = client.probe(&req_trunc).await.expect("probe trunc");
    let err_trunc = client
        .download(
            &req_trunc,
            &probe_trunc,
            DownloadTaskId::new(),
            &DownloadTransferControl::new(),
            |_| {},
        )
        .await
        .expect_err("truncated compressed stream must fail");
    assert!(
        matches!(err_trunc, HttpDownloadError::ShortBody),
        "expected ShortBody, got {err_trunc:?}"
    );
    assert!(!dir.path().join("trunc.bin").exists());
}

#[tokio::test]
async fn r3_partial_content_with_non_identity_content_encoding_is_rejected() {
    let gz = {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(b"0123456789abcdef")
            .expect("write compressed fixture");
        enc.finish().expect("finish compressed fixture")
    };
    let server = ScriptedServer::start(move |_| {
        (
            206,
            "Partial Content",
            vec![
                ("Content-Encoding".into(), "gzip".into()),
                ("Content-Range".into(), "bytes 0-15/16".into()),
                ("Content-Length".into(), gz.len().to_string()),
            ],
            gz.clone(),
            false,
        )
    });
    let dir = tempfile::tempdir().expect("tempdir");
    let artifact = SegmentedArtifact::create(dir.path().join(".r3.part"), 16)
        .await
        .expect("artifact");
    let segment = DownloadSegment::new(0, 0, 15, 0, DownloadSegmentState::Active).expect("seg");
    let req = base_request(
        format!("http://127.0.0.1:{}/file", server.address.port()),
        dir.path(),
        "r3.bin",
    );
    let probe = DownloadProbe {
        final_url: req.source_url.clone(),
        file_name: Some("r3.bin".into()),
        total_bytes: Some(16),
        supports_ranges: true,
        content_type: Some("application/octet-stream".into()),
        validator: ResourceValidator::default(),
        media: None,
        resolution: None,
        server_observation: None,
    };
    let err = HttpDownloadClient::new()
        .expect("client")
        .download_segment(
            DownloadSegmentTransferRequest::new(
                DownloadTransferContext::new(DownloadTaskId::new(), uuid::Uuid::new_v4()),
                &req,
                &probe,
                &segment,
                &artifact,
                &DownloadSegmentTransferControl::new(DownloadTransferControl::new()),
            ),
            |_| {},
        )
        .await
        .expect_err("206 with Content-Encoding must be rejected");
    assert!(
        matches!(err, HttpDownloadError::UnsupportedContentEncoding(_)),
        "expected UnsupportedContentEncoding, got {err:?}"
    );
}

fn bind_dual_stack_same_port() -> Option<(TcpListener, TcpListener, u16)> {
    for _ in 0..32 {
        let Ok(v6) = TcpListener::bind("[::1]:0") else {
            return None;
        };
        let port = v6.local_addr().ok()?.port();
        if let Ok(v4) = TcpListener::bind(("127.0.0.1", port)) {
            let _ = v6.set_nonblocking(true);
            let _ = v4.set_nonblocking(true);
            return Some((v6, v4, port));
        }
    }
    None
}

#[tokio::test]
async fn r4_direct_403_and_401_fallback_to_opposite_ip_family_and_proxy_never_bypasses() {
    for refuse_status in [403_u16, 401_u16] {
        let Some((v6_listener, v4_listener, port)) = bind_dual_stack_same_port() else {
            // Environment lacks IPv6 loopback; skip gracefully.
            return;
        };
        let payload = b"DUAL_STACK_OK_PAYLOAD".to_vec();
        let stop = Arc::new(AtomicBool::new(false));
        let first_was_v6 = Arc::new(Mutex::new(None::<bool>));
        let fallback_hits = Arc::new(AtomicUsize::new(0));

        let mut threads = Vec::new();
        for (is_v6, listener) in [(true, v6_listener), (false, v4_listener)] {
            let stop_ref = Arc::clone(&stop);
            let first_ref = Arc::clone(&first_was_v6);
            let hits_ref = Arc::clone(&fallback_hits);
            let body = payload.clone();
            threads.push(thread::spawn(move || {
                while !stop_ref.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                            let mut buf = Vec::new();
                            let mut b = [0_u8; 1];
                            while buf.len() < 8192 {
                                match stream.read(&mut b) {
                                    Ok(0) | Err(_) => break,
                                    Ok(_) => {
                                        buf.push(b[0]);
                                        if buf.ends_with(b"\r\n\r\n") {
                                            break;
                                        }
                                    }
                                }
                            }
                            let text = String::from_utf8_lossy(&buf);
                            let head = text.starts_with("HEAD ");
                            let refuse = {
                                let mut guard = first_ref.lock().expect("first lock");
                                let chosen = *guard.get_or_insert(is_v6);
                                chosen == is_v6
                            };
                            if refuse {
                                let reason = if refuse_status == 403 {
                                    "Forbidden"
                                } else {
                                    "Unauthorized"
                                };
                                let resp = format!(
                                    "HTTP/1.1 {refuse_status} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                );
                                let _ = stream.write_all(resp.as_bytes());
                            } else {
                                hits_ref.fetch_add(1, Ordering::AcqRel);
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                );
                                let _ = stream.write_all(resp.as_bytes());
                                if !head {
                                    let _ = stream.write_all(&body);
                                }
                            }
                            let _ = stream.flush();
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => break,
                    }
                }
            }));
        }

        let mut settings = NetworkSettings::default();
        settings.proxy.mode = NetworkProxyMode::Direct;
        let policy = NetworkPolicy::new(settings).expect("direct policy");
        let client = HttpDownloadClient::with_stall_timeout_and_network(
            Duration::from_secs(5),
            &policy.snapshot().expect("snapshot"),
        )
        .expect("client");

        let dir = tempfile::tempdir().expect("tempdir");
        let req = base_request(
            format!("http://localhost:{port}/dual.bin"),
            dir.path(),
            "dual.bin",
        );
        let probe = client
            .probe(&req)
            .await
            .expect("probe must succeed via opposite family");
        let outcome = client
            .download(
                &req,
                &probe,
                DownloadTaskId::new(),
                &DownloadTransferControl::new(),
                |_| {},
            )
            .await
            .expect("download must succeed via opposite family");
        let DownloadTransferOutcome::Completed { final_path, .. } = outcome else {
            panic!("expected Completed");
        };
        assert_eq!(std::fs::read(&final_path).expect("read"), payload);
        assert!(fallback_hits.load(Ordering::Acquire) > 0);

        stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(("::1", port));
        let _ = TcpStream::connect(("127.0.0.1", port));
        for t in threads {
            let _ = t.join();
        }
    }

    // Proxy route must never bypass proxy or switch IP families on 403.
    let proxy_server = ScriptedServer::start(|_| {
        (
            403,
            "Forbidden",
            vec![("Content-Length".into(), "0".into())],
            Vec::new(),
            false,
        )
    });
    let mut proxy_settings = NetworkSettings::default();
    proxy_settings.proxy.mode = NetworkProxyMode::ManualHttp;
    proxy_settings.proxy.host = "127.0.0.1".into();
    proxy_settings.proxy.port = proxy_server.address.port();
    let proxy_policy = NetworkPolicy::new(proxy_settings).expect("proxy policy");
    let proxy_client = HttpDownloadClient::with_stall_timeout_and_network(
        Duration::from_secs(3),
        &proxy_policy.snapshot().expect("snapshot"),
    )
    .expect("proxy client");
    let dir = tempfile::tempdir().expect("tempdir");
    let proxy_req = base_request(
        "http://localhost:9/never-direct.bin".into(),
        dir.path(),
        "blocked.bin",
    );
    let err = proxy_client
        .probe(&proxy_req)
        .await
        .expect_err("proxied 403 must stay 403 without direct fallback");
    assert!(matches!(err, HttpDownloadError::Status(403)));
}

#[tokio::test]
async fn r1_cookie_jar_subdomain_max_age_zero_secure_and_20_hop_boundary() {
    let payload = b"R1_BOUNDARY_OK_0123456789".to_vec();
    let payload_clone = payload.clone();

    // Test 1: Subdomain matching (a.example.com -> b.example.com -> notexample.com -> b.example.com),
    // Max-Age=0 deletion, and Secure cookie blocked over HTTP, routed via ManualHttp proxy to ScriptedServer.
    let server = ScriptedServer::start(move |req| {
        let host = req
            .headers
            .get("host")
            .map(String::as_str)
            .unwrap_or_default();
        let cookie = req
            .headers
            .get("cookie")
            .map(String::as_str)
            .unwrap_or_default();
        match (host, req.path.as_str()) {
            ("a.example.com", "/start") => (
                302,
                "Found",
                vec![
                    ("Location".into(), "http://b.example.com/step2".into()),
                    (
                        "Set-Cookie".into(),
                        "sub=shared; Domain=.example.com; Path=/".into(),
                    ),
                    ("Set-Cookie".into(), "host_only=secret_a; Path=/".into()),
                    (
                        "Set-Cookie".into(),
                        "sec=https_only; Domain=.example.com; Path=/; Secure".into(),
                    ),
                    (
                        "Set-Cookie".into(),
                        "gone=alive; Domain=.example.com; Path=/".into(),
                    ),
                    ("Set-Cookie".into(), "tld_bad=1; Domain=.com; Path=/".into()),
                ],
                Vec::new(),
                false,
            ),
            ("b.example.com", "/step2") => {
                assert!(
                    cookie.contains("sub=shared"),
                    "subdomain cookie must match b.example.com: {cookie:?}"
                );
                assert!(
                    cookie.contains("gone=alive"),
                    "active domain cookie must be sent before Max-Age=0: {cookie:?}"
                );
                assert!(
                    !cookie.contains("host_only"),
                    "host-only cookie from a.example.com must not leak to b.example.com: {cookie:?}"
                );
                assert!(
                    !cookie.contains("sec="),
                    "Secure cookie must not be sent over plain HTTP: {cookie:?}"
                );
                assert!(
                    !cookie.contains("tld_bad"),
                    "single-label TLD cookie must be rejected: {cookie:?}"
                );
                (
                    302,
                    "Found",
                    vec![
                        ("Location".into(), "http://notexample.com/step3".into()),
                        (
                            "Set-Cookie".into(),
                            "gone=dead; Domain=.example.com; Path=/; Max-Age=0".into(),
                        ),
                    ],
                    Vec::new(),
                    false,
                )
            }
            ("notexample.com", "/step3") => {
                assert!(
                    cookie.is_empty(),
                    "suffix without dot boundary (notexample.com vs example.com) must not receive cookies: {cookie:?}"
                );
                (
                    302,
                    "Found",
                    vec![("Location".into(), "http://b.example.com/final".into())],
                    Vec::new(),
                    false,
                )
            }
            ("b.example.com", "/final") => {
                assert!(
                    cookie.contains("sub=shared"),
                    "sub=shared must still be present on b.example.com: {cookie:?}"
                );
                assert!(
                    !cookie.contains("gone="),
                    "Max-Age=0 must delete gone cookie from jar: {cookie:?}"
                );
                (
                    200,
                    "OK",
                    vec![
                        ("Content-Length".into(), payload_clone.len().to_string()),
                        ("Accept-Ranges".into(), "none".into()),
                    ],
                    if req.method == "HEAD" {
                        Vec::new()
                    } else {
                        payload_clone.clone()
                    },
                    false,
                )
            }
            _ => (404, "Not Found", vec![], Vec::new(), false),
        }
    });

    let mut proxy_settings = NetworkSettings::default();
    proxy_settings.proxy.mode = NetworkProxyMode::ManualHttp;
    proxy_settings.proxy.host = "127.0.0.1".into();
    proxy_settings.proxy.port = server.address.port();
    let proxy_policy = NetworkPolicy::new(proxy_settings).expect("proxy policy");
    let client = HttpDownloadClient::with_stall_timeout_and_network(
        Duration::from_secs(3),
        &proxy_policy.snapshot().expect("snapshot"),
    )
    .expect("proxy client");

    let dir = tempfile::tempdir().expect("tempdir");
    let req = base_request(
        "http://a.example.com/start".into(),
        dir.path(),
        "subdomain.bin",
    );
    let probe = client.probe(&req).await.expect("probe subdomain chain");
    assert_eq!(probe.final_url, "http://b.example.com/final");
    let outcome = client
        .download(
            &req,
            &probe,
            DownloadTaskId::new(),
            &DownloadTransferControl::new(),
            |_| {},
        )
        .await
        .expect("download subdomain chain");
    let DownloadTransferOutcome::Completed { final_path, .. } = outcome else {
        panic!("expected Completed");
    };
    assert_eq!(std::fs::read(final_path).expect("read"), payload);

    // Test 2: Exactly 20 redirects succeeds (21st hop fails in existing test).
    let hops_payload = b"TWENTY_HOPS_OK".to_vec();
    let hops_clone = hops_payload.clone();
    let hops_server = ScriptedServer::start(move |req| {
        let idx: usize = req.path.trim_start_matches("/h/").parse().unwrap_or(0);
        if idx < 20 {
            (
                302,
                "Found",
                vec![("Location".into(), format!("/h/{}", idx + 1))],
                Vec::new(),
                false,
            )
        } else {
            (
                200,
                "OK",
                vec![("Content-Length".into(), hops_clone.len().to_string())],
                if req.method == "HEAD" {
                    Vec::new()
                } else {
                    hops_clone.clone()
                },
                false,
            )
        }
    });
    let direct_client = HttpDownloadClient::new().expect("direct client");
    let hops_req = base_request(
        format!("http://127.0.0.1:{}/h/0", hops_server.address.port()),
        dir.path(),
        "20hops.bin",
    );
    let hops_probe = direct_client
        .probe(&hops_req)
        .await
        .expect("exactly 20 redirects must succeed");
    assert_eq!(
        hops_probe.final_url,
        format!("http://127.0.0.1:{}/h/20", hops_server.address.port())
    );
}

#[tokio::test]
async fn r3_truncated_deflate_br_zstd_high_expansion_and_stacked_encodings() {
    // 1. Truncated deflate (zlib), deflate (raw), brotli, and zstd over real HTTP must fail with ShortBody.
    let sample =
        b"R3_TRUNCATED_FRAME_CHECK_0123456789_repeated_for_compression_efficiency_0123456789";
    let zlib_bytes = {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(sample).expect("write compressed fixture");
        enc.finish().expect("finish compressed fixture")
    };
    let raw_deflate_bytes = {
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(sample).expect("write compressed fixture");
        enc.finish().expect("finish compressed fixture")
    };
    let br_bytes = {
        let mut out = Vec::new();
        let mut enc = brotli::CompressorWriter::new(&mut out, 4096, 4, 22);
        enc.write_all(sample).expect("write compressed fixture");
        drop(enc);
        out
    };
    let zstd_bytes = encode_zstd(sample);

    let client = HttpDownloadClient::new().expect("client");
    let dir = tempfile::tempdir().expect("tempdir");

    for (label, enc_hdr, full_wire, cut_tail) in [
        ("deflate_zlib", "deflate", zlib_bytes, 4usize),
        ("deflate_raw", "deflate", raw_deflate_bytes, 3usize),
        ("br", "br", br_bytes, 2usize),
        ("zstd", "zstd", zstd_bytes, 3usize),
    ] {
        let truncated = full_wire[..full_wire.len() - cut_tail].to_vec();
        let server = ScriptedServer::start(move |req| {
            let body = if req.method == "HEAD" {
                Vec::new()
            } else {
                truncated.clone()
            };
            (
                200,
                "OK",
                vec![
                    ("Content-Encoding".into(), enc_hdr.into()),
                    ("Content-Type".into(), "application/octet-stream".into()),
                    ("Content-Length".into(), body.len().to_string()),
                ],
                body,
                false,
            )
        });
        let req = base_request(
            format!(
                "http://127.0.0.1:{}/trunc-{label}.bin",
                server.address.port()
            ),
            dir.path(),
            &format!("trunc-{label}.bin"),
        );
        let probe = client.probe(&req).await.expect("probe");
        let err = client
            .download(
                &req,
                &probe,
                DownloadTaskId::new(),
                &DownloadTransferControl::new(),
                |_| {},
            )
            .await
            .expect_err("truncated compressed stream must fail");
        assert!(
            matches!(err, HttpDownloadError::ShortBody),
            "{label}: expected ShortBody, got {err:?}"
        );
        assert!(!dir.path().join(format!("trunc-{label}.bin")).exists());
    }

    // 2. High expansion (> 64 KiB scratch per single compressed wire payload) + stacked encodings (`gzip, br`).
    let large_plain = vec![b'Z'; 256 * 1024];
    let inner_gz = {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&large_plain)
            .expect("write compressed fixture");
        enc.finish().expect("finish compressed fixture")
    };
    let stacked_wire = {
        let mut out = Vec::new();
        let mut enc = brotli::CompressorWriter::new(&mut out, 4096, 4, 22);
        enc.write_all(&inner_gz).expect("write compressed fixture");
        drop(enc);
        out
    };
    assert!(stacked_wire.len() < 4096, "fixture should expand >64x");
    let stacked_server = ScriptedServer::start(move |req| {
        let body = if req.method == "HEAD" {
            Vec::new()
        } else {
            stacked_wire.clone()
        };
        (
            200,
            "OK",
            vec![
                ("Content-Encoding".into(), "gzip, br".into()),
                ("Content-Type".into(), "application/octet-stream".into()),
                ("Content-Length".into(), body.len().to_string()),
            ],
            body,
            false,
        )
    });
    let stacked_req = base_request(
        format!(
            "http://127.0.0.1:{}/stacked.bin",
            stacked_server.address.port()
        ),
        dir.path(),
        "stacked.bin",
    );
    let stacked_probe = client.probe(&stacked_req).await.expect("probe stacked");
    let stacked_outcome = client
        .download(
            &stacked_req,
            &stacked_probe,
            DownloadTaskId::new(),
            &DownloadTransferControl::new(),
            |_| {},
        )
        .await
        .expect("stacked gzip,br must decode completely");
    let DownloadTransferOutcome::Completed {
        final_path,
        downloaded_bytes,
    } = stacked_outcome
    else {
        panic!("expected Completed");
    };
    assert_eq!(downloaded_bytes, large_plain.len() as u64);
    assert_eq!(std::fs::read(final_path).expect("read"), large_plain);

    // 3. Compressed tiny JSON error wrapped with Content-Encoding: gzip + Content-Type: text/plain -> UnexpectedWebPage.
    let json_gz = {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(br#"{"code":403,"message":"forbidden"}"#)
            .expect("write compressed fixture");
        enc.finish().expect("finish compressed fixture")
    };
    let json_server = ScriptedServer::start(move |req| {
        let body = if req.method == "HEAD" {
            Vec::new()
        } else {
            json_gz.clone()
        };
        (
            200,
            "OK",
            vec![
                ("Content-Encoding".into(), "gzip".into()),
                ("Content-Type".into(), "text/plain".into()),
                ("Content-Length".into(), body.len().to_string()),
            ],
            body,
            false,
        )
    });
    let json_req = base_request(
        format!("http://127.0.0.1:{}/pkg.zip", json_server.address.port()),
        dir.path(),
        "pkg.zip",
    );
    let json_probe = client.probe(&json_req).await.expect("probe");
    let json_err = client
        .download(
            &json_req,
            &json_probe,
            DownloadTaskId::new(),
            &DownloadTransferControl::new(),
            |_| {},
        )
        .await
        .expect_err("compressed tiny JSON error must be rejected");
    assert!(
        matches!(json_err, HttpDownloadError::UnexpectedWebPage),
        "expected UnexpectedWebPage, got {json_err:?}"
    );
}

#[tokio::test]
async fn r4_ip_literals_never_trigger_opposite_family_fallback() {
    let Some((v6_listener, v4_listener, port)) = bind_dual_stack_same_port() else {
        return;
    };
    let stop = Arc::new(AtomicBool::new(false));
    let v4_hits = Arc::new(AtomicUsize::new(0));
    let v6_hits = Arc::new(AtomicUsize::new(0));

    let stop_v6 = Arc::clone(&stop);
    let v6_hits_ref = Arc::clone(&v6_hits);
    let v6_thread = thread::spawn(move || {
        while !stop_v6.load(Ordering::Acquire) {
            match v6_listener.accept() {
                Ok((mut stream, _)) => {
                    v6_hits_ref.fetch_add(1, Ordering::AcqRel);
                    let mut buf = [0_u8; 1024];
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK",
                    );
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
    });

    let stop_v4 = Arc::clone(&stop);
    let v4_hits_ref = Arc::clone(&v4_hits);
    let v4_thread = thread::spawn(move || {
        while !stop_v4.load(Ordering::Acquire) {
            match v4_listener.accept() {
                Ok((mut stream, _)) => {
                    v4_hits_ref.fetch_add(1, Ordering::AcqRel);
                    let mut buf = [0_u8; 1024];
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(
                        b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
    });

    let mut settings = NetworkSettings::default();
    settings.proxy.mode = NetworkProxyMode::Direct;
    let policy = NetworkPolicy::new(settings).expect("direct policy");
    let client = HttpDownloadClient::with_stall_timeout_and_network(
        Duration::from_secs(3),
        &policy.snapshot().expect("snapshot"),
    )
    .expect("client");
    let dir = tempfile::tempdir().expect("dir");
    let req = base_request(
        format!("http://127.0.0.1:{port}/literal.bin"),
        dir.path(),
        "literal.bin",
    );
    let err = client
        .probe(&req)
        .await
        .expect_err("IPv4 literal 403 must NOT fall back to IPv6");
    assert!(matches!(err, HttpDownloadError::Status(403)));
    assert!(v4_hits.load(Ordering::Acquire) > 0);
    assert_eq!(v6_hits.load(Ordering::Acquire), 0);

    stop.store(true, Ordering::Release);
    let _ = TcpStream::connect(("::1", port));
    let _ = TcpStream::connect(("127.0.0.1", port));
    let _ = v6_thread.join();
    let _ = v4_thread.join();
}
