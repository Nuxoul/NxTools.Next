use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use nxtools_download::{
    DOWNLOAD_COMMAND_PROTOCOL_VERSION, DownloadCommand, DownloadCommandEnvelope,
    DownloadCommandOutcome, DownloadDuplicateStrategy, DownloadEngine, DownloadEngineTask,
    DownloadRequest, DownloadRequestHeader, DownloadRequestMedia, DownloadStatus, DownloadTaskId,
    HlsDownloadRequest, PairedTrackSource, PairedTracksDownloadRequest, RequestOrigin,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

async fn wait_for_paused(engine: &DownloadEngine, task_id: DownloadTaskId) -> DownloadEngineTask {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(task) = engine.task(task_id).expect("read task")
            && task.task.status() == DownloadStatus::Paused
        {
            return task;
        }
        assert!(std::time::Instant::now() < deadline, "wait for Paused");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn write_mock_ffmpeg_cmd(directory: &Path) -> PathBuf {
    let script = directory.join("mock-ffmpeg.cmd");
    let body = concat!(
        "@echo off\r\n",
        "if \"%~1\"==\"-version\" (\r\n",
        "  echo ffmpeg version 7.1\r\n",
        "  exit /b 0\r\n",
        ")\r\n",
        "setlocal enabledelayedexpansion\r\n",
        "set \"v=\"\r\n",
        "set \"a=\"\r\n",
        "set \"out=\"\r\n",
        ":loop\r\n",
        "if \"%~1\"==\"\" goto done\r\n",
        "if \"%~1\"==\"-i\" (\r\n",
        "  if not defined v (set \"v=%~2\") else (set \"a=%~2\")\r\n",
        "  shift\r\n",
        "  shift\r\n",
        "  goto loop\r\n",
        ")\r\n",
        "set \"out=%~1\"\r\n",
        "shift\r\n",
        "goto loop\r\n",
        ":done\r\n",
        "copy /b \"%v%\" + \"%a%\" \"%out%\" >nul\r\n",
        "echo out_time_us=100000\r\n",
        "echo progress=end\r\n",
        "exit /b 0\r\n",
    );
    std::fs::write(&script, body).expect("write mock ffmpeg.cmd");
    script
}

fn base_request(source_url: String, directory: &Path, file_name: Option<&str>) -> DownloadRequest {
    DownloadRequest {
        source_url,
        save_directory: directory.to_path_buf(),
        save_directory_explicit: true,
        file_name: file_name.map(str::to_owned),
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c3_1_hls_ext_x_map_fmp4_supports_byte_range_pause_resume_and_cancel_cleanup() {
    let hold_seg1 = Arc::new(AtomicBool::new(true));
    let seen_paths = Arc::new(Mutex::new(Vec::<String>::new()));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fMP4 HLS server");
    let address = listener.local_addr().expect("addr");
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let hold_flag = Arc::clone(&hold_seg1);
    let paths_log = Arc::clone(&seen_paths);

    let server_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break; };
                    let hold_flag = Arc::clone(&hold_flag);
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
                        let range = req.lines().find_map(|line| {
                            let (n, v) = line.split_once(':')?;
                            if !n.eq_ignore_ascii_case("range") { return None; }
                            let (s, e) = v.trim().strip_prefix("bytes=")?.split_once('-')?;
                            Some((s.parse::<usize>().ok()?, e.parse::<usize>().ok()?))
                        });
                        paths_log.lock().expect("log").push(path.clone());
                        if path == "/vod/index.m3u8" {
                            let body = b"#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-MAP:URI=\"init-pack.mp4\",BYTERANGE=\"10@4\"\n#EXTINF:4,\nseg0.m4s\n#EXTINF:4,\nseg1.m4s\n#EXT-X-ENDLIST\n";
                            let hdr = format!("HTTP/1.1 200 OK\r\nContent-Type: application/vnd.apple.mpegurl\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                            let _ = stream.write_all(hdr.as_bytes()).await;
                            let _ = stream.write_all(body).await;
                        } else if path == "/vod/init-pack.mp4" {
                            let full = b"SKIPINIT_BYTES";
                            if let Some((start, end)) = range {
                                let slice = &full[start..=end];
                                let hdr = format!("HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", full.len(), slice.len());
                                let _ = stream.write_all(hdr.as_bytes()).await;
                                let _ = stream.write_all(slice).await;
                            } else {
                                let hdr = format!("HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", full.len());
                                let _ = stream.write_all(hdr.as_bytes()).await;
                                let _ = stream.write_all(full).await;
                            }
                        } else if path == "/vod/seg0.m4s" {
                            let body = b"[MOOF0]";
                            let hdr = format!("HTTP/1.1 200 OK\r\nContent-Type: video/iso.segment\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                            let _ = stream.write_all(hdr.as_bytes()).await;
                            let _ = stream.write_all(body).await;
                        } else if path == "/vod/seg1.m4s" {
                            if hold_flag.load(Ordering::Acquire) {
                                while hold_flag.load(Ordering::Acquire) {
                                    let mut tmp = [0_u8; 1];
                                    tokio::select! {
                                        _ = tokio::time::sleep(Duration::from_millis(5)) => {}
                                        _ = stream.read(&mut tmp) => return,
                                    }
                                }
                                return;
                            }
                            let body = b"[MOOF1]";
                            let hdr = format!("HTTP/1.1 200 OK\r\nContent-Type: video/iso.segment\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                            let _ = stream.write_all(hdr.as_bytes()).await;
                            let _ = stream.write_all(body).await;
                        } else {
                            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                        }
                    });
                }
            }
        }
    });

    let directory = tempfile::tempdir().expect("dir");
    let database = directory.path().join("downloads.sqlite3");
    let engine = DownloadEngine::open(&database).expect("engine");
    let playlist_url = format!("http://{address}/vod/index.m3u8");

    // Task 1: pause during seg1, resume -> init-pack and seg0 must NOT be re-downloaded.
    let mut req = base_request(playlist_url.clone(), directory.path(), None);
    req.media = Some(DownloadRequestMedia::Hls(HlsDownloadRequest {
        playlist_url: playlist_url.clone(),
        audio_playlist_url: None,
    }));
    let task_id = engine.submit(req, RequestOrigin::Ui).expect("submit");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if seen_paths
            .lock()
            .expect("log")
            .iter()
            .any(|p| p == "/vod/seg1.m4s")
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    engine.pause(task_id).expect("pause");
    let _paused = wait_for_paused(&engine, task_id).await;
    hold_seg1.store(false, Ordering::Release);
    seen_paths.lock().expect("log").clear();

    engine.resume(task_id).expect("resume");
    let completed = engine
        .wait_for_terminal(task_id, Duration::from_secs(5))
        .await
        .expect("completed");
    assert_eq!(
        completed.task.status(),
        DownloadStatus::Completed,
        "{:?}",
        completed.error
    );
    let output_path = directory.path().join("index.mp4");
    assert_eq!(completed.final_path.as_ref(), Some(&output_path));
    assert_eq!(
        std::fs::read(&output_path).expect("fmp4 output"),
        b"INIT_BYTES[MOOF0][MOOF1]"
    );
    let resumed_paths = seen_paths.lock().expect("log").clone();
    assert!(
        !resumed_paths
            .iter()
            .any(|p| p == "/vod/init-pack.mp4" || p == "/vod/seg0.m4s")
    );

    // Task 2: cancel removes init and staging working directory cleanly.
    hold_seg1.store(true, Ordering::Release);
    seen_paths.lock().expect("log").clear();
    let mut req2 = base_request(
        playlist_url.clone(),
        directory.path(),
        Some("cancel-fmp4.mp4"),
    );
    req2.media = Some(DownloadRequestMedia::Hls(HlsDownloadRequest {
        playlist_url,
        audio_playlist_url: None,
    }));
    let cancel_id = engine.submit(req2, RequestOrigin::Ui).expect("submit 2");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if seen_paths
            .lock()
            .expect("log")
            .iter()
            .any(|p| p == "/vod/seg1.m4s")
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    engine.cancel(cancel_id).expect("cancel");
    hold_seg1.store(false, Ordering::Release);
    let cancelled = engine
        .wait_for_terminal(cancel_id, Duration::from_secs(5))
        .await
        .expect("cancelled");
    assert_eq!(cancelled.task.status(), DownloadStatus::Cancelled);
    assert!(
        !directory
            .path()
            .join(format!(".nxtools-hls-{}", cancel_id.as_uuid()))
            .exists(),
        "working directory including init segments must be deleted on cancel"
    );

    drop(engine);
    let _ = shutdown_tx.send(());
    let _ = server_task.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c3_1_hls_ext_x_media_dual_track_downloads_and_muxes_into_mp4() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind dual-track HLS server");
    let address = listener.local_addr().expect("addr");
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();

    let server_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break; };
                    tokio::spawn(async move {
                        let mut buf = Vec::new();
                        while !buf.ends_with(b"\r\n\r\n") {
                            let mut b = [0_u8; 1];
                            if stream.read_exact(&mut b).await.is_err() { return; }
                            buf.push(b[0]);
                        }
                        let req = String::from_utf8_lossy(&buf).to_string();
                        let path = req.split_whitespace().nth(1).unwrap_or("").to_owned();
                        let (ct, body): (&str, &[u8]) = match path.as_str() {
                            "/master.m3u8" => (
                                "application/vnd.apple.mpegurl",
                                b"#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aac\",NAME=\"Main\",DEFAULT=YES,URI=\"audio/index.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720,CODECS=\"avc1.64001f\",AUDIO=\"aac\"\nvideo/index.m3u8\n",
                            ),
                            "/video/index.m3u8" => (
                                "application/vnd.apple.mpegurl",
                                b"#EXTM3U\n#EXT-X-MAP:URI=\"v-init.mp4\"\n#EXTINF:4,\nv0.m4s\n#EXT-X-ENDLIST\n",
                            ),
                            "/audio/index.m3u8" => (
                                "application/vnd.apple.mpegurl",
                                b"#EXTM3U\n#EXT-X-MAP:URI=\"a-init.mp4\"\n#EXTINF:4,\na0.m4s\n#EXT-X-ENDLIST\n",
                            ),
                            "/video/v-init.mp4" => ("video/mp4", b"VINIT_"),
                            "/video/v0.m4s" => ("video/iso.segment", b"VSEG0_"),
                            "/audio/a-init.mp4" => ("audio/mp4", b"AINIT_"),
                            "/audio/a0.m4s" => ("audio/iso.segment", b"ASEG0"),
                            _ => {
                                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                                return;
                            }
                        };
                        let hdr = format!("HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                        let _ = stream.write_all(hdr.as_bytes()).await;
                        let _ = stream.write_all(body).await;
                    });
                }
            }
        }
    });

    let directory = tempfile::tempdir().expect("dir");
    let database = directory.path().join("downloads.sqlite3");
    let engine = DownloadEngine::open(&database).expect("engine");
    let mock_ffmpeg = write_mock_ffmpeg_cmd(directory.path());
    engine
        .set_ffmpeg_executable_path(Some(mock_ffmpeg))
        .expect("set mock ffmpeg");

    let master_url = format!("http://{address}/master.m3u8");
    let req = base_request(master_url.clone(), directory.path(), None);
    let probe_res = engine.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: Uuid::new_v4(),
        origin: RequestOrigin::Ui,
        command: DownloadCommand::Probe {
            request: req.clone(),
        },
    });
    let DownloadCommandOutcome::Probe(probe) = probe_res.outcome else {
        panic!("expected Probe outcome: {:?}", probe_res.outcome);
    };
    let Some(nxtools_download::DownloadMediaProbe::Hls(hls_probe)) = probe.media.as_ref() else {
        panic!("expected HLS probe");
    };
    assert_eq!(hls_probe.audio_tracks.len(), 1);
    let audio_track = hls_probe
        .default_audio_track_for_variant(&hls_probe.variants[0])
        .expect("matched default audio track");
    assert_eq!(
        audio_track.playlist_url.as_deref(),
        Some(format!("http://{address}/audio/index.m3u8").as_str())
    );

    // Auto-select from master playlist URL submits dual-track HLS and muxes into .mp4.
    let task_id = engine
        .submit(req, RequestOrigin::Ui)
        .expect("submit master");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(
        terminal.task.status(),
        DownloadStatus::Completed,
        "{:?}",
        terminal.error
    );
    let output_path = directory.path().join("master.mp4");
    assert_eq!(
        std::fs::read(&output_path).expect("muxed mp4"),
        b"VINIT_VSEG0_AINIT_ASEG0"
    );

    drop(engine);
    let _ = shutdown_tx.send(());
    let _ = server_task.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c3_2_paired_tracks_downloads_distinct_video_audio_sources_and_muxes_into_mp4() {
    let hold_audio = Arc::new(AtomicBool::new(true));
    let audio_started = Arc::new(AtomicBool::new(false));
    let seen_headers = Arc::new(Mutex::new(Vec::<(String, String)>::new()));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind paired tracks server");
    let address = listener.local_addr().expect("addr");
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let hold_flag = Arc::clone(&hold_audio);
    let started_flag = Arc::clone(&audio_started);
    let headers_log = Arc::clone(&seen_headers);

    let server_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break; };
                    let hold_flag = Arc::clone(&hold_flag);
                    let started_flag = Arc::clone(&started_flag);
                    let headers_log = Arc::clone(&headers_log);
                    tokio::spawn(async move {
                        let mut buf = Vec::new();
                        while !buf.ends_with(b"\r\n\r\n") {
                            let mut b = [0_u8; 1];
                            if stream.read_exact(&mut b).await.is_err() { return; }
                            buf.push(b[0]);
                        }
                        let req = String::from_utf8_lossy(&buf).to_string();
                        let mut words = req.split_whitespace();
                        let method = words.next().unwrap_or("");
                        let path = words.next().unwrap_or("").to_owned();
                        headers_log
                            .lock()
                            .expect("log")
                            .push((path.clone(), req.to_ascii_lowercase()));

                        let (ct, full): (&str, &[u8]) = if path == "/bili/video.m4s" {
                            ("video/mp4", b"BILI_VIDEO_TRACK_")
                        } else if path == "/bili/audio.m4s" {
                            if method == "GET" && !req.to_ascii_lowercase().contains("range: bytes=0-0") {
                                started_flag.store(true, Ordering::Release);
                                if hold_flag.load(Ordering::Acquire) {
                                    while hold_flag.load(Ordering::Acquire) {
                                        let mut tmp = [0_u8; 1];
                                        tokio::select! {
                                            _ = tokio::time::sleep(Duration::from_millis(5)) => {}
                                            _ = stream.read(&mut tmp) => return,
                                        }
                                    }
                                    return;
                                }
                            }
                            ("audio/mp4", b"BILI_AUDIO_TRACK")
                        } else {
                            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                            return;
                        };
                        let range = req.lines().find_map(|line| {
                            let (n, v) = line.split_once(':')?;
                            if !n.eq_ignore_ascii_case("range") { return None; }
                            let (s, e) = v.trim().strip_prefix("bytes=")?.split_once('-')?;
                            Some((s.parse::<usize>().ok()?, e.parse::<usize>().ok()?))
                        });
                        let (status, range_hdr, body) = if let Some((s, e)) = range {
                            let end = e.min(full.len() - 1);
                            ("206 Partial Content", format!("Content-Range: bytes {s}-{end}/{}\r\n", full.len()), &full[s..=end])
                        } else {
                            ("200 OK", String::new(), full)
                        };
                        let hdr = format!("HTTP/1.1 {status}\r\nContent-Type: {ct}\r\n{range_hdr}Accept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                        let _ = stream.write_all(hdr.as_bytes()).await;
                        if method != "HEAD" {
                            let _ = stream.write_all(body).await;
                        }
                    });
                }
            }
        }
    });

    let directory = tempfile::tempdir().expect("dir");
    let database = directory.path().join("downloads.sqlite3");
    let engine = DownloadEngine::open(&database).expect("engine");
    let mock_ffmpeg = write_mock_ffmpeg_cmd(directory.path());
    engine
        .set_ffmpeg_executable_path(Some(mock_ffmpeg))
        .expect("set mock ffmpeg");

    let video_url = format!("http://{address}/bili/video.m4s");
    let audio_url = format!("http://{address}/bili/audio.m4s");
    let mut req = base_request(video_url.clone(), directory.path(), Some("Bili Demo.mp4"));
    req.media = Some(DownloadRequestMedia::PairedTracks(
        PairedTracksDownloadRequest {
            video: PairedTrackSource {
                source_url: video_url.clone(),
                headers: vec![DownloadRequestHeader {
                    name: "X-Track".into(),
                    value: "video".into(),
                }],
                cookie: Some("SESSDATA=vid".into()),
                referrer: Some("https://www.bilibili.com/video/BV1test".into()),
                expected_total_bytes: Some(17),
            },
            audio: PairedTrackSource {
                source_url: audio_url.clone(),
                headers: vec![DownloadRequestHeader {
                    name: "X-Track".into(),
                    value: "audio".into(),
                }],
                cookie: Some("SESSDATA=aud".into()),
                referrer: Some("https://www.bilibili.com/audio/BV1test".into()),
                expected_total_bytes: Some(16),
            },
        },
    ));

    let task_id = engine
        .submit(req, RequestOrigin::Browser)
        .expect("submit paired");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !audio_started.load(Ordering::Acquire) {
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    engine.pause(task_id).expect("pause paired");
    let _paused = wait_for_paused(&engine, task_id).await;
    hold_audio.store(false, Ordering::Release);

    engine.resume(task_id).expect("resume paired");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(
        terminal.task.status(),
        DownloadStatus::Completed,
        "{:?}",
        terminal.error
    );
    assert_eq!(
        std::fs::read(directory.path().join("Bili Demo.mp4")).expect("muxed bilibili output"),
        b"BILI_VIDEO_TRACK_BILI_AUDIO_TRACK"
    );

    let log = seen_headers.lock().expect("log").clone();
    assert!(log.iter().any(|(path, h)| {
        path == "/bili/video.m4s"
            && h.contains("x-track: video\r\n")
            && h.contains("cookie: sessdata=vid\r\n")
            && h.contains("referer: https://www.bilibili.com/video/bv1test\r\n")
    }));
    assert!(log.iter().any(|(path, h)| {
        path == "/bili/audio.m4s"
            && h.contains("x-track: audio\r\n")
            && h.contains("cookie: sessdata=aud\r\n")
            && h.contains("referer: https://www.bilibili.com/audio/bv1test\r\n")
    }));

    drop(engine);
    let _ = shutdown_tx.send(());
    let _ = server_task.await;
}

fn encrypt_aes128_cbc_pkcs7(key: &[u8; 16], iv: &[u8; 16], plaintext: &[u8]) -> Vec<u8> {
    use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
    type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;
    let mut buf = vec![0u8; plaintext.len() + 16];
    buf[..plaintext.len()].copy_from_slice(plaintext);
    let ct_len = Aes128CbcEnc::new(key.into(), iv.into())
        .encrypt_padded_mut::<Pkcs7>(&mut buf, plaintext.len())
        .expect("encrypt pkcs7")
        .len();
    buf.truncate(ct_len);
    buf
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c3_encrypted_ext_x_map_decrypts_init_segment_and_uses_mp4_filename() {
    let key: [u8; 16] = *b"0123456789abcdef";
    let iv: [u8; 16] = [
        0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 9, 10, 11, 12, 13, 14, 15, 16,
    ];
    let init_plain = b"FTYP_MOOV_INIT_PLAIN_BYTES_";
    let seg_plain = b"MOOF_MDAT_SEG0_PLAIN_BYTES";
    let init_cipher = Arc::new(encrypt_aes128_cbc_pkcs7(&key, &iv, init_plain));
    let seg_cipher = Arc::new(encrypt_aes128_cbc_pkcs7(&key, &iv, seg_plain));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind encrypted fmp4 server");
    let address = listener.local_addr().expect("addr");
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();

    let server_task = tokio::spawn({
        let init_cipher = Arc::clone(&init_cipher);
        let seg_cipher = Arc::clone(&seg_cipher);
        async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break; };
                        let init_cipher = Arc::clone(&init_cipher);
                        let seg_cipher = Arc::clone(&seg_cipher);
                        tokio::spawn(async move {
                            let mut buf = Vec::new();
                            while !buf.ends_with(b"\r\n\r\n") {
                                let mut b = [0u8; 1];
                                if stream.read_exact(&mut b).await.is_err() { return; }
                                buf.push(b[0]);
                            }
                            let req = String::from_utf8_lossy(&buf);
                            let mut words = req.split_whitespace();
                            let method = words.next().unwrap_or("");
                            let path = words.next().unwrap_or("");
                            let (ct, body): (&str, Vec<u8>) = match path {
                                "/vod/movie.m3u8" => (
                                    "application/vnd.apple.mpegurl",
                                    b"#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\",IV=0x0102030405060708090a0b0c0d0e0f10\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:4.0,\nseg0.m4s\n#EXT-X-ENDLIST\n".to_vec(),
                                ),
                                "/vod/key.bin" => ("application/octet-stream", key.to_vec()),
                                "/vod/init.mp4" => ("video/mp4", (*init_cipher).clone()),
                                "/vod/seg0.m4s" => ("video/mp4", (*seg_cipher).clone()),
                                _ => {
                                    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                                    return;
                                }
                            };
                            let hdr = format!("HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                            let _ = stream.write_all(hdr.as_bytes()).await;
                            if method != "HEAD" {
                                let _ = stream.write_all(&body).await;
                            }
                        });
                    }
                }
            }
        }
    });

    let directory = tempfile::tempdir().expect("dir");
    let database = directory.path().join("downloads.sqlite3");
    let engine = DownloadEngine::open(&database).expect("engine");
    let url = format!("http://{address}/vod/movie.m3u8");
    let mut req = base_request(url.clone(), directory.path(), None);
    req.media = Some(DownloadRequestMedia::Hls(HlsDownloadRequest {
        playlist_url: url,
        audio_playlist_url: None,
    }));
    let task_id = engine.submit(req, RequestOrigin::Ui).expect("submit");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(
        terminal.task.status(),
        DownloadStatus::Completed,
        "{:?}",
        terminal.error
    );
    let saved_path = directory.path().join("movie.mp4");
    assert!(
        saved_path.is_file(),
        "single-track fMP4 HLS must auto-name as .mp4, expected {}",
        saved_path.display()
    );
    assert!(
        !directory.path().join("movie.ts").exists(),
        "single-track fMP4 HLS must not be saved as .ts"
    );
    let mut expected = init_plain.to_vec();
    expected.extend_from_slice(seg_plain);
    assert_eq!(std::fs::read(&saved_path).expect("read output"), expected);

    drop(engine);
    let _ = shutdown_tx.send(());
    let _ = server_task.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c3_paused_hls_master_refresh_preserves_selected_720p_variant() {
    let hold_seg1 = Arc::new(AtomicBool::new(true));
    let seg1_started = Arc::new(AtomicBool::new(false));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind hls master refresh server");
    let address = listener.local_addr().expect("addr");
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();

    let server_task = tokio::spawn({
        let hold_seg1 = Arc::clone(&hold_seg1);
        let seg1_started = Arc::clone(&seg1_started);
        async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break; };
                        let hold_seg1 = Arc::clone(&hold_seg1);
                        let seg1_started = Arc::clone(&seg1_started);
                        tokio::spawn(async move {
                            let mut buf = Vec::new();
                            while !buf.ends_with(b"\r\n\r\n") {
                                let mut b = [0u8; 1];
                                if stream.read_exact(&mut b).await.is_err() { return; }
                                buf.push(b[0]);
                            }
                            let req = String::from_utf8_lossy(&buf);
                            let mut words = req.split_whitespace();
                            let method = words.next().unwrap_or("");
                            let path = words.next().unwrap_or("");
                            let (ct, body): (&str, Vec<u8>) = match path {
                                "/vod/master.m3u8?tok=v1" => (
                                    "application/vnd.apple.mpegurl",
                                    b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080\n1080p.m3u8?tok=v1\n#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720\n720p.m3u8?tok=v1\n".to_vec(),
                                ),
                                "/vod/master.m3u8?tok=v2" => (
                                    "application/vnd.apple.mpegurl",
                                    b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080\n1080p.m3u8?tok=v2\n#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720\n720p.m3u8?tok=v2\n".to_vec(),
                                ),
                                "/vod/1080p.m3u8?tok=v1" | "/vod/1080p.m3u8?tok=v2" => (
                                    "application/vnd.apple.mpegurl",
                                    b"#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:4.0,\n1080_0.ts\n#EXTINF:4.0,\n1080_1.ts\n#EXT-X-ENDLIST\n".to_vec(),
                                ),
                                "/vod/720p.m3u8?tok=v1" => (
                                    "application/vnd.apple.mpegurl",
                                    b"#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:4.0,\n720_0.ts?tok=v1\n#EXTINF:4.0,\n720_1.ts?tok=v1\n#EXT-X-ENDLIST\n".to_vec(),
                                ),
                                "/vod/720p.m3u8?tok=v2" => (
                                    "application/vnd.apple.mpegurl",
                                    b"#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:4.0,\n720_0.ts?tok=v2\n#EXTINF:4.0,\n720_1.ts?tok=v2\n#EXT-X-ENDLIST\n".to_vec(),
                                ),
                                "/vod/720_0.ts?tok=v1" | "/vod/720_0.ts?tok=v2" => {
                                    ("video/mp2t", b"720P_SEG0_".to_vec())
                                }
                                "/vod/720_1.ts?tok=v1" => {
                                    seg1_started.store(true, Ordering::Release);
                                    while hold_seg1.load(Ordering::Acquire) {
                                        let mut tmp = [0u8; 1];
                                        tokio::select! {
                                            _ = tokio::time::sleep(Duration::from_millis(5)) => {}
                                            _ = stream.read(&mut tmp) => return,
                                        }
                                    }
                                    return;
                                }
                                "/vod/720_1.ts?tok=v2" => ("video/mp2t", b"720P_SEG1".to_vec()),
                                "/vod/1080_0.ts" | "/vod/1080_1.ts" => {
                                    ("video/mp2t", b"WRONG_1080P".to_vec())
                                }
                                _ => {
                                    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                                    return;
                                }
                            };
                            let hdr = format!("HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                            let _ = stream.write_all(hdr.as_bytes()).await;
                            if method != "HEAD" {
                                let _ = stream.write_all(&body).await;
                            }
                        });
                    }
                }
            }
        }
    });

    let directory = tempfile::tempdir().expect("dir");
    let database = directory.path().join("downloads.sqlite3");
    let engine = DownloadEngine::open(&database).expect("engine");
    let master_v1 = format!("http://{address}/vod/master.m3u8?tok=v1");
    let mut req = base_request(master_v1.clone(), directory.path(), Some("clip.ts"));
    req.media = Some(DownloadRequestMedia::Hls(HlsDownloadRequest {
        playlist_url: format!("http://{address}/vod/720p.m3u8?tok=v1"),
        audio_playlist_url: None,
    }));
    let task_id = engine
        .submit(req, RequestOrigin::Ui)
        .expect("submit 720p variant");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !seg1_started.load(Ordering::Acquire) {
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    engine.pause(task_id).expect("pause");
    let _ = wait_for_paused(&engine, task_id).await;
    hold_seg1.store(false, Ordering::Release);

    let master_v2 = format!("http://{address}/vod/master.m3u8?tok=v2");
    let op_id = Uuid::new_v4();
    let result = engine.handle_command(DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: op_id,
        origin: RequestOrigin::Ui,
        command: DownloadCommand::ReplacePausedUrl(
            nxtools_download::DownloadPausedUrlReplacement {
                task_id,
                operation_id: op_id,
                generation: engine.session_generation(),
                expected_revision: engine
                    .paused_url_replacement_revision(task_id)
                    .expect("replacement revision"),
                expected_source_url: master_v1,
                source_url: master_v2,
                refreshed_context: None,
            },
        ),
    });
    assert!(
        matches!(result.outcome, DownloadCommandOutcome::Accepted { task_id: Some(id) } if id == task_id),
        "refresh master URL failed: {result:?}"
    );
    let refreshed = engine.task(task_id).expect("read").expect("task");
    match refreshed.task.request().media.as_ref() {
        Some(DownloadRequestMedia::Hls(hls)) => {
            assert!(
                hls.playlist_url.contains("720p.m3u8"),
                "must stay on 720p variant, got {}",
                hls.playlist_url
            );
        }
        other => panic!("expected HLS media, got {other:?}"),
    }

    engine.resume(task_id).expect("resume");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(
        terminal.task.status(),
        DownloadStatus::Completed,
        "{:?}",
        terminal.error
    );
    assert_eq!(
        std::fs::read(directory.path().join("clip.ts")).expect("read output"),
        b"720P_SEG0_720P_SEG1"
    );

    drop(engine);
    let _ = shutdown_tx.send(());
    let _ = server_task.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn c3_weak_rotating_etag_resumes_after_byte_continuity_check() {
    let payload: Arc<Vec<u8>> = Arc::new((0..16_384).map(|i| (i % 251) as u8).collect());
    let rotated = Arc::new(AtomicBool::new(false));
    let paused_once = Arc::new(AtomicBool::new(false));
    let gate_released = Arc::new(AtomicBool::new(false));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind weak etag server");
    let address = listener.local_addr().expect("addr");
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel::<()>();

    let server_task = tokio::spawn({
        let payload = Arc::clone(&payload);
        let rotated = Arc::clone(&rotated);
        let paused_once = Arc::clone(&paused_once);
        let gate_released = Arc::clone(&gate_released);
        async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break; };
                        let payload = Arc::clone(&payload);
                        let rotated = Arc::clone(&rotated);
                        let paused_once = Arc::clone(&paused_once);
                        let gate_released = Arc::clone(&gate_released);
                        tokio::spawn(async move {
                            let mut buf = Vec::new();
                            while !buf.ends_with(b"\r\n\r\n") {
                                let mut b = [0u8; 1];
                                if stream.read_exact(&mut b).await.is_err() { return; }
                                buf.push(b[0]);
                            }
                            let req = String::from_utf8_lossy(&buf);
                            let mut words = req.split_whitespace();
                            let method = words.next().unwrap_or("");
                            let etag = if rotated.load(Ordering::Acquire) {
                                "W/\"cdn-edge-v2\""
                            } else {
                                "W/\"cdn-edge-v1\""
                            };
                            let range = req.lines().find_map(|line| {
                                let (n, v) = line.split_once(':')?;
                                if !n.eq_ignore_ascii_case("range") { return None; }
                                let (s, e) = v.trim().strip_prefix("bytes=")?.split_once('-')?;
                                Some((s.parse::<usize>().ok()?, e.parse::<usize>().ok()?))
                            });
                            let (status, range_hdr, slice) = if let Some((s, e)) = range {
                                let end = e.min(payload.len() - 1);
                                ("206 Partial Content", format!("Content-Range: bytes {s}-{end}/{}\r\n", payload.len()), &payload[s..=end])
                            } else {
                                ("200 OK", String::new(), payload.as_slice())
                            };
                            let hdr = format!(
                                "HTTP/1.1 {status}\r\nETag: {etag}\r\nAccept-Ranges: bytes\r\n{range_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n",
                                slice.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes()).await;
                            if method == "HEAD" {
                                return;
                            }
                            if !rotated.load(Ordering::Acquire) && slice.len() > 2_048 {
                                let _ = stream.write_all(&slice[..2_048]).await;
                                let _ = stream.flush().await;
                                paused_once.store(true, Ordering::Release);
                                while !gate_released.load(Ordering::Acquire) {
                                    let mut tmp = [0u8; 1];
                                    tokio::select! {
                                        _ = tokio::time::sleep(Duration::from_millis(5)) => {}
                                        _ = stream.read(&mut tmp) => return,
                                    }
                                }
                                return;
                            }
                            let _ = stream.write_all(slice).await;
                        });
                    }
                }
            }
        }
    });

    let directory = tempfile::tempdir().expect("dir");
    let database = directory.path().join("downloads.sqlite3");
    let engine = DownloadEngine::open(&database).expect("engine");
    let req = base_request(
        format!("http://{address}/archive.bin"),
        directory.path(),
        Some("archive.bin"),
    );
    let task_id = engine.submit(req, RequestOrigin::Ui).expect("submit");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !paused_once.load(Ordering::Acquire) {
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    engine.pause(task_id).expect("pause");
    let _ = wait_for_paused(&engine, task_id).await;
    rotated.store(true, Ordering::Release);
    gate_released.store(true, Ordering::Release);

    engine
        .resume(task_id)
        .expect("resume with rotated weak etag");
    let terminal = engine
        .wait_for_terminal(task_id, Duration::from_secs(10))
        .await
        .expect("terminal");
    assert_eq!(
        terminal.task.status(),
        DownloadStatus::Completed,
        "{:?}",
        terminal.error
    );
    assert_eq!(
        std::fs::read(directory.path().join("archive.bin")).expect("read output"),
        *payload
    );

    drop(engine);
    let _ = shutdown_tx.send(());
    let _ = server_task.await;
}
