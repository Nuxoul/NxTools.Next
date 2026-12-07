use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nxtools_core::{DownloadAria2RpcSettings, generate_aria2_rpc_secret};
use nxtools_download::DownloadEngine;
use nxtools_download_ipc::aria2_rpc::{
    Aria2RpcRuntimeStatus, Aria2RpcServerHandle, MAX_REQUEST_BODY_BYTES, base64_encode,
    compute_websocket_accept,
};
use serde_json::{Value, json};

struct HttpReply {
    status: u16,
    headers: HashMap<String, String>,
    body: String,
}

fn send_raw_http(port: u16, raw_request: &[u8]) -> HttpReply {
    let mut stream =
        TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("connect to aria2 RPC server");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .expect("set write timeout");
    stream.write_all(raw_request).expect("write raw HTTP");
    stream.flush().expect("flush raw HTTP");

    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response);
    let header_end = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP response has header terminator");
    let header_str = std::str::from_utf8(&response[..header_end]).expect("UTF-8 headers");
    let mut lines = header_str.split("\r\n");
    let status_line = lines.next().expect("status line");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .expect("status code token")
        .parse::<u16>()
        .expect("numeric status code");
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let body = String::from_utf8_lossy(&response[header_end + 4..]).into_owned();
    HttpReply {
        status,
        headers,
        body,
    }
}

fn post_jsonrpc(port: u16, payload: &Value) -> (HttpReply, Value) {
    let body = payload.to_string();
    let req = format!(
        "POST /jsonrpc HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n\
         {body}",
        body.len()
    );
    let reply = send_raw_http(port, req.as_bytes());
    let parsed = serde_json::from_str::<Value>(&reply.body).unwrap_or(Value::Null);
    (reply, parsed)
}

#[derive(Default)]
struct RecordedRequest {
    headers: HashMap<String, String>,
}

fn spawn_local_file_server(payload: Vec<u8>) -> (u16, Arc<Mutex<Vec<RecordedRequest>>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind test file server");
    let port = listener.local_addr().expect("file server addr").port();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_clone = Arc::clone(&recorded);

    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            let payload = payload.clone();
            let recorded = Arc::clone(&recorded_clone);
            std::thread::spawn(move || {
                let mut stream = incoming;
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let mut req_buf = [0u8; 4096];
                let Ok(n) = stream.read(&mut req_buf) else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let text = String::from_utf8_lossy(&req_buf[..n]);
                let mut lines = text.split("\r\n");
                let first = lines.next().unwrap_or("");
                let method = first.split_whitespace().next().unwrap_or("GET");
                let mut headers = HashMap::new();
                for line in lines {
                    if line.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':') {
                        headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
                    }
                }
                let range_header = headers.get("range").cloned();
                recorded
                    .lock()
                    .expect("lock recorded requests")
                    .push(RecordedRequest { headers });

                if method == "HEAD" {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\n\
                         Content-Length: {}\r\n\
                         Accept-Ranges: bytes\r\n\
                         Content-Type: application/octet-stream\r\n\
                         Connection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                    return;
                }

                if let Some(range) = range_header
                    .as_deref()
                    .and_then(|value| value.strip_prefix("bytes="))
                {
                    let (start_s, end_s) = range.split_once('-').unwrap_or(("0", ""));
                    let start = start_s.parse::<usize>().unwrap_or(0);
                    let end = if end_s.is_empty() {
                        payload.len().saturating_sub(1)
                    } else {
                        end_s
                            .parse::<usize>()
                            .unwrap_or(payload.len().saturating_sub(1))
                            .min(payload.len().saturating_sub(1))
                    };
                    if start <= end && start < payload.len() {
                        let slice = &payload[start..=end];
                        let resp = format!(
                            "HTTP/1.1 206 Partial Content\r\n\
                             Content-Length: {}\r\n\
                             Content-Range: bytes {start}-{end}/{}\r\n\
                             Accept-Ranges: bytes\r\n\
                             Content-Type: application/octet-stream\r\n\
                             Connection: close\r\n\r\n",
                            slice.len(),
                            payload.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.write_all(slice);
                        let _ = stream.flush();
                        return;
                    }
                }

                let resp = format!(
                    "HTTP/1.1 200 OK\r\n\
                     Content-Length: {}\r\n\
                     Accept-Ranges: bytes\r\n\
                     Content-Type: application/octet-stream\r\n\
                     Connection: close\r\n\r\n",
                    payload.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&payload);
                let _ = stream.flush();
            });
        }
    });

    (port, recorded)
}

fn wait_until_status(
    port: u16,
    secret: &str,
    gid: &str,
    expected: &str,
    timeout: Duration,
) -> Value {
    let deadline = Instant::now() + timeout;
    loop {
        let (_, body) = post_jsonrpc(
            port,
            &json!({
                "jsonrpc": "2.0",
                "id": "poll",
                "method": "aria2.tellStatus",
                "params": [format!("token:{secret}"), gid],
            }),
        );
        if body["result"]["status"].as_str() == Some(expected) {
            return body["result"].clone();
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for status {expected}, last response: {body}"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn write_masked_ws_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) {
    let mask = [0x12u8, 0x34, 0x56, 0x78];
    let mut frame = Vec::with_capacity(14 + payload.len());
    frame.push(0x80 | (opcode & 0x0F));
    if payload.len() <= 125 {
        frame.push(0x80 | (payload.len() as u8));
    } else if payload.len() <= u16::MAX as usize {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    for (idx, &byte) in payload.iter().enumerate() {
        frame.push(byte ^ mask[idx & 3]);
    }
    stream.write_all(&frame).expect("write ws frame");
    stream.flush().expect("flush ws frame");
}

fn read_server_ws_frame(stream: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut header = [0u8; 2];
    stream.read_exact(&mut header)?;
    let opcode = header[0] & 0x0F;
    let len_code = header[1] & 0x7F;
    let payload_len = match len_code {
        0..=125 => usize::from(len_code),
        126 => {
            let mut ext = [0u8; 2];
            stream.read_exact(&mut ext)?;
            usize::from(u16::from_be_bytes(ext))
        }
        127 => {
            let mut ext = [0u8; 8];
            stream.read_exact(&mut ext)?;
            u64::from_be_bytes(ext) as usize
        }
        _ => unreachable!(),
    };
    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        stream.read_exact(&mut payload)?;
    }
    Ok((opcode, payload))
}

#[test]
fn aria2_rpc_security_auth_cors_bounds_and_path_guards() {
    let dir = tempfile::tempdir().expect("temp dir");
    let engine = DownloadEngine::open_in_memory().expect("open engine");
    let secret = generate_aria2_rpc_secret();

    // Default CORS off
    let mut handle = Aria2RpcServerHandle::start_ephemeral(
        engine.clone(),
        dir.path().to_path_buf(),
        secret.clone(),
        false,
    );
    let port = handle.listening_port().expect("listening port");

    // 1. Unknown route returns 404
    let not_found = send_raw_http(
        port,
        format!("GET /other HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes(),
    );
    assert_eq!(not_found.status, 404);

    // 2. Missing token & wrong token rejected
    let (reply, missing) = post_jsonrpc(
        port,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "aria2.getVersion",
            "params": [],
        }),
    );
    assert_eq!(reply.status, 200);
    assert!(!reply.headers.contains_key("access-control-allow-origin"));
    assert_eq!(missing["error"]["code"], 1);
    assert_eq!(missing["error"]["message"], "Unauthorized");

    let (_, wrong) = post_jsonrpc(
        port,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "aria2.getVersion",
            "params": ["token:wrong-secret-value"],
        }),
    );
    assert_eq!(wrong["error"]["code"], 1);

    // 3. OPTIONS rejected with 403 when allow_origin_all == false
    let options_denied = send_raw_http(
        port,
        format!(
            "OPTIONS /jsonrpc HTTP/1.1\r\n\
             Host: 127.0.0.1:{port}\r\n\
             Origin: http://ariang.example\r\n\r\n"
        )
        .as_bytes(),
    );
    assert_eq!(options_denied.status, 403);
    assert!(
        !options_denied
            .headers
            .contains_key("access-control-allow-origin")
    );

    // 4. Oversized body (> 256 KiB) rejected with 413
    let oversized_len = MAX_REQUEST_BODY_BYTES + 64;
    let oversized_req = format!(
        "POST /jsonrpc HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Content-Length: {oversized_len}\r\n\r\n"
    );
    let oversized_reply = send_raw_http(port, oversized_req.as_bytes());
    assert_eq!(oversized_reply.status, 413);

    // 5. Disallowed URI schemes, unsafe out/dir paths, and addTorrent/addMetalink rejected
    let (_, file_uri) = post_jsonrpc(
        port,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "aria2.addUri",
            "params": [format!("token:{secret}"), ["file:///C:/Windows/win.ini"]],
        }),
    );
    assert!(file_uri["error"].is_object());

    for bad_out in ["../evil.bin", r"sub\..\evil.bin", "CON.txt", r"C:\evil.bin"] {
        let (_, bad_out_res) = post_jsonrpc(
            port,
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "aria2.addUri",
                "params": [
                    format!("token:{secret}"),
                    ["http://127.0.0.1:9/file.bin"],
                    { "out": bad_out }
                ],
            }),
        );
        assert!(
            bad_out_res["error"].is_object(),
            "unsafe out {bad_out:?} must be rejected"
        );
    }

    let (_, rel_dir_res) = post_jsonrpc(
        port,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "aria2.addUri",
            "params": [
                format!("token:{secret}"),
                ["http://127.0.0.1:9/file.bin"],
                { "dir": "relative/path" }
            ],
        }),
    );
    assert!(rel_dir_res["error"].is_object());

    for unsupported in ["aria2.addTorrent", "aria2.addMetalink"] {
        let (_, res) = post_jsonrpc(
            port,
            &json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": unsupported,
                "params": [format!("token:{secret}"), "dGVzdA=="],
            }),
        );
        assert_eq!(res["error"]["code"], 1);
        assert_eq!(
            res["error"]["message"],
            "BitTorrent / Metalink is not supported by NxTools"
        );
    }

    // 6. Reconfigure with allow_origin_all == true -> OPTIONS returns 204 + CORS headers
    let settings = DownloadAria2RpcSettings {
        enabled: true,
        port,
        secret: secret.clone(),
        allow_origin_all: true,
    };
    handle.reconfigure(&settings);
    assert_eq!(handle.status(), &Aria2RpcRuntimeStatus::Listening { port });

    let options_ok = send_raw_http(
        port,
        format!(
            "OPTIONS /jsonrpc HTTP/1.1\r\n\
             Host: 127.0.0.1:{port}\r\n\
             Origin: http://ariang.example\r\n\r\n"
        )
        .as_bytes(),
    );
    assert_eq!(options_ok.status, 204);
    assert_eq!(
        options_ok
            .headers
            .get("access-control-allow-origin")
            .map(String::as_str),
        Some("*")
    );
    assert!(
        options_ok
            .headers
            .contains_key("access-control-allow-methods")
    );
    assert!(
        options_ok
            .headers
            .contains_key("access-control-allow-headers")
    );

    let (cors_post, version_body) = post_jsonrpc(
        port,
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "aria2.getVersion",
            "params": [format!("token:{secret}")],
        }),
    );
    assert_eq!(
        cors_post
            .headers
            .get("access-control-allow-origin")
            .map(String::as_str),
        Some("*")
    );
    assert_eq!(version_body["result"]["version"], "1.37.0");

    handle.stop();
    engine.shutdown_and_wait().expect("shutdown engine");
}

#[test]
fn aria2_rpc_add_uri_end_to_end_download_and_status_queries() {
    let payload: Vec<u8> = (0..(64 * 1024)).map(|i| (i % 251) as u8).collect();
    let (file_port, recorded) = spawn_local_file_server(payload.clone());

    let default_dir = tempfile::tempdir().expect("default dir");
    let custom_dir = tempfile::tempdir().expect("custom dir");
    let engine = DownloadEngine::open_in_memory().expect("open engine");
    let secret = generate_aria2_rpc_secret();

    let mut handle = Aria2RpcServerHandle::start_ephemeral(
        engine.clone(),
        default_dir.path().to_path_buf(),
        secret.clone(),
        false,
    );
    let rpc_port = handle.listening_port().expect("rpc port");

    let (_, add_resp) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "tamper-1",
            "method": "aria2.addUri",
            "params": [
                format!("token:{secret}"),
                ["", format!("http://127.0.0.1:{file_port}/archive.bin")],
                {
                    "dir": custom_dir.path().to_string_lossy(),
                    "out": "nested/tamper-file.bin",
                    "header": [
                        "Cookie: bduss=demo-session",
                        "User-Agent: TamperMonkeyTest/2.0",
                        "Host: forged.invalid"
                    ],
                    "referer": "https://pan.example/share",
                    "split": "4",
                    "max-download-limit": "2M"
                }
            ]
        }),
    );
    let gid = add_resp["result"]
        .as_str()
        .expect("addUri returns 32-hex gid")
        .to_owned();
    assert_eq!(gid.len(), 32);

    let completed = wait_until_status(rpc_port, &secret, &gid, "complete", Duration::from_secs(10));
    assert_eq!(completed["gid"], gid);
    assert_eq!(completed["totalLength"], payload.len().to_string());
    assert_eq!(completed["completedLength"], payload.len().to_string());
    assert_eq!(completed["uploadLength"], "0");
    assert_eq!(completed["uploadSpeed"], "0");
    assert_eq!(completed["errorCode"], "0");

    let expected_file = custom_dir.path().join("nested").join("tamper-file.bin");
    let downloaded_bytes = std::fs::read(&expected_file).expect("read downloaded artifact");
    assert_eq!(downloaded_bytes, payload);

    // Verify headers reached the upstream HTTP server without forged Host.
    let requests = recorded.lock().expect("lock recorded");
    assert!(!requests.is_empty());
    assert!(requests.iter().any(|req| {
        req.headers.get("cookie").map(String::as_str) == Some("bduss=demo-session")
            && req.headers.get("user-agent").map(String::as_str) == Some("TamperMonkeyTest/2.0")
            && req.headers.get("referer").map(String::as_str) == Some("https://pan.example/share")
            && req.headers.get("host").map(String::as_str) != Some("forged.invalid")
    }));
    drop(requests);

    // tellActive / tellStopped / getGlobalStat / getOption / keys filter
    let (_, active) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "active",
            "method": "aria2.tellActive",
            "params": [format!("token:{secret}")],
        }),
    );
    assert_eq!(active["result"].as_array().expect("active array").len(), 0);

    let (_, stopped) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "stopped",
            "method": "aria2.tellStopped",
            "params": [format!("token:{secret}"), -1, 10, ["gid", "status", "completedLength"]],
        }),
    );
    let stopped_items = stopped["result"].as_array().expect("stopped array");
    assert_eq!(stopped_items.len(), 1);
    assert_eq!(stopped_items[0]["gid"], gid);
    assert_eq!(stopped_items[0]["status"], "complete");
    assert_eq!(
        stopped_items[0]["completedLength"],
        payload.len().to_string()
    );
    assert!(stopped_items[0].get("files").is_none());

    let (_, stat) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "stat",
            "method": "aria2.getGlobalStat",
            "params": [format!("token:{secret}")],
        }),
    );
    assert_eq!(stat["result"]["numActive"], "0");
    assert_eq!(stat["result"]["numWaiting"], "0");
    assert_eq!(stat["result"]["numStopped"], "1");
    assert_eq!(stat["result"]["numStoppedTotal"], "1");

    let (_, opt) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "opt",
            "method": "aria2.getOption",
            "params": [format!("token:{secret}"), gid],
        }),
    );
    assert_eq!(opt["result"]["out"], "tamper-file.bin");
    assert_eq!(opt["result"]["split"], "4");
    assert_eq!(
        opt["result"]["max-download-limit"],
        (2 * 1024 * 1024u64).to_string()
    );

    handle.stop();
    engine.shutdown_and_wait().expect("shutdown engine");
}

#[test]
fn aria2_rpc_control_batch_get_and_global_speed_limit() {
    let payload = b"hello aria2 control flow!".to_vec();
    let (file_port, _) = spawn_local_file_server(payload.clone());

    let dir = tempfile::tempdir().expect("temp dir");
    let engine = DownloadEngine::open_in_memory().expect("open engine");
    let secret = generate_aria2_rpc_secret();

    let mut handle = Aria2RpcServerHandle::start_ephemeral(
        engine.clone(),
        dir.path().to_path_buf(),
        secret.clone(),
        false,
    );
    let rpc_port = handle.listening_port().expect("rpc port");

    // 1. Add two paused tasks via pause: "true"
    let (_, add1) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "q1",
            "method": "aria2.addUri",
            "params": [
                format!("token:{secret}"),
                [format!("http://127.0.0.1:{file_port}/first.bin")],
                { "out": "first.bin", "pause": "true" }
            ],
        }),
    );
    let gid1 = add1["result"].as_str().expect("gid1").to_owned();

    let (_, add2) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "q2",
            "method": "aria2.addUri",
            "params": [
                format!("token:{secret}"),
                [format!("http://127.0.0.1:{file_port}/second.bin")],
                { "out": "second.bin", "pause": "true" }
            ],
        }),
    );
    let gid2 = add2["result"].as_str().expect("gid2").to_owned();

    // Both appear in tellWaiting with status "paused"
    let (_, waiting) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "wait",
            "method": "aria2.tellWaiting",
            "params": [format!("token:{secret}"), 0, 10],
        }),
    );
    assert_eq!(waiting["result"].as_array().expect("waiting").len(), 2);

    // 2. Unpause gid1 -> completes; remove gid2 -> transitions to "removed"
    let (_, unpaused) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "unpause",
            "method": "aria2.unpause",
            "params": [format!("token:{secret}"), gid1],
        }),
    );
    assert_eq!(unpaused["result"], gid1);
    wait_until_status(
        rpc_port,
        &secret,
        &gid1,
        "complete",
        Duration::from_secs(10),
    );

    let (_, removed) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "rm",
            "method": "aria2.remove",
            "params": [format!("token:{secret}"), gid2],
        }),
    );
    assert_eq!(removed["result"], gid2);
    wait_until_status(rpc_port, &secret, &gid2, "removed", Duration::from_secs(5));

    // 3. removeDownloadResult removes gid1 record WITHOUT deleting the downloaded file
    let (_, rm_res) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "rmres",
            "method": "aria2.removeDownloadResult",
            "params": [format!("token:{secret}"), gid1],
        }),
    );
    assert_eq!(rm_res["result"], "OK");
    assert!(
        dir.path().join("first.bin").exists(),
        "removeDownloadResult must keep the local artifact"
    );

    // 4. changeGlobalOption + getGlobalOption via GET /jsonrpc (Base64 params)
    let (_, set_opt) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "setglob",
            "method": "aria2.changeGlobalOption",
            "params": [
                format!("token:{secret}"),
                { "max-overall-download-limit": "512K" }
            ],
        }),
    );
    assert_eq!(set_opt["result"], "OK");
    assert_eq!(engine.global_speed_limit(), Some(512 * 1024));

    let params_json = serde_json::to_vec(&json!([format!("token:{secret}")])).expect("json");
    let params_b64 = base64_encode(&params_json);
    let get_reply = send_raw_http(
        rpc_port,
        format!(
            "GET /jsonrpc?method=aria2.getGlobalOption&id=get1&params={params_b64} HTTP/1.1\r\n\
             Host: 127.0.0.1:{rpc_port}\r\n\r\n"
        )
        .as_bytes(),
    );
    assert_eq!(get_reply.status, 200);
    let get_body: Value = serde_json::from_str(&get_reply.body).expect("GET json");
    assert_eq!(get_body["id"], "get1");
    assert_eq!(
        get_body["result"]["max-overall-download-limit"],
        (512 * 1024u64).to_string()
    );

    // 5. system.multicall + system.listMethods + purgeDownloadResult
    let (_, multi) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "multi",
            "method": "system.multicall",
            "params": [[
                { "methodName": "aria2.getVersion", "params": [format!("token:{secret}")] },
                { "methodName": "aria2.purgeDownloadResult", "params": [format!("token:{secret}")] },
                { "methodName": "system.listMethods", "params": [format!("token:{secret}")] },
                { "methodName": "aria2.getGlobalStat", "params": [] }
            ]],
        }),
    );
    let multi_arr = multi["result"].as_array().expect("multicall array");
    assert_eq!(multi_arr.len(), 4);
    assert_eq!(multi_arr[0][0]["version"], "1.37.0");
    assert_eq!(multi_arr[1][0], "OK");
    assert!(
        multi_arr[2][0]
            .as_array()
            .expect("methods")
            .iter()
            .any(|m| m == "aria2.addUri")
    );
    // Unauthenticated subcall without outer token must be rejected individually.
    assert_eq!(multi_arr[3]["code"], 1);

    handle.stop();
    engine.shutdown_and_wait().expect("shutdown engine");
}

#[test]
fn aria2_rpc_websocket_rpc_events_and_clean_port_release() {
    let payload = b"websocket download payload 0123456789".to_vec();
    let (file_port, _) = spawn_local_file_server(payload.clone());

    let dir = tempfile::tempdir().expect("temp dir");
    let engine = DownloadEngine::open_in_memory().expect("open engine");
    let secret = generate_aria2_rpc_secret();

    let mut handle = Aria2RpcServerHandle::start_ephemeral(
        engine.clone(),
        dir.path().to_path_buf(),
        secret.clone(),
        false,
    );
    let rpc_port = handle.listening_port().expect("rpc port");

    let mut ws = TcpStream::connect((Ipv4Addr::LOCALHOST, rpc_port)).expect("connect ws");
    ws.set_read_timeout(Some(Duration::from_secs(5)))
        .expect("ws read timeout");
    let client_key = "dGhlIHNhbXBsZSBub25jZQ==";
    let upgrade = format!(
        "GET /jsonrpc HTTP/1.1\r\n\
         Host: 127.0.0.1:{rpc_port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {client_key}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    ws.write_all(upgrade.as_bytes()).expect("send ws upgrade");
    ws.flush().expect("flush ws upgrade");

    let mut handshake_buf = Vec::new();
    let mut byte = [0u8; 1];
    while !handshake_buf.ends_with(b"\r\n\r\n") {
        ws.read_exact(&mut byte).expect("read handshake byte");
        handshake_buf.push(byte[0]);
    }
    let handshake_str = String::from_utf8(handshake_buf).expect("utf8 handshake");
    assert!(handshake_str.starts_with("HTTP/1.1 101 "));
    let expected_accept = compute_websocket_accept(client_key);
    assert!(handshake_str.contains(&format!("Sec-WebSocket-Accept: {expected_accept}")));

    // Ping -> Pong
    write_masked_ws_frame(&mut ws, 0x9, b"hi");
    let (op, pong) = read_server_ws_frame(&mut ws).expect("read pong");
    assert_eq!(op, 0xA);
    assert_eq!(pong, b"hi");

    // 1. aria2.getVersion over WebSocket (also authenticates this WS session)
    let version_req = json!({
        "jsonrpc": "2.0",
        "id": "ws-ver",
        "method": "aria2.getVersion",
        "params": [format!("token:{secret}")],
    })
    .to_string();
    write_masked_ws_frame(&mut ws, 0x1, version_req.as_bytes());
    let (op, ver_bytes) = read_server_ws_frame(&mut ws).expect("read version response");
    assert_eq!(op, 0x1);
    let ver_json: Value = serde_json::from_slice(&ver_bytes).expect("parse version json");
    assert_eq!(ver_json["id"], "ws-ver");
    assert_eq!(ver_json["result"]["version"], "1.37.0");
    let features = ver_json["result"]["enabledFeatures"]
        .as_array()
        .expect("features");
    assert!(
        !features
            .iter()
            .any(|f| f == "BitTorrent" || f == "Metalink")
    );

    // 2. aria2.addUri over WebSocket -> receive both RPC reply and aria2.onDownloadComplete push
    let add_req = json!({
        "jsonrpc": "2.0",
        "id": "ws-add",
        "method": "aria2.addUri",
        "params": [
            format!("token:{secret}"),
            [format!("http://127.0.0.1:{file_port}/ws-file.bin")],
            { "out": "ws-file.bin" }
        ],
    })
    .to_string();
    write_masked_ws_frame(&mut ws, 0x1, add_req.as_bytes());

    let mut received_gid: Option<String> = None;
    let mut saw_complete_event = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline && !(received_gid.is_some() && saw_complete_event) {
        let (frame_op, frame_bytes) = read_server_ws_frame(&mut ws).expect("read ws message");
        if frame_op != 0x1 {
            continue;
        }
        let msg: Value = serde_json::from_slice(&frame_bytes).expect("ws json");
        if msg.get("id").and_then(Value::as_str) == Some("ws-add") {
            received_gid = msg["result"].as_str().map(str::to_owned);
        } else if msg.get("method").and_then(Value::as_str) == Some("aria2.onDownloadComplete") {
            let event_gid = msg["params"][0]["gid"].as_str().map(str::to_owned);
            if event_gid.is_some() {
                if let Some(expected) = received_gid.as_deref() {
                    assert_eq!(event_gid.as_deref(), Some(expected));
                }
                saw_complete_event = true;
            }
        }
    }
    assert!(received_gid.is_some(), "expected addUri gid reply over WS");
    assert!(
        saw_complete_event,
        "expected aria2.onDownloadComplete notification over WS"
    );

    // 3. Stop server -> WS closes and port is immediately released
    handle.stop();
    assert_eq!(handle.status(), &Aria2RpcRuntimeStatus::Stopped);

    let rebind = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, rpc_port)));
    assert!(
        rebind.is_ok(),
        "port {rpc_port} must be released immediately after stop()"
    );
    drop(rebind);
    drop(ws);
    engine.shutdown_and_wait().expect("shutdown engine");
}

#[test]
fn aria2_rpc_add_uri_without_out_and_paused_enqueues_without_http_probe() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_server = Arc::clone(&hits);
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .expect("bind 404 mock server");
    let file_port = listener.local_addr().expect("mock addr").port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            hits_server.fetch_add(1, Ordering::SeqCst);
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            let _ = stream.flush();
        }
    });

    let default_dir = tempfile::tempdir().expect("default dir");
    let engine = DownloadEngine::open_in_memory().expect("open engine");
    let secret = generate_aria2_rpc_secret();
    let mut handle = Aria2RpcServerHandle::start_ephemeral(
        engine.clone(),
        default_dir.path().to_path_buf(),
        secret.clone(),
        false,
    );
    let rpc_port = handle.listening_port().expect("rpc port");

    let (_, add_resp) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "paused-no-out",
            "method": "aria2.addUri",
            "params": [
                format!("token:{secret}"),
                [format!("http://127.0.0.1:{file_port}/releases/bowel-setup-0.4.12-amd64.exe")],
                { "pause": "true" }
            ]
        }),
    );
    assert!(
        add_resp.get("error").is_none(),
        "paused aria2.addUri without out must enqueue without synchronous HTTP probe, got: {add_resp}"
    );
    let gid = add_resp["result"]
        .as_str()
        .expect("expected 32-hex gid")
        .to_owned();
    assert_eq!(gid.len(), 32);
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "paused aria2.addUri must not issue outbound HTTP requests before resume"
    );

    let (_, status_resp) = post_jsonrpc(
        rpc_port,
        &json!({
            "jsonrpc": "2.0",
            "id": "status-paused",
            "method": "aria2.tellStatus",
            "params": [format!("token:{secret}"), gid]
        }),
    );
    assert_eq!(status_resp["result"]["status"], "paused");
    let path = status_resp["result"]["files"][0]["path"]
        .as_str()
        .expect("file path");
    assert!(
        path.ends_with("bowel-setup-0.4.12-amd64.exe"),
        "expected fallback file name from URL, got: {path}"
    );

    handle.stop();
    engine.shutdown_and_wait().expect("shutdown engine");
}
