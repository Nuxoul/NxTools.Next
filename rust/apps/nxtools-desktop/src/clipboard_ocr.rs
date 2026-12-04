//! Optional Clipboard OCR worker entrypoint, subprocess runner, and extension pack state.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, UNIX_EPOCH};

use nxtools_ocr::{
    OcrError, OcrInstallPhase, OcrInstallProgress, OcrPackInspection, OcrPackSources,
    OcrRecognition, default_pack_dir, inspect_pack, install_pack, is_pack_installed,
    recognize_image_file, uninstall_pack,
};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};
use uuid::Uuid;

pub(crate) const WORKER_ARGUMENT: &str = "--clipboard-ocr-worker";
const WORKER_PACK_DIR_FLAG: &str = "--pack-dir";
const WORKER_IMAGE_FLAG: &str = "--image";
const OCR_WORKER_TIMEOUT: Duration = Duration::from_secs(60);
const OCR_RESULT_CACHE_CAPACITY: usize = 4;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
enum WorkerOutput {
    Ok { recognition: OcrRecognition },
    Error { message: String },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum OcrPackViewState {
    NotInstalled {
        last_error: Option<String>,
    },
    Installing {
        progress: OcrInstallProgress,
        cancelling: bool,
    },
    Installed {
        pack_version: String,
        total_bytes: u64,
        pack_dir: PathBuf,
    },
}

impl OcrPackViewState {
    pub(crate) fn is_installed(&self) -> bool {
        matches!(self, Self::Installed { .. })
    }

    pub(crate) fn is_installing(&self) -> bool {
        matches!(self, Self::Installing { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OcrCacheKey {
    path: PathBuf,
    byte_len: u64,
    modified_unix_ms: i128,
}

impl OcrCacheKey {
    fn from_path(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        let modified_unix_ms = meta
            .modified()
            .ok()
            .and_then(|ts| ts.duration_since(UNIX_EPOCH).ok())
            .map(|dur| dur.as_millis() as i128)
            .unwrap_or(0);
        Some(Self {
            path: path.to_path_buf(),
            byte_len: meta.len(),
            modified_unix_ms,
        })
    }
}

pub(crate) struct ClipboardOcrState {
    pub(crate) pack_dir: PathBuf,
    pub(crate) network_policy: Option<nxtools_network::NetworkPolicy>,
    pub(crate) view: OcrPackViewState,
    pub(crate) install_generation: u64,
    pub(crate) cancel_flag: Option<Arc<AtomicBool>>,
    pub(crate) active_workers: usize,
    result_cache: VecDeque<(OcrCacheKey, OcrRecognition)>,
}

impl ClipboardOcrState {
    pub(crate) fn new(config_path: &Path) -> Self {
        let pack_dir = derive_pack_dir_from_config(config_path);
        let view = view_state_from_inspection(inspect_pack(&pack_dir), None);
        Self {
            pack_dir,
            network_policy: None,
            view,
            install_generation: 0,
            cancel_flag: None,
            active_workers: 0,
            result_cache: VecDeque::with_capacity(OCR_RESULT_CACHE_CAPACITY),
        }
    }

    pub(crate) fn has_active_worker(&self) -> bool {
        self.active_workers > 0
    }

    pub(crate) fn lookup_cached_recognition(
        &mut self,
        image_path: &Path,
    ) -> Option<OcrRecognition> {
        let key = OcrCacheKey::from_path(image_path)?;
        let pos = self
            .result_cache
            .iter()
            .position(|(cached_key, _)| *cached_key == key)?;
        let entry = self.result_cache.remove(pos)?;
        let recognition = entry.1.clone();
        self.result_cache.push_back(entry);
        Some(recognition)
    }

    pub(crate) fn store_cached_recognition(
        &mut self,
        image_path: &Path,
        recognition: OcrRecognition,
    ) {
        if recognition.lines.is_empty() {
            return;
        }
        let Some(key) = OcrCacheKey::from_path(image_path) else {
            return;
        };
        self.result_cache
            .retain(|(cached_key, _)| cached_key.path != key.path);
        while self.result_cache.len() >= OCR_RESULT_CACHE_CAPACITY {
            self.result_cache.pop_front();
        }
        self.result_cache.push_back((key, recognition));
    }

    pub(crate) fn clear_recognition_cache(&mut self) {
        self.result_cache.clear();
    }

    pub(crate) fn bind_runtime(
        &mut self,
        pack_dir: PathBuf,
        network_policy: nxtools_network::NetworkPolicy,
    ) {
        self.pack_dir = pack_dir;
        self.network_policy = Some(network_policy);
        if !self.view.is_installing() {
            self.view = view_state_from_inspection(inspect_pack(&self.pack_dir), None);
        }
    }

    pub(crate) fn refresh_installed_state(&mut self) {
        if self.view.is_installing() {
            return;
        }
        let last_error = match &self.view {
            OcrPackViewState::NotInstalled { last_error } => last_error.clone(),
            _ => None,
        };
        self.view = view_state_from_inspection(inspect_pack(&self.pack_dir), last_error);
    }

    pub(crate) fn installed(&self) -> bool {
        self.view.is_installed()
    }
}

pub(crate) enum OcrInstallEvent {
    Progress(OcrInstallProgress),
    Finished(Result<OcrPackInspection, OcrError>),
}

pub(crate) fn spawn_pack_install_thread(
    pack_dir: PathBuf,
    network_policy: Option<nxtools_network::NetworkPolicy>,
    network_fallback: nxtools_core::NetworkSettings,
    correlation_id: Uuid,
    cancel: Arc<AtomicBool>,
) -> async_channel::Receiver<OcrInstallEvent> {
    let (tx, rx) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("nxtools-clipboard-ocr-install".to_owned())
        .spawn(move || {
            let client = build_install_client(network_policy, network_fallback);
            let client = match client {
                Ok(client) => client,
                Err(error) => {
                    let _ =
                        tx.send_blocking(OcrInstallEvent::Finished(Err(OcrError::Download(error))));
                    return;
                }
            };
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = tx.send_blocking(OcrInstallEvent::Finished(Err(OcrError::Io(error))));
                    return;
                }
            };
            let sources = OcrPackSources::default();
            let progress_tx = tx.clone();
            let result = runtime.block_on(install_pack(
                &pack_dir,
                &sources,
                &client,
                correlation_id,
                cancel,
                move |progress| {
                    let _ = progress_tx.send_blocking(OcrInstallEvent::Progress(progress));
                },
            ));
            let _ = tx.send_blocking(OcrInstallEvent::Finished(result));
        })
        .expect("spawn OCR install thread");
    rx
}

pub(crate) fn uninstall_pack_dir(pack_dir: &Path, correlation_id: Uuid) -> Result<(), OcrError> {
    uninstall_pack(pack_dir, correlation_id)
}

pub(crate) fn initial_install_progress() -> OcrInstallProgress {
    OcrInstallProgress {
        phase: OcrInstallPhase::DownloadingRuntime,
        step_index: 1,
        total_steps: 5,
        current_item: "onnxruntime".to_owned(),
        downloaded_bytes: 0,
        total_bytes: None,
        overall_percent: 0.0,
    }
}

pub(crate) fn format_pack_size(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const KIB: f64 = 1024.0;
    if bytes as f64 >= MIB {
        format!("{:.1} MB", bytes as f64 / MIB)
    } else if bytes as f64 >= KIB {
        format!("{:.0} KB", bytes as f64 / KIB)
    } else {
        format!("{bytes} B")
    }
}

pub(crate) fn run_worker(arguments: &[OsString]) -> i32 {
    let parsed = match parse_worker_args(arguments) {
        Ok(parsed) => parsed,
        Err(message) => {
            emit_worker_output(&WorkerOutput::Error { message });
            return 2;
        }
    };
    match recognize_image_file(&parsed.pack_dir, &parsed.image_path) {
        Ok(recognition) => {
            emit_worker_output(&WorkerOutput::Ok { recognition });
            0
        }
        Err(error) => {
            emit_worker_output(&WorkerOutput::Error {
                message: error.to_string(),
            });
            1
        }
    }
}

pub(crate) fn spawn_image_ocr_worker(
    pack_dir: PathBuf,
    image_path: PathBuf,
    correlation_id: Uuid,
) -> async_channel::Receiver<Result<OcrRecognition, String>> {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("nxtools-clipboard-ocr-run".to_owned())
        .spawn(move || {
            let result = run_image_ocr_subprocess(&pack_dir, &image_path, correlation_id);
            let _ = tx.send_blocking(result);
        })
        .expect("spawn OCR worker supervisor thread");
    rx
}

fn run_image_ocr_subprocess(
    pack_dir: &Path,
    image_path: &Path,
    correlation_id: Uuid,
) -> Result<OcrRecognition, String> {
    let started = Instant::now();
    if !is_pack_installed(pack_dir) {
        return Err("OCR 扩展包未安装或不完整，请在剪贴板设置中重新下载".to_owned());
    }
    if !image_path.is_file() {
        return Err("剪贴板图片文件不存在".to_owned());
    }
    let exe = std::env::current_exe().map_err(|error| format!("无法定位主程序：{error}"))?;
    info!(
        event = "clipboard.ocr.run.started",
        %correlation_id,
        "clipboard image OCR worker started"
    );

    let mut command = std::process::Command::new(&exe);
    command
        .arg(WORKER_ARGUMENT)
        .arg(WORKER_PACK_DIR_FLAG)
        .arg(pack_dir)
        .arg(WORKER_IMAGE_FLAG)
        .arg(image_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }

    let mut child = command
        .spawn()
        .map_err(|error| format!("无法启动 OCR 工作进程：{error}"))?;

    let status = wait_child_with_timeout(&mut child, OCR_WORKER_TIMEOUT).map_err(|error| {
        warn!(
            event = "clipboard.ocr.run.failed",
            %correlation_id,
            reason = "timeout",
            elapsed_ms = started.elapsed().as_millis() as u64,
            "clipboard image OCR worker timed out"
        );
        error
    })?;

    let mut stdout = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = std::io::Read::read_to_end(&mut out, &mut stdout);
    }
    let parsed = parse_worker_output(&stdout);
    match parsed {
        Ok(WorkerOutput::Ok { recognition }) => {
            info!(
                event = "clipboard.ocr.run.completed",
                %correlation_id,
                line_count = recognition.lines.len(),
                char_count = recognition.text.chars().count(),
                worker_elapsed_ms = recognition.elapsed_ms,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "clipboard image OCR completed"
            );
            Ok(recognition)
        }
        Ok(WorkerOutput::Error { message }) => {
            warn!(
                event = "clipboard.ocr.run.failed",
                %correlation_id,
                reason = "worker_error",
                exit_code = ?status.code(),
                elapsed_ms = started.elapsed().as_millis() as u64,
                "clipboard image OCR worker returned an error"
            );
            Err(message)
        }
        Err(parse_err) => {
            warn!(
                event = "clipboard.ocr.run.failed",
                %correlation_id,
                reason = "invalid_output",
                exit_code = ?status.code(),
                elapsed_ms = started.elapsed().as_millis() as u64,
                "clipboard image OCR worker produced unexpected output"
            );
            Err(if status.success() {
                parse_err
            } else {
                format!("OCR 工作进程异常退出（退出码：{:?}）", status.code())
            })
        }
    }
}

fn wait_child_with_timeout(
    child: &mut std::process::Child,
    timeout: Duration,
) -> Result<std::process::ExitStatus, String> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("图片文字识别超时，请重试".to_owned());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(format!("等待 OCR 工作进程失败：{error}")),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct WorkerArgs {
    pack_dir: PathBuf,
    image_path: PathBuf,
}

fn parse_worker_args(arguments: &[OsString]) -> Result<WorkerArgs, String> {
    let mut pack_dir: Option<PathBuf> = None;
    let mut image_path: Option<PathBuf> = None;
    let mut idx = 0usize;
    while idx < arguments.len() {
        if arguments[idx] == WORKER_ARGUMENT {
            idx += 1;
            continue;
        }
        if arguments[idx] == WORKER_PACK_DIR_FLAG {
            let value = arguments
                .get(idx + 1)
                .ok_or_else(|| "缺少 --pack-dir 参数值".to_owned())?;
            pack_dir = Some(PathBuf::from(value));
            idx += 2;
            continue;
        }
        if arguments[idx] == WORKER_IMAGE_FLAG {
            let value = arguments
                .get(idx + 1)
                .ok_or_else(|| "缺少 --image 参数值".to_owned())?;
            image_path = Some(PathBuf::from(value));
            idx += 2;
            continue;
        }
        idx += 1;
    }
    Ok(WorkerArgs {
        pack_dir: pack_dir.ok_or_else(|| "缺少 --pack-dir 参数".to_owned())?,
        image_path: image_path.ok_or_else(|| "缺少 --image 参数".to_owned())?,
    })
}

fn emit_worker_output(output: &WorkerOutput) {
    if let Ok(json) = serde_json::to_string(output) {
        println!("{json}");
    }
}

fn parse_worker_output(bytes: &[u8]) -> Result<WorkerOutput, String> {
    let text = String::from_utf8_lossy(bytes);
    let line = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .ok_or_else(|| "OCR 工作进程未返回结果".to_owned())?;
    serde_json::from_str::<WorkerOutput>(line)
        .map_err(|error| format!("无法解析 OCR 结果：{error}"))
}

fn build_install_client(
    network_policy: Option<nxtools_network::NetworkPolicy>,
    fallback_settings: nxtools_core::NetworkSettings,
) -> Result<reqwest::Client, String> {
    let snapshot = if let Some(policy) = network_policy {
        policy
            .snapshot()
            .map_err(|error| format!("读取网络代理配置失败：{error}"))?
    } else {
        nxtools_network::NetworkPolicy::new(fallback_settings)
            .and_then(|policy| policy.snapshot())
            .map_err(|error| format!("初始化网络代理配置失败：{error}"))?
    };
    snapshot
        .build_client(reqwest::Client::builder())
        .map_err(|error| format!("初始化下载客户端失败：{error}"))
}

fn derive_pack_dir_from_config(config_path: &Path) -> PathBuf {
    let data_dir = config_path
        .parent()
        .and_then(|config_dir| config_dir.parent())
        .map(|root| root.join("data"))
        .unwrap_or_else(|| {
            config_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join("data")
        });
    default_pack_dir(&data_dir)
}

fn view_state_from_inspection(
    inspection: OcrPackInspection,
    last_error: Option<String>,
) -> OcrPackViewState {
    if inspection.installed {
        OcrPackViewState::Installed {
            pack_version: inspection
                .pack_version
                .unwrap_or_else(|| nxtools_ocr::DEFAULT_PACK_VERSION.to_owned()),
            total_bytes: inspection.total_bytes,
            pack_dir: inspection.pack_dir,
        }
    } else {
        OcrPackViewState::NotInstalled { last_error }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_args_parse_pack_dir_and_image() {
        let args = vec![
            OsString::from(WORKER_ARGUMENT),
            OsString::from(WORKER_PACK_DIR_FLAG),
            OsString::from("D:\\data\\tools\\clipboard-ocr"),
            OsString::from(WORKER_IMAGE_FLAG),
            OsString::from("D:\\data\\images\\shot.png"),
        ];
        let parsed = parse_worker_args(&args).expect("valid worker args");
        assert_eq!(
            parsed.pack_dir,
            PathBuf::from("D:\\data\\tools\\clipboard-ocr")
        );
        assert_eq!(
            parsed.image_path,
            PathBuf::from("D:\\data\\images\\shot.png")
        );
    }

    #[test]
    fn worker_output_round_trips_ok_and_error() {
        let ok = WorkerOutput::Ok {
            recognition: OcrRecognition {
                lines: vec![nxtools_ocr::OcrLine {
                    text: "识别测试".to_owned(),
                    score: 0.96,
                    quad: [[10.0, 20.0], [110.0, 20.0], [110.0, 44.0], [10.0, 44.0]],
                }],
                text: "识别测试".to_owned(),
                image_width: 320,
                image_height: 180,
                elapsed_ms: 42,
            },
        };
        let encoded = serde_json::to_vec(&ok).expect("serialize");
        assert_eq!(parse_worker_output(&encoded).expect("parse"), ok);

        let err = WorkerOutput::Error {
            message: "图片损坏".to_owned(),
        };
        let encoded = serde_json::to_vec(&err).expect("serialize");
        assert_eq!(parse_worker_output(&encoded).expect("parse"), err);
    }

    #[test]
    fn missing_pack_reports_not_installed_and_formats_sizes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = ClipboardOcrState::new(&dir.path().join("config").join("config.json"));
        assert!(!state.installed());
        assert_eq!(format_pack_size(512), "512 B");
        assert_eq!(format_pack_size(4096), "4 KB");
        assert_eq!(format_pack_size(34 * 1024 * 1024), "34.0 MB");
    }

    #[test]
    fn recognition_cache_hits_evicts_lru_and_invalidates_on_file_change() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut state = ClipboardOcrState::new(&dir.path().join("config").join("config.json"));
        let make_rec = |label: &str| OcrRecognition {
            lines: vec![nxtools_ocr::OcrLine {
                text: label.to_owned(),
                score: 0.99,
                quad: [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            }],
            text: label.to_owned(),
            image_width: 100,
            image_height: 40,
            elapsed_ms: 10,
        };

        let mut paths = Vec::new();
        for idx in 0..5 {
            let p = dir.path().join(format!("img_{idx}.png"));
            std::fs::write(&p, format!("payload-{idx}")).expect("write image");
            paths.push(p);
        }

        for idx in 0..4 {
            state.store_cached_recognition(&paths[idx], make_rec(&format!("line-{idx}")));
        }
        // Touch img_0 so img_1 becomes the least recently used entry.
        assert_eq!(
            state
                .lookup_cached_recognition(&paths[0])
                .expect("img_0 cached")
                .text,
            "line-0"
        );
        // Inserting a 5th entry evicts img_1 while keeping img_0.
        state.store_cached_recognition(&paths[4], make_rec("line-4"));
        assert!(state.lookup_cached_recognition(&paths[1]).is_none());
        assert!(state.lookup_cached_recognition(&paths[0]).is_some());

        // Modifying file length invalidates its cached recognition.
        std::fs::write(&paths[0], "longer-modified-payload").expect("modify file");
        assert!(state.lookup_cached_recognition(&paths[0]).is_none());

        state.clear_recognition_cache();
        assert!(state.lookup_cached_recognition(&paths[4]).is_none());
    }
}
