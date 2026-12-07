use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, broadcast, watch};
use uuid::Uuid;

use super::mapping::Aria2RpcContext;
use super::rpc::{self, RpcError};

pub const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
pub const MAX_REQUEST_BODY_BYTES: usize = 256 * 1024;
pub const MAX_WS_FRAME_BYTES: usize = 256 * 1024;
pub const MAX_CONCURRENT_CONNECTIONS: usize = 16;
pub const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(10);

const WS_HANDSHAKE_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

#[derive(Debug, Clone)]
pub struct TransportConfig {
    pub secret: String,
    pub allow_origin_all: bool,
}

pub async fn run_accept_loop(
    listener: TcpListener,
    ctx: Aria2RpcContext,
    config: Arc<TransportConfig>,
    ws_events: broadcast::Sender<String>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNECTIONS));
    let mut connection_tasks = tokio::task::JoinSet::new();

    loop {
        while connection_tasks.try_join_next().is_some() {}

        tokio::select! {
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                let (mut stream, peer_addr) = match accepted {
                    Ok(pair) => pair,
                    Err(error) => {
                        tracing::warn!(
                            event = "download.aria2_rpc.accept_failed",
                            error = %error,
                            "aria2 RPC accept failed"
                        );
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        continue;
                    }
                };
                if !peer_addr.ip().is_loopback() {
                    tracing::warn!(
                        event = "download.aria2_rpc.non_loopback_rejected",
                        "aria2 RPC rejected non-loopback connection"
                    );
                    drop(stream);
                    continue;
                }
                let Ok(permit) = semaphore.clone().try_acquire_owned() else {
                    let _ = write_http_response(
                        &mut stream,
                        503,
                        "Service Unavailable",
                        "text/plain; charset=utf-8",
                        b"Too many concurrent connections",
                        false,
                        false,
                    )
                    .await;
                    continue;
                };
                let conn_ctx = ctx.clone();
                let conn_config = Arc::clone(&config);
                let conn_ws_rx = ws_events.subscribe();
                let conn_shutdown = shutdown_rx.clone();
                connection_tasks.spawn(async move {
                    let _permit = permit;
                    handle_connection(stream, conn_ctx, conn_config, conn_ws_rx, conn_shutdown).await;
                });
            }
        }
    }

    // Drain active client tasks briefly so WebSocket Close frames flush cleanly.
    let drain = tokio::time::timeout(Duration::from_millis(500), async {
        while connection_tasks.join_next().await.is_some() {}
    })
    .await;
    if drain.is_err() {
        connection_tasks.abort_all();
        while connection_tasks.join_next().await.is_some() {}
    }
}

struct ParsedHttpRequest {
    method: String,
    path: String,
    query: Option<String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

enum HttpParseError {
    Closed,
    Timeout,
    HeaderTooLarge,
    BodyTooLarge,
    BadRequest(&'static str),
}

async fn handle_connection(
    mut stream: TcpStream,
    ctx: Aria2RpcContext,
    config: Arc<TransportConfig>,
    ws_rx: broadcast::Receiver<String>,
    shutdown_rx: watch::Receiver<bool>,
) {
    let correlation_id = Uuid::new_v4();
    let started_at = Instant::now();

    let request = match read_http_request(&mut stream).await {
        Ok(request) => request,
        Err(HttpParseError::Closed) => return,
        Err(HttpParseError::Timeout) => {
            let _ = write_http_response(
                &mut stream,
                408,
                "Request Timeout",
                "text/plain; charset=utf-8",
                b"Request Timeout",
                config.allow_origin_all,
                false,
            )
            .await;
            return;
        }
        Err(HttpParseError::HeaderTooLarge) => {
            let _ = write_http_response(
                &mut stream,
                431,
                "Request Header Fields Too Large",
                "text/plain; charset=utf-8",
                b"Request Header Fields Too Large",
                config.allow_origin_all,
                false,
            )
            .await;
            return;
        }
        Err(HttpParseError::BodyTooLarge) => {
            let _ = write_http_response(
                &mut stream,
                413,
                "Payload Too Large",
                "text/plain; charset=utf-8",
                b"Payload Too Large",
                config.allow_origin_all,
                false,
            )
            .await;
            return;
        }
        Err(HttpParseError::BadRequest(reason)) => {
            let _ = write_http_response(
                &mut stream,
                400,
                "Bad Request",
                "text/plain; charset=utf-8",
                reason.as_bytes(),
                config.allow_origin_all,
                false,
            )
            .await;
            return;
        }
    };

    if request.path != "/jsonrpc" {
        let _ = write_http_response(
            &mut stream,
            404,
            "Not Found",
            "text/plain; charset=utf-8",
            b"Not Found",
            config.allow_origin_all,
            false,
        )
        .await;
        return;
    }

    match request.method.as_str() {
        "OPTIONS" => {
            if config.allow_origin_all {
                let _ = write_http_response(
                    &mut stream,
                    204,
                    "No Content",
                    "text/plain; charset=utf-8",
                    b"",
                    true,
                    true,
                )
                .await;
            } else {
                let _ = write_http_response(
                    &mut stream,
                    403,
                    "Forbidden",
                    "text/plain; charset=utf-8",
                    b"CORS preflight disabled",
                    false,
                    false,
                )
                .await;
            }
            tracing::info!(
                event = "download.aria2_rpc.http_completed",
                %correlation_id,
                http_method = "OPTIONS",
                status = if config.allow_origin_all { 204 } else { 403 },
                elapsed_ms = started_at.elapsed().as_millis() as u64,
                "aria2 RPC preflight handled"
            );
        }
        "GET" if is_websocket_upgrade(&request.headers) => {
            let Some(ws_key) = request
                .headers
                .get("sec-websocket-key")
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
            else {
                let _ = write_http_response(
                    &mut stream,
                    400,
                    "Bad Request",
                    "text/plain; charset=utf-8",
                    b"Missing Sec-WebSocket-Key",
                    config.allow_origin_all,
                    false,
                )
                .await;
                return;
            };
            let accept = compute_websocket_accept(ws_key);
            let handshake = format!(
                "HTTP/1.1 101 Switching Protocols\r\n\
                 Upgrade: websocket\r\n\
                 Connection: Upgrade\r\n\
                 Sec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            if stream.write_all(handshake.as_bytes()).await.is_err()
                || stream.flush().await.is_err()
            {
                return;
            }
            tracing::info!(
                event = "download.aria2_rpc.ws_connected",
                %correlation_id,
                status = 101,
                "aria2 RPC WebSocket session established"
            );
            handle_websocket_session(stream, ctx, config, ws_rx, shutdown_rx, correlation_id).await;
        }
        "POST" => {
            let outcome =
                rpc::handle_json_payload(&ctx, &request.body, &config.secret, correlation_id);
            let (status_code, status_text, body_bytes): (u16, &str, Vec<u8>) =
                match outcome.response_json {
                    Some(json_body) => (200, "OK", json_body.into_bytes()),
                    None => (200, "OK", Vec::new()),
                };
            let _ = write_http_response(
                &mut stream,
                status_code,
                status_text,
                "application/json-rpc; charset=utf-8",
                &body_bytes,
                config.allow_origin_all,
                false,
            )
            .await;
            tracing::info!(
                event = "download.aria2_rpc.http_completed",
                %correlation_id,
                http_method = "POST",
                status = status_code,
                auth_ok = outcome.authenticated,
                error_code = outcome.error_code,
                elapsed_ms = started_at.elapsed().as_millis() as u64,
                "aria2 RPC HTTP POST completed"
            );
        }
        "GET" => {
            let query = request.query.as_deref().unwrap_or("");
            match parse_get_rpc_query(query) {
                Ok((method, id, params)) => {
                    let outcome = rpc::handle_get_rpc_request(
                        &ctx,
                        &method,
                        id,
                        params,
                        &config.secret,
                        correlation_id,
                    );
                    let body = outcome.response_json.unwrap_or_default();
                    let _ = write_http_response(
                        &mut stream,
                        200,
                        "OK",
                        "application/json-rpc; charset=utf-8",
                        body.as_bytes(),
                        config.allow_origin_all,
                        false,
                    )
                    .await;
                    tracing::info!(
                        event = "download.aria2_rpc.http_completed",
                        %correlation_id,
                        http_method = "GET",
                        status = 200,
                        auth_ok = outcome.authenticated,
                        error_code = outcome.error_code,
                        elapsed_ms = started_at.elapsed().as_millis() as u64,
                        "aria2 RPC HTTP GET completed"
                    );
                }
                Err(error) => {
                    let body = serde_json::json!({
                        "id": Value::Null,
                        "jsonrpc": "2.0",
                        "error": {
                            "code": error.code,
                            "message": error.message,
                        }
                    })
                    .to_string();
                    let _ = write_http_response(
                        &mut stream,
                        400,
                        "Bad Request",
                        "application/json-rpc; charset=utf-8",
                        body.as_bytes(),
                        config.allow_origin_all,
                        false,
                    )
                    .await;
                }
            }
        }
        _ => {
            let _ = write_http_response(
                &mut stream,
                405,
                "Method Not Allowed",
                "text/plain; charset=utf-8",
                b"Method Not Allowed",
                config.allow_origin_all,
                false,
            )
            .await;
        }
    }
}

async fn read_http_request(stream: &mut TcpStream) -> Result<ParsedHttpRequest, HttpParseError> {
    let deadline = tokio::time::Instant::now() + REQUEST_READ_TIMEOUT;
    let mut buffer = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    let header_end = loop {
        if let Some(pos) = find_header_end(&buffer) {
            break pos;
        }
        if buffer.len() > MAX_HTTP_HEADER_BYTES {
            return Err(HttpParseError::HeaderTooLarge);
        }
        let read = tokio::time::timeout_at(deadline, stream.read(&mut chunk))
            .await
            .map_err(|_| HttpParseError::Timeout)?
            .map_err(|_| HttpParseError::Closed)?;
        if read == 0 {
            return Err(HttpParseError::Closed);
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > MAX_HTTP_HEADER_BYTES + 4 && find_header_end(&buffer).is_none() {
            return Err(HttpParseError::HeaderTooLarge);
        }
    };

    if header_end > MAX_HTTP_HEADER_BYTES {
        return Err(HttpParseError::HeaderTooLarge);
    }

    let header_text = std::str::from_utf8(&buffer[..header_end])
        .map_err(|_| HttpParseError::BadRequest("Invalid UTF-8 headers"))?;
    let mut lines = header_text.split("\r\n");
    let request_line = lines
        .next()
        .ok_or(HttpParseError::BadRequest("Missing request line"))?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or(HttpParseError::BadRequest("Missing HTTP method"))?
        .to_owned();
    let target = parts
        .next()
        .ok_or(HttpParseError::BadRequest("Missing request target"))?;
    let version = parts
        .next()
        .ok_or(HttpParseError::BadRequest("Missing HTTP version"))?;
    if !version.starts_with("HTTP/1.") || parts.next().is_some() {
        return Err(HttpParseError::BadRequest("Unsupported HTTP version"));
    }

    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_owned(), Some(q.to_owned())),
        None => (target.to_owned(), None),
    };

    let mut headers = HashMap::new();
    let mut content_length: Option<usize> = None;
    let mut chunked = false;

    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(HttpParseError::BadRequest("Malformed HTTP header"));
        };
        let key = name.trim().to_ascii_lowercase();
        let val = value.trim().to_owned();
        if key == "content-length" {
            let parsed = val
                .parse::<usize>()
                .map_err(|_| HttpParseError::BadRequest("Invalid Content-Length"))?;
            if let Some(prev) = content_length
                && prev != parsed
            {
                return Err(HttpParseError::BadRequest("Conflicting Content-Length"));
            }
            content_length = Some(parsed);
        } else if key == "transfer-encoding" && val.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        }
        headers
            .entry(key)
            .and_modify(|existing: &mut String| {
                existing.push_str(", ");
                existing.push_str(&val);
            })
            .or_insert(val);
    }

    let mut remaining = buffer.split_off(header_end + 4);
    let body = if chunked {
        read_chunked_body(stream, &mut remaining, deadline).await?
    } else if let Some(expected_len) = content_length {
        if expected_len > MAX_REQUEST_BODY_BYTES {
            return Err(HttpParseError::BodyTooLarge);
        }
        if remaining.len() > expected_len {
            remaining.truncate(expected_len);
        }
        while remaining.len() < expected_len {
            let to_read = (expected_len - remaining.len()).min(chunk.len());
            let read = tokio::time::timeout_at(deadline, stream.read(&mut chunk[..to_read]))
                .await
                .map_err(|_| HttpParseError::Timeout)?
                .map_err(|_| HttpParseError::Closed)?;
            if read == 0 {
                return Err(HttpParseError::Closed);
            }
            remaining.extend_from_slice(&chunk[..read]);
        }
        remaining
    } else {
        Vec::new()
    };

    Ok(ParsedHttpRequest {
        method,
        path,
        query,
        headers,
        body,
    })
}

async fn read_chunked_body(
    stream: &mut TcpStream,
    buf: &mut Vec<u8>,
    deadline: tokio::time::Instant,
) -> Result<Vec<u8>, HttpParseError> {
    let mut decoded = Vec::new();
    let mut temp = [0u8; 2048];
    loop {
        let line_end = loop {
            if let Some(pos) = find_crlf(buf) {
                break pos;
            }
            if buf.len() > 1024 {
                return Err(HttpParseError::BadRequest("Invalid chunk header"));
            }
            let read = tokio::time::timeout_at(deadline, stream.read(&mut temp))
                .await
                .map_err(|_| HttpParseError::Timeout)?
                .map_err(|_| HttpParseError::Closed)?;
            if read == 0 {
                return Err(HttpParseError::Closed);
            }
            buf.extend_from_slice(&temp[..read]);
        };
        let size_line = std::str::from_utf8(&buf[..line_end])
            .map_err(|_| HttpParseError::BadRequest("Invalid chunk size"))?;
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let chunk_size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| HttpParseError::BadRequest("Invalid chunk size"))?;
        buf.drain(..line_end + 2);
        if chunk_size == 0 {
            break;
        }
        if decoded.len().saturating_add(chunk_size) > MAX_REQUEST_BODY_BYTES {
            return Err(HttpParseError::BodyTooLarge);
        }
        let needed = chunk_size + 2;
        while buf.len() < needed {
            let read = tokio::time::timeout_at(deadline, stream.read(&mut temp))
                .await
                .map_err(|_| HttpParseError::Timeout)?
                .map_err(|_| HttpParseError::Closed)?;
            if read == 0 {
                return Err(HttpParseError::Closed);
            }
            buf.extend_from_slice(&temp[..read]);
        }
        decoded.extend_from_slice(&buf[..chunk_size]);
        if &buf[chunk_size..chunk_size + 2] != b"\r\n" {
            return Err(HttpParseError::BadRequest("Invalid chunk terminator"));
        }
        buf.drain(..needed);
    }
    Ok(decoded)
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|window| window == b"\r\n\r\n")
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|window| window == b"\r\n")
}

fn is_websocket_upgrade(headers: &HashMap<String, String>) -> bool {
    let upgrade_ws = headers
        .get("upgrade")
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("websocket"));
    let connection_upgrade = headers.get("connection").is_some_and(|value| {
        value
            .split(',')
            .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
    });
    upgrade_ws && connection_upgrade
}

async fn write_http_response(
    stream: &mut TcpStream,
    status_code: u16,
    status_text: &str,
    content_type: &str,
    body: &[u8],
    allow_origin_all: bool,
    include_preflight_headers: bool,
) -> std::io::Result<()> {
    let mut header = format!(
        "HTTP/1.1 {status_code} {status_text}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n",
        body.len()
    );
    if allow_origin_all {
        header.push_str("Access-Control-Allow-Origin: *\r\n");
        if include_preflight_headers {
            header.push_str("Access-Control-Allow-Methods: POST, GET, OPTIONS\r\n");
            header.push_str("Access-Control-Allow-Headers: Content-Type\r\n");
            header.push_str("Access-Control-Max-Age: 86400\r\n");
        }
    }
    header.push_str("\r\n");
    stream.write_all(header.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await
}

fn parse_get_rpc_query(query: &str) -> Result<(String, Value, Vec<Value>), RpcError> {
    let mut method: Option<String> = None;
    let mut id: Value = Value::Null;
    let mut params_b64: Option<String> = None;

    for pair in query.split('&').filter(|part| !part.is_empty()) {
        let (raw_key, raw_value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = percent_decode(raw_key, true)?;
        match key.as_str() {
            "method" => method = Some(percent_decode(raw_value, true)?),
            "id" => {
                let value = percent_decode(raw_value, true)?;
                id = if let Ok(num) = value.parse::<i64>() {
                    Value::Number(num.into())
                } else {
                    Value::String(value)
                };
            }
            // Preserve literal '+' inside Base64 payloads when callers omit %2B encoding.
            "params" => params_b64 = Some(percent_decode(raw_value, false)?),
            _ => {}
        }
    }

    let method = method
        .filter(|value| !value.is_empty())
        .ok_or_else(|| RpcError::invalid_request("Missing 'method' query parameter"))?;

    let params = if let Some(encoded) = params_b64 {
        let decoded = base64_decode(&encoded)
            .ok_or_else(|| RpcError::parse_error("Invalid Base64 in 'params' query parameter"))?;
        if decoded.len() > MAX_REQUEST_BODY_BYTES {
            return Err(RpcError::invalid_request(
                "Decoded params exceed size limit",
            ));
        }
        let parsed: Value = serde_json::from_slice(&decoded)
            .map_err(|_| RpcError::parse_error("Invalid JSON in 'params' query parameter"))?;
        match parsed {
            Value::Array(items) => items,
            _ => {
                return Err(RpcError::invalid_params(
                    "Decoded 'params' must be a JSON array",
                ));
            }
        }
    } else {
        Vec::new()
    };

    Ok((method, id, params))
}

fn percent_decode(input: &str, plus_as_space: bool) -> Result<String, RpcError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' if plus_as_space => {
                out.push(b' ');
                index += 1;
            }
            b'%' => {
                if index + 2 >= bytes.len() {
                    return Err(RpcError::parse_error("Malformed percent-encoding"));
                }
                let hi = hex_nibble(bytes[index + 1])
                    .ok_or_else(|| RpcError::parse_error("Malformed percent-encoding"))?;
                let lo = hex_nibble(bytes[index + 2])
                    .ok_or_else(|| RpcError::parse_error("Malformed percent-encoding"))?;
                out.push((hi << 4) | lo);
                index += 3;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| RpcError::parse_error("Query parameter is not valid UTF-8"))
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

// ============================================================================
// RFC 6455 WebSocket session
// ============================================================================

#[derive(Debug)]
enum WsFrame {
    Text(Vec<u8>),
    Binary,
    Ping(Vec<u8>),
    Pong,
    Close,
}

enum WsReadError {
    Closed,
    MessageTooBig,
    ProtocolError,
}

async fn handle_websocket_session(
    mut stream: TcpStream,
    ctx: Aria2RpcContext,
    config: Arc<TransportConfig>,
    mut ws_rx: broadcast::Receiver<String>,
    mut shutdown_rx: watch::Receiver<bool>,
    session_correlation_id: Uuid,
) {
    let mut authenticated = false;

    loop {
        tokio::select! {
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    let _ = write_ws_frame(&mut stream, 0x8, &1001u16.to_be_bytes()).await;
                    break;
                }
            }
            event = ws_rx.recv() => {
                match event {
                    Ok(notification_json) => {
                        if authenticated
                            && write_ws_frame(&mut stream, 0x1, notification_json.as_bytes())
                                .await
                                .is_err()
                        {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => {
                        let _ = write_ws_frame(&mut stream, 0x8, &1001u16.to_be_bytes()).await;
                        break;
                    }
                }
            }
            frame = read_ws_message(&mut stream) => {
                match frame {
                    Ok(WsFrame::Text(payload)) => {
                        let call_id = Uuid::new_v4();
                        let outcome = rpc::handle_json_payload(&ctx, &payload, &config.secret, call_id);
                        if outcome.authenticated {
                            authenticated = true;
                        }
                        if let Some(response_json) = outcome.response_json
                            && write_ws_frame(&mut stream, 0x1, response_json.as_bytes())
                                .await
                                .is_err()
                        {
                            break;
                        }
                    }
                    Ok(WsFrame::Binary) => {
                        let _ = write_ws_frame(&mut stream, 0x8, &1003u16.to_be_bytes()).await;
                        break;
                    }
                    Ok(WsFrame::Ping(payload)) => {
                        if write_ws_frame(&mut stream, 0xA, &payload).await.is_err() {
                            break;
                        }
                    }
                    Ok(WsFrame::Pong) => {}
                    Ok(WsFrame::Close) => {
                        let _ = write_ws_frame(&mut stream, 0x8, &1000u16.to_be_bytes()).await;
                        break;
                    }
                    Err(WsReadError::MessageTooBig) => {
                        let _ = write_ws_frame(&mut stream, 0x8, &1009u16.to_be_bytes()).await;
                        break;
                    }
                    Err(WsReadError::ProtocolError) => {
                        let _ = write_ws_frame(&mut stream, 0x8, &1002u16.to_be_bytes()).await;
                        break;
                    }
                    Err(WsReadError::Closed) => break,
                }
            }
        }
    }

    tracing::info!(
        event = "download.aria2_rpc.ws_closed",
        correlation_id = %session_correlation_id,
        "aria2 RPC WebSocket session closed"
    );
}

async fn read_ws_message(stream: &mut TcpStream) -> Result<WsFrame, WsReadError> {
    let mut fragmented_opcode: Option<u8> = None;
    let mut assembled = Vec::new();

    loop {
        let mut header = [0u8; 2];
        stream
            .read_exact(&mut header)
            .await
            .map_err(|_| WsReadError::Closed)?;

        let fin = (header[0] & 0x80) != 0;
        let rsv = header[0] & 0x70;
        let opcode = header[0] & 0x0F;
        let masked = (header[1] & 0x80) != 0;
        let len_code = header[1] & 0x7F;

        if rsv != 0 || !masked {
            return Err(WsReadError::ProtocolError);
        }

        let payload_len: usize = match len_code {
            0..=125 => usize::from(len_code),
            126 => {
                let mut ext = [0u8; 2];
                stream
                    .read_exact(&mut ext)
                    .await
                    .map_err(|_| WsReadError::Closed)?;
                usize::from(u16::from_be_bytes(ext))
            }
            127 => {
                let mut ext = [0u8; 8];
                stream
                    .read_exact(&mut ext)
                    .await
                    .map_err(|_| WsReadError::Closed)?;
                let len = u64::from_be_bytes(ext);
                usize::try_from(len).map_err(|_| WsReadError::MessageTooBig)?
            }
            _ => unreachable!(),
        };

        let is_control = opcode >= 0x8;
        if is_control && (!fin || payload_len > 125) {
            return Err(WsReadError::ProtocolError);
        }
        if payload_len > MAX_WS_FRAME_BYTES
            || assembled.len().saturating_add(payload_len) > MAX_WS_FRAME_BYTES
        {
            return Err(WsReadError::MessageTooBig);
        }

        let mut mask_key = [0u8; 4];
        stream
            .read_exact(&mut mask_key)
            .await
            .map_err(|_| WsReadError::Closed)?;

        let mut payload = vec![0u8; payload_len];
        if payload_len > 0 {
            stream
                .read_exact(&mut payload)
                .await
                .map_err(|_| WsReadError::Closed)?;
            for (index, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask_key[index & 3];
            }
        }

        match opcode {
            0x8 => return Ok(WsFrame::Close),
            0x9 => return Ok(WsFrame::Ping(payload)),
            0xA => return Ok(WsFrame::Pong),
            0x1 | 0x2 => {
                if fragmented_opcode.is_some() {
                    return Err(WsReadError::ProtocolError);
                }
                if fin {
                    return Ok(if opcode == 0x1 {
                        WsFrame::Text(payload)
                    } else {
                        WsFrame::Binary
                    });
                }
                fragmented_opcode = Some(opcode);
                assembled = payload;
            }
            0x0 => {
                let Some(start_opcode) = fragmented_opcode else {
                    return Err(WsReadError::ProtocolError);
                };
                assembled.extend_from_slice(&payload);
                if fin {
                    return Ok(if start_opcode == 0x1 {
                        WsFrame::Text(assembled)
                    } else {
                        WsFrame::Binary
                    });
                }
            }
            _ => return Err(WsReadError::ProtocolError),
        }
    }
}

async fn write_ws_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut header = Vec::with_capacity(10);
    header.push(0x80 | (opcode & 0x0F));
    let len = payload.len();
    if len <= 125 {
        header.push(len as u8);
    } else if len <= u16::MAX as usize {
        header.push(126);
        header.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        header.push(127);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    stream.write_all(&header).await?;
    if !payload.is_empty() {
        stream.write_all(payload).await?;
    }
    stream.flush().await
}

// ============================================================================
// Pure-Rust RFC 6455 Sec-WebSocket-Accept (SHA-1 + Base64, zero unsafe_code)
// ============================================================================

pub fn compute_websocket_accept(sec_websocket_key: &str) -> String {
    let mut input = Vec::with_capacity(sec_websocket_key.len() + WS_HANDSHAKE_GUID.len());
    input.extend_from_slice(sec_websocket_key.trim().as_bytes());
    input.extend_from_slice(WS_HANDSHAKE_GUID.as_bytes());
    let digest = sha1_digest(&input);
    base64_encode(&digest)
}

fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in padded.chunks_exact(64) {
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Decodes standard (`+/`) or URL-safe (`-_`) Base64 with or without `=` padding.
pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let cleaned = input
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect::<Vec<_>>();
    if cleaned.is_empty() {
        return Some(Vec::new());
    }
    let unpadded_len = cleaned.iter().take_while(|&&byte| byte != b'=').count();
    if unpadded_len % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(cleaned.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    let mut saw_pad = false;

    for byte in cleaned {
        if byte == b'=' {
            saw_pad = true;
            continue;
        }
        if saw_pad {
            return None;
        }
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}
