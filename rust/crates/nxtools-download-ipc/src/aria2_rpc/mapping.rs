use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use nxtools_download::{
    DOWNLOAD_COMMAND_PROTOCOL_VERSION, DownloadCommand, DownloadCommandEnvelope,
    DownloadCommandOutcome, DownloadEngine, DownloadEngineTask, DownloadRequest,
    DownloadRequestHeader, DownloadStatus, DownloadSubmitMode, DownloadTaskAction, DownloadTaskId,
    MAX_DEFAULT_HEADER_COUNT, RequestOrigin, is_download_transport_owned_header,
    is_valid_windows_file_name,
};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::rpc::RpcError;

pub const SUPPORTED_METHODS: &[&str] = &[
    "aria2.addUri",
    "aria2.pause",
    "aria2.forcePause",
    "aria2.pauseAll",
    "aria2.forcePauseAll",
    "aria2.unpause",
    "aria2.unpauseAll",
    "aria2.remove",
    "aria2.forceRemove",
    "aria2.removeDownloadResult",
    "aria2.purgeDownloadResult",
    "aria2.changeGlobalOption",
    "aria2.getVersion",
    "aria2.getGlobalStat",
    "aria2.tellStatus",
    "aria2.tellActive",
    "aria2.tellWaiting",
    "aria2.tellStopped",
    "aria2.getOption",
    "aria2.getGlobalOption",
    "system.multicall",
    "system.listMethods",
];

#[derive(Debug, Clone, Copy, Default)]
pub struct LiveTransferMetrics {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub bytes_per_second: u64,
    pub active_connections: u16,
}

#[derive(Clone)]
pub struct Aria2RpcContext {
    pub engine: DownloadEngine,
    pub default_directory: Arc<RwLock<PathBuf>>,
    pub live_metrics: Arc<Mutex<HashMap<DownloadTaskId, LiveTransferMetrics>>>,
}

impl Aria2RpcContext {
    pub fn new(engine: DownloadEngine, default_directory: PathBuf) -> Self {
        Self {
            engine,
            default_directory: Arc::new(RwLock::new(default_directory)),
            live_metrics: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn default_directory(&self) -> PathBuf {
        self.default_directory
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn set_default_directory(&self, directory: PathBuf) {
        *self
            .default_directory
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = directory;
    }

    pub fn update_live_progress(
        &self,
        task_id: DownloadTaskId,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        bytes_per_second: u64,
        active_connections: u16,
    ) {
        let mut metrics = self
            .live_metrics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        metrics.insert(
            task_id,
            LiveTransferMetrics {
                downloaded_bytes,
                total_bytes,
                bytes_per_second,
                active_connections,
            },
        );
    }

    pub fn clear_live_progress(&self, task_id: DownloadTaskId) {
        let mut metrics = self
            .live_metrics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        metrics.remove(&task_id);
    }

    fn live_metrics_snapshot(&self) -> HashMap<DownloadTaskId, LiveTransferMetrics> {
        self.live_metrics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

pub fn encode_gid(task_id: DownloadTaskId) -> String {
    task_id.as_uuid().simple().to_string()
}

pub fn decode_gid(gid: &str) -> Result<DownloadTaskId, RpcError> {
    if gid.len() != 32 || !gid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(RpcError::invalid_params("Invalid GID format"));
    }
    let uuid = Uuid::parse_str(gid).map_err(|_| RpcError::invalid_params("Invalid GID format"))?;
    Ok(DownloadTaskId::from_uuid(uuid))
}

pub fn dispatch_method(
    ctx: &Aria2RpcContext,
    method: &str,
    params: &[Value],
    correlation_id: Uuid,
) -> Result<Value, RpcError> {
    match method {
        "aria2.addUri" => handle_add_uri(ctx, params, correlation_id),
        "aria2.addTorrent" | "aria2.addMetalink" => Err(RpcError::rejected(
            "BitTorrent / Metalink is not supported by NxTools",
        )),
        "aria2.pause" | "aria2.forcePause" => handle_pause(ctx, params, correlation_id),
        "aria2.pauseAll" | "aria2.forcePauseAll" => handle_pause_all(ctx, params, correlation_id),
        "aria2.unpause" => handle_unpause(ctx, params, correlation_id),
        "aria2.unpauseAll" => handle_unpause_all(ctx, params, correlation_id),
        "aria2.remove" | "aria2.forceRemove" => handle_remove(ctx, params, correlation_id),
        "aria2.removeDownloadResult" => handle_remove_download_result(ctx, params, correlation_id),
        "aria2.purgeDownloadResult" => handle_purge_download_result(ctx, params, correlation_id),
        "aria2.changeGlobalOption" => handle_change_global_option(ctx, params, correlation_id),
        "aria2.getVersion" => handle_get_version(params),
        "aria2.getGlobalStat" => handle_get_global_stat(ctx, params),
        "aria2.tellStatus" => handle_tell_status(ctx, params),
        "aria2.tellActive" => handle_tell_active(ctx, params),
        "aria2.tellWaiting" => handle_tell_waiting(ctx, params),
        "aria2.tellStopped" => handle_tell_stopped(ctx, params),
        "aria2.getOption" => handle_get_option(ctx, params),
        "aria2.getGlobalOption" => handle_get_global_option(ctx, params),
        "system.listMethods" => {
            if !params.is_empty() {
                return Err(RpcError::invalid_params(
                    "system.listMethods takes no extra parameters",
                ));
            }
            Ok(Value::Array(
                SUPPORTED_METHODS
                    .iter()
                    .map(|name| Value::String((*name).to_owned()))
                    .collect(),
            ))
        }
        _ => Err(RpcError::method_not_found(method)),
    }
}

fn send_engine_command(
    engine: &DownloadEngine,
    correlation_id: Uuid,
    command: DownloadCommand,
) -> Result<DownloadCommandOutcome, RpcError> {
    let envelope = DownloadCommandEnvelope {
        protocol_version: DOWNLOAD_COMMAND_PROTOCOL_VERSION,
        request_id: correlation_id,
        origin: RequestOrigin::Cli,
        command,
    };
    let result = engine.handle_command(envelope);
    match result.outcome {
        DownloadCommandOutcome::Rejected { fault } => Err(RpcError::rejected(fault.message)),
        outcome => Ok(outcome),
    }
}

fn handle_add_uri(
    ctx: &Aria2RpcContext,
    params: &[Value],
    correlation_id: Uuid,
) -> Result<Value, RpcError> {
    if params.is_empty() || params.len() > 3 {
        return Err(RpcError::invalid_params(
            "aria2.addUri expects (uris[, options[, position]])",
        ));
    }

    let uris = params[0]
        .as_array()
        .ok_or_else(|| RpcError::invalid_params("uris must be an array of strings"))?;
    let source_url = select_first_valid_http_uri(uris)?;

    let options = match params.get(1) {
        None | Some(Value::Null) => None,
        Some(Value::Object(map)) => Some(map),
        Some(_) => {
            return Err(RpcError::invalid_params(
                "options must be a JSON object when provided",
            ));
        }
    };

    if let Some(position) = params.get(2)
        && !position.is_null()
        && position.as_u64().is_none()
    {
        return Err(RpcError::invalid_params(
            "position must be a non-negative integer",
        ));
    }

    let (request, mode) = build_download_request(source_url, &ctx.default_directory(), options)?;
    let outcome = send_engine_command(
        &ctx.engine,
        correlation_id,
        DownloadCommand::Submit {
            request,
            mode,
            idempotency_key: None,
        },
    )?;

    match outcome {
        DownloadCommandOutcome::Accepted {
            task_id: Some(task_id),
        } => Ok(Value::String(encode_gid(task_id))),
        _ => Err(RpcError::rejected(
            "Download engine did not return a task ID",
        )),
    }
}

fn select_first_valid_http_uri(uris: &[Value]) -> Result<String, RpcError> {
    if uris.is_empty() {
        return Err(RpcError::invalid_params("uris must not be empty"));
    }
    for entry in uris {
        let Some(raw) = entry.as_str() else {
            return Err(RpcError::invalid_params("each URI must be a string"));
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(parsed) = url::Url::parse(trimmed)
            && matches!(parsed.scheme(), "http" | "https")
            && parsed.host_str().is_some()
        {
            return Ok(trimmed.to_owned());
        }
    }
    Err(RpcError::invalid_params(
        "No supported http:// or https:// URI provided",
    ))
}

fn build_download_request(
    source_url: String,
    default_directory: &Path,
    options: Option<&Map<String, Value>>,
) -> Result<(DownloadRequest, DownloadSubmitMode), RpcError> {
    let mut save_directory = default_directory.to_path_buf();
    let mut save_directory_explicit = false;
    let mut file_name: Option<String> = None;
    let mut headers: Vec<DownloadRequestHeader> = Vec::new();
    let mut cookie: Option<String> = None;
    let mut referrer: Option<String> = None;
    let mut split_limit: Option<u16> = None;
    let mut max_conn_limit: Option<u16> = None;
    let mut speed_limit_bytes_per_second: Option<u64> = None;
    let mut mode = DownloadSubmitMode::StartNow;

    if let Some(opts) = options {
        if let Some(dir_val) = opts.get("dir").filter(|value| !value.is_null()) {
            let dir_str = dir_val
                .as_str()
                .ok_or_else(|| RpcError::invalid_params("dir must be a string"))?
                .trim();
            if !dir_str.is_empty() {
                save_directory = validate_absolute_directory(dir_str)?;
                save_directory_explicit = true;
            }
        }

        if let Some(out_val) = opts.get("out").filter(|value| !value.is_null()) {
            let out_str = out_val
                .as_str()
                .ok_or_else(|| RpcError::invalid_params("out must be a string"))?
                .trim();
            if !out_str.is_empty() {
                let (subdirs, leaf_name) = validate_relative_out_path(out_str)?;
                if !subdirs.is_empty() {
                    for segment in subdirs {
                        save_directory.push(segment);
                    }
                    save_directory_explicit = true;
                }
                file_name = Some(leaf_name);
            }
        }

        if let Some(header_val) = opts.get("header").filter(|value| !value.is_null()) {
            apply_aria2_headers(header_val, &mut headers, &mut cookie, &mut referrer)?;
        }

        if let Some(referer_val) = opts.get("referer").filter(|value| !value.is_null()) {
            let referer_str = referer_val
                .as_str()
                .ok_or_else(|| RpcError::invalid_params("referer must be a string"))?
                .trim();
            if !referer_str.is_empty() && referrer.is_none() {
                if referer_str.contains(['\r', '\n', '\0']) {
                    return Err(RpcError::invalid_params(
                        "referer contains invalid characters",
                    ));
                }
                referrer = Some(referer_str.to_owned());
            }
        }

        if let Some(ua_val) = opts.get("user-agent").filter(|value| !value.is_null()) {
            let ua_str = ua_val
                .as_str()
                .ok_or_else(|| RpcError::invalid_params("user-agent must be a string"))?
                .trim();
            if !ua_str.is_empty()
                && !headers
                    .iter()
                    .any(|header| header.name.eq_ignore_ascii_case("user-agent"))
            {
                if ua_str.contains(['\r', '\n', '\0']) {
                    return Err(RpcError::invalid_params(
                        "user-agent contains invalid characters",
                    ));
                }
                if headers.len() >= MAX_DEFAULT_HEADER_COUNT {
                    return Err(RpcError::invalid_params("Too many custom request headers"));
                }
                headers.push(DownloadRequestHeader {
                    name: "User-Agent".into(),
                    value: ua_str.to_owned(),
                });
            }
        }

        if let Some(split_val) = opts.get("split").filter(|value| !value.is_null()) {
            split_limit = Some(parse_aria2_connection_limit(split_val, "split")?);
        }

        if let Some(conn_val) = opts
            .get("max-connection-per-server")
            .filter(|value| !value.is_null())
        {
            max_conn_limit = Some(parse_aria2_connection_limit(
                conn_val,
                "max-connection-per-server",
            )?);
        }

        if let Some(limit_val) = opts
            .get("max-download-limit")
            .filter(|value| !value.is_null())
        {
            let bytes = parse_aria2_byte_size(limit_val, "max-download-limit")?;
            speed_limit_bytes_per_second = (bytes > 0).then_some(bytes);
        }

        if let Some(pause_val) = opts.get("pause").filter(|value| !value.is_null())
            && parse_aria2_bool(pause_val, "pause")?
        {
            mode = DownloadSubmitMode::QueueOnly;
        }
    }

    if save_directory.as_os_str().is_empty() {
        return Err(RpcError::invalid_params(
            "Download save directory is not configured",
        ));
    }

    let connection_limit = match (split_limit, max_conn_limit) {
        (Some(split), Some(max_conn)) => Some(split.min(max_conn).clamp(1, 64)),
        (Some(limit), None) | (None, Some(limit)) => Some(limit.clamp(1, 64)),
        (None, None) => None,
    };

    let file_name = file_name.or_else(|| Some(fallback_file_name_from_source_url(&source_url)));

    let request = DownloadRequest {
        source_url,
        save_directory,
        save_directory_explicit,
        file_name,
        headers,
        cookie,
        referrer,
        source_page: None,
        certificate_policy: Default::default(),
        route_override: Default::default(),
        connection_limit,
        speed_limit_bytes_per_second,
        expected_total_bytes: None,
        scheduled_at_unix_ms: None,
        adaptive_segment_policy: None,
        media: None,
        category_id: None,
        category_name: None,
        duplicate_strategy: Default::default(),
    };
    request
        .validate()
        .map_err(|error| RpcError::invalid_params(error.to_string()))?;

    Ok((request, mode))
}

fn validate_absolute_directory(raw: &str) -> Result<PathBuf, RpcError> {
    if raw.contains('\0') {
        return Err(RpcError::invalid_params("dir contains a NUL byte"));
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err(RpcError::invalid_params("dir must be an absolute path"));
    }
    for component in path.components() {
        if matches!(component, Component::ParentDir) {
            return Err(RpcError::invalid_params(
                "dir must not contain parent directory traversal",
            ));
        }
    }
    Ok(path.to_path_buf())
}

fn validate_relative_out_path(raw: &str) -> Result<(Vec<String>, String), RpcError> {
    if raw.contains('\0') {
        return Err(RpcError::invalid_params("out contains a NUL byte"));
    }
    if raw.starts_with('/') || raw.starts_with('\\') || raw.contains(':') {
        return Err(RpcError::invalid_params(
            "out must be a safe relative path without drive letters or leading slashes",
        ));
    }
    let parts = raw.split(['/', '\\']).collect::<Vec<_>>();
    if parts.is_empty() {
        return Err(RpcError::invalid_params("out must not be empty"));
    }
    let mut validated = Vec::with_capacity(parts.len());
    for part in parts {
        if part.is_empty() || part == "." || part == ".." || !is_valid_windows_file_name(part) {
            return Err(RpcError::invalid_params(
                "out contains an invalid path component or unsafe file name",
            ));
        }
        validated.push(part.to_owned());
    }
    let leaf = validated
        .pop()
        .ok_or_else(|| RpcError::invalid_params("out must specify a file name"))?;
    Ok((validated, leaf))
}

fn fallback_file_name_from_source_url(source_url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(source_url)
        && let Some(segment) = parsed
            .path_segments()
            .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
    {
        let decoded = percent_decode_utf8(segment);
        let candidate = decoded.as_deref().unwrap_or(segment).trim();
        if !candidate.is_empty() && is_valid_windows_file_name(candidate) {
            return candidate.to_owned();
        }
        let raw = segment.trim();
        if !raw.is_empty() && is_valid_windows_file_name(raw) {
            return raw.to_owned();
        }
    }
    "download.bin".to_owned()
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn apply_aria2_headers(
    header_val: &Value,
    headers: &mut Vec<DownloadRequestHeader>,
    cookie: &mut Option<String>,
    referrer: &mut Option<String>,
) -> Result<(), RpcError> {
    let mut raw_lines: Vec<&str> = Vec::new();
    match header_val {
        Value::String(text) => {
            for line in text.split('\n') {
                let line = line.trim_end_matches('\r').trim();
                if !line.is_empty() {
                    raw_lines.push(line);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                let text = item
                    .as_str()
                    .ok_or_else(|| RpcError::invalid_params("header entries must be strings"))?;
                for line in text.split('\n') {
                    let line = line.trim_end_matches('\r').trim();
                    if !line.is_empty() {
                        raw_lines.push(line);
                    }
                }
            }
        }
        _ => {
            return Err(RpcError::invalid_params(
                "header must be a string or an array of strings",
            ));
        }
    }

    for line in raw_lines {
        let Some((name, value)) = line.split_once(':') else {
            return Err(RpcError::invalid_params(
                "header lines must follow 'Name: Value' format",
            ));
        };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty()
            || name
                .bytes()
                .any(|byte| byte <= 0x20 || byte >= 0x7f || byte == b':')
            || value.contains(['\r', '\n', '\0'])
        {
            return Err(RpcError::invalid_params("header contains invalid syntax"));
        }

        if name.eq_ignore_ascii_case("cookie") {
            match cookie {
                Some(existing) if !existing.is_empty() => {
                    existing.push_str("; ");
                    existing.push_str(value);
                }
                _ => *cookie = Some(value.to_owned()),
            }
            continue;
        }
        if name.eq_ignore_ascii_case("referer") {
            *referrer = Some(value.to_owned());
            continue;
        }
        if is_download_transport_owned_header(name) {
            continue;
        }
        if let Some(existing) = headers
            .iter_mut()
            .find(|header| header.name.eq_ignore_ascii_case(name))
        {
            existing.value = value.to_owned();
        } else {
            if headers.len() >= MAX_DEFAULT_HEADER_COUNT {
                return Err(RpcError::invalid_params("Too many custom request headers"));
            }
            headers.push(DownloadRequestHeader {
                name: name.to_owned(),
                value: value.to_owned(),
            });
        }
    }
    Ok(())
}

fn parse_aria2_connection_limit(value: &Value, field: &str) -> Result<u16, RpcError> {
    let parsed = match value {
        Value::Number(num) => num.as_u64().ok_or_else(|| {
            RpcError::invalid_params(format!("{field} must be a positive integer"))
        })?,
        Value::String(text) => text
            .trim()
            .parse::<u64>()
            .map_err(|_| RpcError::invalid_params(format!("{field} must be a positive integer")))?,
        _ => {
            return Err(RpcError::invalid_params(format!(
                "{field} must be a positive integer"
            )));
        }
    };
    if parsed == 0 {
        return Err(RpcError::invalid_params(format!(
            "{field} must be greater than zero"
        )));
    }
    Ok(parsed.clamp(1, 64) as u16)
}

pub fn parse_aria2_byte_size(value: &Value, field: &str) -> Result<u64, RpcError> {
    match value {
        Value::Number(num) => num.as_u64().ok_or_else(|| {
            RpcError::invalid_params(format!("{field} must be a non-negative byte size"))
        }),
        Value::String(raw) => {
            let text = raw.trim();
            if text.is_empty() {
                return Err(RpcError::invalid_params(format!(
                    "{field} must not be empty"
                )));
            }
            let lower = text.to_ascii_lowercase();
            let (digits, multiplier) = if let Some(prefix) = lower.strip_suffix("kib") {
                (prefix, 1024u64)
            } else if let Some(prefix) = lower.strip_suffix("mib") {
                (prefix, 1024u64 * 1024)
            } else if let Some(prefix) = lower.strip_suffix("gib") {
                (prefix, 1024u64 * 1024 * 1024)
            } else if let Some(prefix) = lower.strip_suffix('k') {
                (prefix, 1024u64)
            } else if let Some(prefix) = lower.strip_suffix('m') {
                (prefix, 1024u64 * 1024)
            } else if let Some(prefix) = lower.strip_suffix('g') {
                (prefix, 1024u64 * 1024 * 1024)
            } else {
                (lower.as_str(), 1u64)
            };
            let number = digits
                .trim()
                .parse::<u64>()
                .map_err(|_| RpcError::invalid_params(format!("Invalid byte size for {field}")))?;
            number
                .checked_mul(multiplier)
                .ok_or_else(|| RpcError::invalid_params(format!("Byte size overflow for {field}")))
        }
        _ => Err(RpcError::invalid_params(format!(
            "{field} must be a non-negative integer or size string"
        ))),
    }
}

fn parse_aria2_bool(value: &Value, field: &str) -> Result<bool, RpcError> {
    match value {
        Value::Bool(flag) => Ok(*flag),
        Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(RpcError::invalid_params(format!(
                "{field} must be 'true' or 'false'"
            ))),
        },
        _ => Err(RpcError::invalid_params(format!(
            "{field} must be a boolean or 'true'/'false'"
        ))),
    }
}

fn require_single_gid(
    params: &[Value],
    method: &str,
) -> Result<(DownloadTaskId, String), RpcError> {
    if params.len() != 1 {
        return Err(RpcError::invalid_params(format!(
            "{method} expects exactly 1 parameter (gid)"
        )));
    }
    let gid = params[0]
        .as_str()
        .ok_or_else(|| RpcError::invalid_params("gid must be a string"))?;
    let task_id = decode_gid(gid)?;
    Ok((task_id, encode_gid(task_id)))
}

fn handle_pause(
    ctx: &Aria2RpcContext,
    params: &[Value],
    correlation_id: Uuid,
) -> Result<Value, RpcError> {
    let (task_id, gid) = require_single_gid(params, "aria2.pause")?;
    send_engine_command(
        &ctx.engine,
        correlation_id,
        DownloadCommand::Task {
            task_id,
            action: DownloadTaskAction::Pause,
        },
    )?;
    Ok(Value::String(gid))
}

fn handle_pause_all(
    ctx: &Aria2RpcContext,
    params: &[Value],
    correlation_id: Uuid,
) -> Result<Value, RpcError> {
    if !params.is_empty() {
        return Err(RpcError::invalid_params(
            "aria2.pauseAll takes no extra parameters",
        ));
    }
    let tasks = ctx
        .engine
        .tasks()
        .map_err(|error| RpcError::rejected(error.to_string()))?;
    for task in tasks {
        let should_pause = matches!(
            task.task.status(),
            DownloadStatus::Probing | DownloadStatus::Waiting | DownloadStatus::Downloading
        ) || (matches!(task.task.status(), DownloadStatus::Created)
            && task.queue_eligible);
        if should_pause {
            let _ = send_engine_command(
                &ctx.engine,
                correlation_id,
                DownloadCommand::Task {
                    task_id: task.task.id(),
                    action: DownloadTaskAction::Pause,
                },
            );
        }
    }
    Ok(Value::String("OK".into()))
}

fn handle_unpause(
    ctx: &Aria2RpcContext,
    params: &[Value],
    correlation_id: Uuid,
) -> Result<Value, RpcError> {
    let (task_id, gid) = require_single_gid(params, "aria2.unpause")?;
    send_engine_command(
        &ctx.engine,
        correlation_id,
        DownloadCommand::Task {
            task_id,
            action: DownloadTaskAction::Resume,
        },
    )?;
    Ok(Value::String(gid))
}

fn handle_unpause_all(
    ctx: &Aria2RpcContext,
    params: &[Value],
    correlation_id: Uuid,
) -> Result<Value, RpcError> {
    if !params.is_empty() {
        return Err(RpcError::invalid_params(
            "aria2.unpauseAll takes no extra parameters",
        ));
    }
    let tasks = ctx
        .engine
        .tasks()
        .map_err(|error| RpcError::rejected(error.to_string()))?;
    for task in tasks {
        let is_paused = task.task.status() == DownloadStatus::Paused
            || (task.task.status() == DownloadStatus::Created && !task.queue_eligible);
        if is_paused {
            let _ = send_engine_command(
                &ctx.engine,
                correlation_id,
                DownloadCommand::Task {
                    task_id: task.task.id(),
                    action: DownloadTaskAction::Resume,
                },
            );
        }
    }
    Ok(Value::String("OK".into()))
}

fn handle_remove(
    ctx: &Aria2RpcContext,
    params: &[Value],
    correlation_id: Uuid,
) -> Result<Value, RpcError> {
    let (task_id, gid) = require_single_gid(params, "aria2.remove")?;
    send_engine_command(
        &ctx.engine,
        correlation_id,
        DownloadCommand::Task {
            task_id,
            action: DownloadTaskAction::Cancel,
        },
    )?;
    Ok(Value::String(gid))
}

fn handle_remove_download_result(
    ctx: &Aria2RpcContext,
    params: &[Value],
    correlation_id: Uuid,
) -> Result<Value, RpcError> {
    let (task_id, gid) = require_single_gid(params, "aria2.removeDownloadResult")?;
    let Some(task) = ctx
        .engine
        .task(task_id)
        .map_err(|error| RpcError::rejected(error.to_string()))?
    else {
        return Err(RpcError::rejected(format!("GID#{gid} is not found")));
    };
    if !is_stopped_status(task.task.status()) {
        return Err(RpcError::rejected(format!(
            "GID#{gid} is not a stopped download result"
        )));
    }
    send_engine_command(
        &ctx.engine,
        correlation_id,
        DownloadCommand::Task {
            task_id,
            action: DownloadTaskAction::Remove {
                delete_artifact: false,
            },
        },
    )?;
    ctx.clear_live_progress(task_id);
    Ok(Value::String("OK".into()))
}

fn handle_purge_download_result(
    ctx: &Aria2RpcContext,
    params: &[Value],
    correlation_id: Uuid,
) -> Result<Value, RpcError> {
    if !params.is_empty() {
        return Err(RpcError::invalid_params(
            "aria2.purgeDownloadResult takes no extra parameters",
        ));
    }
    let tasks = ctx
        .engine
        .tasks()
        .map_err(|error| RpcError::rejected(error.to_string()))?;
    for task in tasks {
        if is_stopped_status(task.task.status()) {
            let task_id = task.task.id();
            let _ = send_engine_command(
                &ctx.engine,
                correlation_id,
                DownloadCommand::Task {
                    task_id,
                    action: DownloadTaskAction::Remove {
                        delete_artifact: false,
                    },
                },
            );
            ctx.clear_live_progress(task_id);
        }
    }
    Ok(Value::String("OK".into()))
}

fn handle_change_global_option(
    ctx: &Aria2RpcContext,
    params: &[Value],
    correlation_id: Uuid,
) -> Result<Value, RpcError> {
    if params.len() != 1 {
        return Err(RpcError::invalid_params(
            "aria2.changeGlobalOption expects 1 options object",
        ));
    }
    let options = params[0]
        .as_object()
        .ok_or_else(|| RpcError::invalid_params("options must be a JSON object"))?;

    if let Some(limit_val) = options
        .get("max-overall-download-limit")
        .filter(|value| !value.is_null())
    {
        let bytes = parse_aria2_byte_size(limit_val, "max-overall-download-limit")?;
        let limit = (bytes > 0).then_some(bytes);
        send_engine_command(
            &ctx.engine,
            correlation_id,
            DownloadCommand::SetGlobalSpeedLimit {
                bytes_per_second: limit,
            },
        )?;
    }

    Ok(Value::String("OK".into()))
}

fn handle_get_version(params: &[Value]) -> Result<Value, RpcError> {
    if !params.is_empty() {
        return Err(RpcError::invalid_params(
            "aria2.getVersion takes no extra parameters",
        ));
    }
    Ok(json!({
        "version": "1.37.0",
        "enabledFeatures": ["HTTPS", "Async DNS"],
    }))
}

fn handle_get_global_stat(ctx: &Aria2RpcContext, params: &[Value]) -> Result<Value, RpcError> {
    if !params.is_empty() {
        return Err(RpcError::invalid_params(
            "aria2.getGlobalStat takes no extra parameters",
        ));
    }
    let tasks = ctx
        .engine
        .tasks()
        .map_err(|error| RpcError::rejected(error.to_string()))?;
    let live = ctx.live_metrics_snapshot();

    let mut num_active: u64 = 0;
    let mut num_waiting: u64 = 0;
    let mut num_stopped: u64 = 0;
    let mut download_speed: u64 = 0;

    for task in &tasks {
        match aria2_bucket(task) {
            Aria2TaskBucket::Active => {
                num_active += 1;
                if let Some(metrics) = live.get(&task.task.id()) {
                    download_speed = download_speed.saturating_add(metrics.bytes_per_second);
                }
            }
            Aria2TaskBucket::Waiting => {
                num_waiting += 1;
            }
            Aria2TaskBucket::Stopped => {
                num_stopped += 1;
            }
        }
    }

    Ok(json!({
        "downloadSpeed": download_speed.to_string(),
        "uploadSpeed": "0",
        "numActive": num_active.to_string(),
        "numWaiting": num_waiting.to_string(),
        "numStopped": num_stopped.to_string(),
        "numStoppedTotal": num_stopped.to_string(),
    }))
}

fn handle_tell_status(ctx: &Aria2RpcContext, params: &[Value]) -> Result<Value, RpcError> {
    if params.is_empty() || params.len() > 2 {
        return Err(RpcError::invalid_params(
            "aria2.tellStatus expects (gid[, keys])",
        ));
    }
    let gid = params[0]
        .as_str()
        .ok_or_else(|| RpcError::invalid_params("gid must be a string"))?;
    let task_id = decode_gid(gid)?;
    let keys = parse_optional_keys(params.get(1))?;

    let Some(task) = ctx
        .engine
        .task(task_id)
        .map_err(|error| RpcError::rejected(error.to_string()))?
    else {
        return Err(RpcError::rejected(format!("GID#{gid} is not found")));
    };
    let live = ctx.live_metrics_snapshot();
    Ok(format_task_status(
        &task,
        live.get(&task_id).copied(),
        keys.as_ref(),
    ))
}

fn handle_tell_active(ctx: &Aria2RpcContext, params: &[Value]) -> Result<Value, RpcError> {
    if params.len() > 1 {
        return Err(RpcError::invalid_params(
            "aria2.tellActive expects ([keys])",
        ));
    }
    let keys = parse_optional_keys(params.first())?;
    let tasks = ctx
        .engine
        .tasks()
        .map_err(|error| RpcError::rejected(error.to_string()))?;
    let live = ctx.live_metrics_snapshot();

    let items = tasks
        .iter()
        .filter(|task| aria2_bucket(task) == Aria2TaskBucket::Active)
        .map(|task| format_task_status(task, live.get(&task.task.id()).copied(), keys.as_ref()))
        .collect();
    Ok(Value::Array(items))
}

fn handle_tell_waiting(ctx: &Aria2RpcContext, params: &[Value]) -> Result<Value, RpcError> {
    handle_tell_paged_bucket(ctx, params, Aria2TaskBucket::Waiting, "aria2.tellWaiting")
}

fn handle_tell_stopped(ctx: &Aria2RpcContext, params: &[Value]) -> Result<Value, RpcError> {
    handle_tell_paged_bucket(ctx, params, Aria2TaskBucket::Stopped, "aria2.tellStopped")
}

fn handle_tell_paged_bucket(
    ctx: &Aria2RpcContext,
    params: &[Value],
    bucket: Aria2TaskBucket,
    method: &str,
) -> Result<Value, RpcError> {
    if params.len() < 2 || params.len() > 3 {
        return Err(RpcError::invalid_params(format!(
            "{method} expects (offset, num[, keys])"
        )));
    }
    let offset = parse_aria2_i64(&params[0], "offset")?;
    let num = parse_aria2_i64(&params[1], "num")?;
    let keys = parse_optional_keys(params.get(2))?;

    let tasks = ctx
        .engine
        .tasks()
        .map_err(|error| RpcError::rejected(error.to_string()))?;
    let live = ctx.live_metrics_snapshot();

    let matching = tasks
        .iter()
        .filter(|task| aria2_bucket(task) == bucket)
        .collect::<Vec<_>>();
    let paged = slice_aria2_page(&matching, offset, num);

    let items = paged
        .into_iter()
        .map(|task| format_task_status(task, live.get(&task.task.id()).copied(), keys.as_ref()))
        .collect();
    Ok(Value::Array(items))
}

fn handle_get_option(ctx: &Aria2RpcContext, params: &[Value]) -> Result<Value, RpcError> {
    let (task_id, gid) = require_single_gid(params, "aria2.getOption")?;
    let Some(task) = ctx
        .engine
        .task(task_id)
        .map_err(|error| RpcError::rejected(error.to_string()))?
    else {
        return Err(RpcError::rejected(format!("GID#{gid} is not found")));
    };
    let request = task.task.request();
    let split = request.connection_limit.unwrap_or(16).to_string();
    let mut map = Map::new();
    map.insert(
        "dir".into(),
        Value::String(request.save_directory.to_string_lossy().into_owned()),
    );
    if let Some(name) = request.file_name.as_deref() {
        map.insert("out".into(), Value::String(name.to_owned()));
    }
    map.insert("split".into(), Value::String(split.clone()));
    map.insert("max-connection-per-server".into(), Value::String(split));
    map.insert(
        "max-download-limit".into(),
        Value::String(
            request
                .speed_limit_bytes_per_second
                .unwrap_or(0)
                .to_string(),
        ),
    );
    Ok(Value::Object(map))
}

fn handle_get_global_option(ctx: &Aria2RpcContext, params: &[Value]) -> Result<Value, RpcError> {
    if !params.is_empty() {
        return Err(RpcError::invalid_params(
            "aria2.getGlobalOption takes no extra parameters",
        ));
    }
    let global_limit = ctx.engine.global_speed_limit().unwrap_or(0);
    Ok(json!({
        "dir": ctx.default_directory().to_string_lossy().into_owned(),
        "max-overall-download-limit": global_limit.to_string(),
        "split": "16",
        "max-connection-per-server": "16",
    }))
}

fn parse_optional_keys(value: Option<&Value>) -> Result<Option<HashSet<String>>, RpcError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            if items.is_empty() {
                return Ok(None);
            }
            let mut set = HashSet::with_capacity(items.len());
            for item in items {
                let key = item
                    .as_str()
                    .ok_or_else(|| RpcError::invalid_params("keys must be an array of strings"))?;
                set.insert(key.to_owned());
            }
            Ok(Some(set))
        }
        Some(_) => Err(RpcError::invalid_params("keys must be an array of strings")),
    }
}

fn parse_aria2_i64(value: &Value, field: &str) -> Result<i64, RpcError> {
    match value {
        Value::Number(num) => num
            .as_i64()
            .ok_or_else(|| RpcError::invalid_params(format!("{field} must be an integer"))),
        Value::String(text) => text
            .trim()
            .parse::<i64>()
            .map_err(|_| RpcError::invalid_params(format!("{field} must be an integer"))),
        _ => Err(RpcError::invalid_params(format!(
            "{field} must be an integer"
        ))),
    }
}

pub fn slice_aria2_page<T: Copy>(items: &[T], offset: i64, num: i64) -> Vec<T> {
    if num <= 0 || items.is_empty() {
        return Vec::new();
    }
    let limit = usize::try_from(num).unwrap_or(usize::MAX);
    if offset >= 0 {
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        if start >= items.len() {
            return Vec::new();
        }
        items[start..].iter().take(limit).copied().collect()
    } else {
        let len = items.len() as i64;
        let start = len.saturating_add(offset);
        if start < 0 {
            return Vec::new();
        }
        let start_idx = usize::try_from(start).unwrap_or(0);
        items[..=start_idx]
            .iter()
            .rev()
            .take(limit)
            .copied()
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Aria2TaskBucket {
    Active,
    Waiting,
    Stopped,
}

fn aria2_bucket(task: &DownloadEngineTask) -> Aria2TaskBucket {
    match task.task.status() {
        DownloadStatus::Probing
        | DownloadStatus::Downloading
        | DownloadStatus::Finalizing
        | DownloadStatus::Verifying => Aria2TaskBucket::Active,
        DownloadStatus::Created | DownloadStatus::Waiting | DownloadStatus::Paused => {
            Aria2TaskBucket::Waiting
        }
        DownloadStatus::Completed | DownloadStatus::Failed | DownloadStatus::Cancelled => {
            Aria2TaskBucket::Stopped
        }
    }
}

fn is_stopped_status(status: DownloadStatus) -> bool {
    matches!(
        status,
        DownloadStatus::Completed | DownloadStatus::Failed | DownloadStatus::Cancelled
    )
}

fn aria2_status_name(task: &DownloadEngineTask) -> &'static str {
    match task.task.status() {
        DownloadStatus::Probing
        | DownloadStatus::Downloading
        | DownloadStatus::Finalizing
        | DownloadStatus::Verifying => "active",
        DownloadStatus::Waiting => "waiting",
        DownloadStatus::Created => {
            if task.queue_eligible {
                "waiting"
            } else {
                "paused"
            }
        }
        DownloadStatus::Paused => "paused",
        DownloadStatus::Completed => "complete",
        DownloadStatus::Failed => "error",
        DownloadStatus::Cancelled => "removed",
    }
}

fn format_task_status(
    task: &DownloadEngineTask,
    live: Option<LiveTransferMetrics>,
    keys: Option<&HashSet<String>>,
) -> Value {
    let status = aria2_status_name(task);
    let is_active = status == "active";
    let request = task.task.request();
    let completed_bytes = live
        .map(|metrics| metrics.downloaded_bytes.max(task.downloaded_bytes))
        .unwrap_or(task.downloaded_bytes);
    let total_bytes = task
        .total_bytes
        .or_else(|| live.and_then(|metrics| metrics.total_bytes))
        .or_else(|| (status == "complete").then_some(completed_bytes))
        .unwrap_or(0);
    let download_speed = if is_active {
        live.map(|metrics| metrics.bytes_per_second).unwrap_or(0)
    } else {
        0
    };
    let connections = if is_active {
        live.map(|metrics| metrics.active_connections).unwrap_or(0)
    } else {
        0
    };
    let resolved_path = task
        .final_path
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned())
        .or_else(|| {
            request
                .file_name
                .as_deref()
                .or_else(|| {
                    task.probe
                        .as_ref()
                        .and_then(|probe| probe.file_name.as_deref())
                })
                .map(|name| {
                    request
                        .save_directory
                        .join(name)
                        .to_string_lossy()
                        .into_owned()
                })
        })
        .unwrap_or_default();
    let uri_status = if is_active || status == "complete" {
        "used"
    } else {
        "waiting"
    };
    let (error_code, error_message) = match task.task.status() {
        DownloadStatus::Failed => (
            "1".to_owned(),
            task.error
                .as_ref()
                .map(|fault| fault.message.clone())
                .unwrap_or_else(|| "Download failed".into()),
        ),
        DownloadStatus::Completed | DownloadStatus::Cancelled => ("0".to_owned(), String::new()),
        _ => (String::new(), String::new()),
    };

    let mut map = Map::new();
    let mut insert = |key: &str, value: Value| {
        if keys.is_none_or(|allowed| allowed.contains(key)) {
            map.insert(key.to_owned(), value);
        }
    };

    insert("gid", Value::String(encode_gid(task.task.id())));
    insert("status", Value::String(status.to_owned()));
    insert("totalLength", Value::String(total_bytes.to_string()));
    insert(
        "completedLength",
        Value::String(completed_bytes.to_string()),
    );
    insert("uploadLength", Value::String("0".into()));
    insert("downloadSpeed", Value::String(download_speed.to_string()));
    insert("uploadSpeed", Value::String("0".into()));
    insert("connections", Value::String(connections.to_string()));
    insert(
        "dir",
        Value::String(request.save_directory.to_string_lossy().into_owned()),
    );
    insert(
        "files",
        json!([{
            "index": "1",
            "path": resolved_path,
            "length": total_bytes.to_string(),
            "completedLength": completed_bytes.to_string(),
            "selected": "true",
            "uris": [{
                "uri": request.source_url,
                "status": uri_status,
            }],
        }]),
    );
    insert("errorCode", Value::String(error_code));
    insert("errorMessage", Value::String(error_message));

    Value::Object(map)
}
