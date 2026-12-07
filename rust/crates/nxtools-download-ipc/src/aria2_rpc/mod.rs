//! Local loopback-only aria2 JSON-RPC 2.0 compatibility layer over [`DownloadEngine`].

mod mapping;
mod rpc;
mod transport;

use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;

use nxtools_core::{DownloadAria2RpcSettings, is_valid_aria2_rpc_secret};
use nxtools_download::{DownloadEngine, DownloadEvent, DownloadStatus, DownloadTaskId};
use serde_json::json;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

use self::mapping::{Aria2RpcContext, encode_gid};
use self::transport::TransportConfig;

pub use self::mapping::{SUPPORTED_METHODS, parse_aria2_byte_size, slice_aria2_page};
pub use self::rpc::{
    MAX_MULTICALL_ITEMS, RPC_ERR_APPLICATION, RPC_ERR_INVALID_PARAMS, RPC_ERR_INVALID_REQUEST,
    RPC_ERR_METHOD_NOT_FOUND, RPC_ERR_PARSE, constant_time_eq,
};
pub use self::transport::{
    MAX_CONCURRENT_CONNECTIONS, MAX_HTTP_HEADER_BYTES, MAX_REQUEST_BODY_BYTES, MAX_WS_FRAME_BYTES,
    base64_decode, base64_encode, compute_websocket_accept,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Aria2RpcRuntimeStatus {
    Stopped,
    Listening { port: u16 },
    Failed { reason: String },
}

struct RunningServer {
    shutdown_tx: watch::Sender<bool>,
    thread: JoinHandle<()>,
}

/// Manages the lifecycle of the local loopback aria2 JSON-RPC 2.0 server.
pub struct Aria2RpcServerHandle {
    ctx: Aria2RpcContext,
    status: Aria2RpcRuntimeStatus,
    active: Option<RunningServer>,
}

impl Aria2RpcServerHandle {
    pub fn start(
        engine: DownloadEngine,
        default_directory: PathBuf,
        settings: &DownloadAria2RpcSettings,
    ) -> Self {
        let mut handle = Self {
            ctx: Aria2RpcContext::new(engine, default_directory),
            status: Aria2RpcRuntimeStatus::Stopped,
            active: None,
        };
        handle.reconfigure(settings);
        handle
    }

    /// Starts the server on an OS-assigned loopback port (`127.0.0.1:0`) for integration tests.
    pub fn start_ephemeral(
        engine: DownloadEngine,
        default_directory: PathBuf,
        secret: String,
        allow_origin_all: bool,
    ) -> Self {
        let mut handle = Self {
            ctx: Aria2RpcContext::new(engine, default_directory),
            status: Aria2RpcRuntimeStatus::Stopped,
            active: None,
        };
        if !is_valid_aria2_rpc_secret(&secret) {
            handle.status = Aria2RpcRuntimeStatus::Failed {
                reason: "aria2 RPC 密钥无效".into(),
            };
            return handle;
        }
        handle.start_on_port(0, secret, allow_origin_all);
        handle
    }

    pub fn set_default_directory(&self, default_directory: PathBuf) {
        self.ctx.set_default_directory(default_directory);
    }

    pub fn reconfigure(&mut self, settings: &DownloadAria2RpcSettings) {
        self.stop();
        if !settings.enabled {
            self.status = Aria2RpcRuntimeStatus::Stopped;
            return;
        }
        if let Err(reason) = settings.validate() {
            self.status = Aria2RpcRuntimeStatus::Failed { reason };
            return;
        }
        self.start_on_port(
            settings.port,
            settings.secret.clone(),
            settings.allow_origin_all,
        );
    }

    pub fn status(&self) -> &Aria2RpcRuntimeStatus {
        &self.status
    }

    pub fn listening_port(&self) -> Option<u16> {
        match self.status {
            Aria2RpcRuntimeStatus::Listening { port } => Some(port),
            _ => None,
        }
    }

    pub fn stop(&mut self) {
        if let Some(running) = self.active.take() {
            let correlation_id = Uuid::new_v4();
            let _ = running.shutdown_tx.send(true);
            let _ = running.thread.join();
            tracing::info!(
                event = "download.aria2_rpc.stopped",
                %correlation_id,
                "aria2 RPC server stopped cleanly"
            );
        }
        if !matches!(self.status, Aria2RpcRuntimeStatus::Failed { .. }) {
            self.status = Aria2RpcRuntimeStatus::Stopped;
        }
    }

    fn start_on_port(&mut self, requested_port: u16, secret: String, allow_origin_all: bool) {
        let correlation_id = Uuid::new_v4();
        let bind_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, requested_port));
        let std_listener = match std::net::TcpListener::bind(bind_addr) {
            Ok(listener) => listener,
            Err(error) => {
                let reason = format_bind_error(requested_port, &error);
                tracing::warn!(
                    event = "download.aria2_rpc.bind_failed",
                    %correlation_id,
                    port = requested_port,
                    error_kind = ?error.kind(),
                    "aria2 RPC loopback listener bind failed"
                );
                self.status = Aria2RpcRuntimeStatus::Failed { reason };
                return;
            }
        };

        let bound_port = match std_listener.local_addr() {
            Ok(addr) => addr.port(),
            Err(error) => {
                self.status = Aria2RpcRuntimeStatus::Failed {
                    reason: format!("无法获取 aria2 RPC 监听端口（{error}）"),
                };
                return;
            }
        };

        if let Err(error) = std_listener.set_nonblocking(true) {
            self.status = Aria2RpcRuntimeStatus::Failed {
                reason: format!("无法初始化 aria2 RPC 监听套接字（{error}）"),
            };
            return;
        }

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let ctx = self.ctx.clone();
        let config = Arc::new(TransportConfig {
            secret,
            allow_origin_all,
        });

        let spawn_result = std::thread::Builder::new()
            .name("nxtools-aria2-rpc".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(error) => {
                        tracing::error!(
                            event = "download.aria2_rpc.runtime_failed",
                            %correlation_id,
                            error = %error,
                            "aria2 RPC tokio runtime creation failed"
                        );
                        return;
                    }
                };

                runtime.block_on(async move {
                    let listener = match tokio::net::TcpListener::from_std(std_listener) {
                        Ok(listener) => listener,
                        Err(error) => {
                            tracing::error!(
                                event = "download.aria2_rpc.listener_failed",
                                %correlation_id,
                                error = %error,
                                "failed to register aria2 RPC listener on tokio runtime"
                            );
                            return;
                        }
                    };
                    let (ws_events, _) = broadcast::channel::<String>(256);
                    let pump_handle = tokio::spawn(run_engine_event_pump(
                        ctx.clone(),
                        ws_events.clone(),
                        shutdown_rx.clone(),
                    ));
                    transport::run_accept_loop(listener, ctx, config, ws_events, shutdown_rx).await;
                    let _ = pump_handle.await;
                });
            });

        match spawn_result {
            Ok(thread) => {
                self.active = Some(RunningServer {
                    shutdown_tx,
                    thread,
                });
                self.status = Aria2RpcRuntimeStatus::Listening { port: bound_port };
                tracing::info!(
                    event = "download.aria2_rpc.started",
                    %correlation_id,
                    port = bound_port,
                    allow_origin_all,
                    "aria2 RPC loopback server listening"
                );
            }
            Err(error) => {
                self.status = Aria2RpcRuntimeStatus::Failed {
                    reason: format!("无法启动 aria2 RPC 监听线程（{error}）"),
                };
            }
        }
    }
}

impl Drop for Aria2RpcServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn format_bind_error(port: u16, error: &std::io::Error) -> String {
    match error.kind() {
        ErrorKind::AddrInUse => format!("端口 {port} 已被其他程序占用"),
        ErrorKind::PermissionDenied => format!("没有权限监听本机端口 {port}"),
        _ => format!("无法监听本机端口 {port}（{error}）"),
    }
}

async fn run_engine_event_pump(
    ctx: Aria2RpcContext,
    ws_events: broadcast::Sender<String>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let Ok(events_rx) = ctx.engine.subscribe_events() else {
        return;
    };

    let mut last_statuses: HashMap<DownloadTaskId, DownloadStatus> = ctx
        .engine
        .tasks()
        .unwrap_or_default()
        .into_iter()
        .map(|task| (task.task.id(), task.task.status()))
        .collect();

    loop {
        tokio::select! {
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    break;
                }
            }
            received = events_rx.recv() => {
                let Ok(envelope) = received else {
                    break;
                };
                match envelope.event {
                    DownloadEvent::TaskProgress { progress } => {
                        ctx.update_live_progress(
                            progress.task_id,
                            progress.downloaded_bytes,
                            progress.total_bytes,
                            progress.bytes_per_second,
                            progress.active_connections,
                        );
                    }
                    DownloadEvent::TaskRemoved { task_id } => {
                        ctx.clear_live_progress(task_id);
                        last_statuses.remove(&task_id);
                    }
                    DownloadEvent::TaskChanged { task } => {
                        let task_id = task.id();
                        let current = task.status();
                        let previous = last_statuses.insert(task_id, current);
                        if !is_active_transfer(current) {
                            ctx.clear_live_progress(task_id);
                        }
                        if let Some(method) = aria2_ws_notification_method(previous, current) {
                            let payload = json!({
                                "jsonrpc": "2.0",
                                "method": method,
                                "params": [{ "gid": encode_gid(task_id) }],
                            })
                            .to_string();
                            let _ = ws_events.send(payload);
                        }
                    }
                    DownloadEvent::CommandRejected { .. }
                    | DownloadEvent::SnapshotRequired { .. } => {}
                }
            }
        }
    }
}

fn is_active_transfer(status: DownloadStatus) -> bool {
    matches!(
        status,
        DownloadStatus::Probing
            | DownloadStatus::Downloading
            | DownloadStatus::Finalizing
            | DownloadStatus::Verifying
    )
}

fn aria2_ws_notification_method(
    previous: Option<DownloadStatus>,
    current: DownloadStatus,
) -> Option<&'static str> {
    if previous == Some(current) {
        return None;
    }
    match current {
        DownloadStatus::Probing | DownloadStatus::Downloading => {
            let was_active = matches!(
                previous,
                Some(DownloadStatus::Probing | DownloadStatus::Downloading)
            );
            (!was_active).then_some("aria2.onDownloadStart")
        }
        DownloadStatus::Paused => Some("aria2.onDownloadPause"),
        DownloadStatus::Cancelled => Some("aria2.onDownloadStop"),
        DownloadStatus::Completed => Some("aria2.onDownloadComplete"),
        DownloadStatus::Failed => Some("aria2.onDownloadError"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aria2_rpc_websocket_accept_matches_rfc_6455_vector() {
        assert_eq!(
            compute_websocket_accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn aria2_rpc_constant_time_eq_and_base64_and_paging_invariants() {
        assert!(constant_time_eq(b"secret123", b"secret123"));
        assert!(!constant_time_eq(b"secret123", b"secret124"));
        assert!(!constant_time_eq(b"secret123", b"secret1234"));

        let encoded = base64_encode(b"[\"token:abc+123\"]");
        assert_eq!(
            base64_decode(&encoded).as_deref(),
            Some(b"[\"token:abc+123\"]".as_slice())
        );
        // URL-safe unpadded Base64 must also decode cleanly.
        let url_safe = encoded.replace('+', "-").replace('/', "_").replace('=', "");
        assert_eq!(
            base64_decode(&url_safe).as_deref(),
            Some(b"[\"token:abc+123\"]".as_slice())
        );
        assert!(base64_decode("A").is_none());

        let items = [10, 20, 30, 40];
        assert_eq!(slice_aria2_page(&items, 0, 2), vec![10, 20]);
        assert_eq!(slice_aria2_page(&items, 2, 5), vec![30, 40]);
        assert_eq!(slice_aria2_page(&items, -1, 2), vec![40, 30]);
        assert_eq!(slice_aria2_page(&items, -2, 3), vec![30, 20, 10]);
        assert_eq!(slice_aria2_page(&items, -5, 2), Vec::<i32>::new());
    }

    #[test]
    fn aria2_rpc_byte_size_parser_supports_units_and_zero() {
        assert_eq!(
            parse_aria2_byte_size(&json!("0"), "max-download-limit").expect("zero"),
            0
        );
        assert_eq!(
            parse_aria2_byte_size(&json!(4096), "max-download-limit").expect("int"),
            4096
        );
        assert_eq!(
            parse_aria2_byte_size(&json!("512K"), "max-download-limit").expect("K"),
            512 * 1024
        );
        assert_eq!(
            parse_aria2_byte_size(&json!("2MiB"), "max-download-limit").expect("MiB"),
            2 * 1024 * 1024
        );
        assert!(parse_aria2_byte_size(&json!("invalid"), "max-download-limit").is_err());
    }
}
