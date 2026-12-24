//! Optional Clipboard OCR worker entrypoint, subprocess runner, and extension pack state.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
pub(crate) const OCR_QUIT_WAIT_TIMEOUT: Duration = Duration::from_millis(1500);
const OCR_WORKER_POLL_INTERVAL: Duration = Duration::from_millis(20);
const OCR_WORKER_MAX_STDOUT_BYTES: usize = 16 * 1024 * 1024;
const OCR_WORKER_MAX_STDERR_BYTES: usize = 64 * 1024;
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

#[derive(Debug, PartialEq)]
pub(crate) enum OcrWorkerOutcome {
    Completed(OcrRecognition),
    Cancelled,
    Failed(String),
}

pub(crate) struct OcrWorkerSignal {
    cancel: Arc<AtomicBool>,
    _done: async_channel::Sender<()>,
}

impl OcrWorkerSignal {
    pub(crate) fn cancel_flag(&self) -> &AtomicBool {
        &self.cancel
    }
}

struct ActiveOcrWorker {
    correlation_id: Uuid,
    generation: u64,
    cancel: Arc<AtomicBool>,
    done: async_channel::Receiver<()>,
    started: Instant,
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
    active_worker_tokens: Vec<ActiveOcrWorker>,
    result_cache: VecDeque<(OcrCacheKey, OcrRecognition)>,
}

impl Drop for ClipboardOcrState {
    fn drop(&mut self) {
        self.cancel_active_workers("state_dropped");
        if let Some(flag) = self.cancel_flag.as_ref() {
            flag.store(true, Ordering::SeqCst);
        }
    }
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
            active_worker_tokens: Vec::new(),
            result_cache: VecDeque::with_capacity(OCR_RESULT_CACHE_CAPACITY),
        }
    }

    pub(crate) fn has_active_worker(&self) -> bool {
        self.active_workers > 0
    }

    pub(crate) fn begin_worker(
        &mut self,
        correlation_id: Uuid,
        generation: u64,
    ) -> OcrWorkerSignal {
        let cancel = Arc::new(AtomicBool::new(false));
        let (done_tx, done_rx) = async_channel::bounded(1);
        self.active_workers = self.active_workers.saturating_add(1);
        self.active_worker_tokens.push(ActiveOcrWorker {
            correlation_id,
            generation,
            cancel: Arc::clone(&cancel),
            done: done_rx,
            started: Instant::now(),
        });
        OcrWorkerSignal {
            cancel,
            _done: done_tx,
        }
    }

    pub(crate) fn finish_worker(&mut self, correlation_id: Uuid) {
        self.active_workers = self.active_workers.saturating_sub(1);
        if let Some(pos) = self
            .active_worker_tokens
            .iter()
            .position(|worker| worker.correlation_id == correlation_id)
        {
            self.active_worker_tokens.swap_remove(pos);
        }
    }

    pub(crate) fn cancel_active_workers(&mut self, reason: &'static str) -> usize {
        let mut cancelled = 0;
        for worker in &self.active_worker_tokens {
            if !worker.cancel.swap(true, Ordering::SeqCst) {
                cancelled += 1;
                info!(
                    event = "clipboard.ocr.run.cancel_requested",
                    correlation_id = %worker.correlation_id,
                    generation = worker.generation,
                    reason,
                    elapsed_ms = worker.started.elapsed().as_millis() as u64,
                    "clipboard image OCR worker cancellation requested"
                );
            }
        }
        cancelled
    }

    pub(crate) fn cancel_and_collect_waiters(
        &mut self,
        reason: &'static str,
    ) -> Vec<async_channel::Receiver<()>> {
        self.cancel_active_workers(reason);
        self.active_worker_tokens
            .iter()
            .map(|worker| worker.done.clone())
            .collect()
    }

    pub(crate) fn start_smart_recognition(
        &mut self,
        id: Uuid,
        path: &Path,
    ) -> Result<async_channel::Receiver<OcrWorkerOutcome>, &'static str> {
        self.refresh_installed_state();
        if !self.installed() || !path.is_file() {
            return Err("图片或本地 OCR 扩展包不可用");
        }
        if self.has_active_worker() {
            return Err("正在识别另一张图片，请稍后重试");
        }
        let signal = self.begin_worker(id, self.install_generation);
        Ok(spawn_image_ocr_worker(
            self.pack_dir.clone(),
            path.to_owned(),
            id,
            signal,
        ))
    }

    pub(crate) fn cancel_smart_recognition(&self, id: Uuid) {
        if let Some(worker) = self
            .active_worker_tokens
            .iter()
            .find(|w| w.correlation_id == id)
        {
            worker.cancel.store(true, Ordering::SeqCst);
        }
    }

    pub(crate) fn finish_smart_recognition(
        &mut self,
        id: Uuid,
        outcome: OcrWorkerOutcome,
    ) -> Result<OcrRecognition, &'static str> {
        let worker = self
            .active_worker_tokens
            .iter()
            .find(|w| w.correlation_id == id)
            .ok_or("识别已取消")?;
        let cancelled = worker.cancel.load(Ordering::SeqCst);
        self.finish_worker(id);
        if cancelled || !self.installed() {
            return Err("识别已取消");
        }
        match outcome {
            OcrWorkerOutcome::Completed(result) if !result.text.trim().is_empty() => Ok(result),
            OcrWorkerOutcome::Completed(_) => Err("图片中未识别到文字"),
            OcrWorkerOutcome::Cancelled => Err("识别已取消"),
            OcrWorkerOutcome::Failed(_) => Err("图片识别失败，请检查本地 OCR 扩展包"),
        }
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

pub(crate) async fn wait_for_workers_shutdown(
    waiters: Vec<async_channel::Receiver<()>>,
    executor: &gpui_kit::BackgroundExecutor,
    timeout: Duration,
) -> bool {
    if waiters.is_empty() {
        return true;
    }
    let worker_count = waiters.len();
    let started = Instant::now();
    let (race_tx, race_rx) = async_channel::bounded::<bool>(1);
    let done_tx = race_tx.clone();
    let wait_task = executor.spawn(async move {
        for waiter in waiters {
            let _ = waiter.recv().await;
        }
        let _ = done_tx.try_send(true);
    });
    let timer_executor = executor.clone();
    let timer_task = executor.spawn(async move {
        timer_executor.timer(timeout).await;
        let _ = race_tx.try_send(false);
    });
    let completed = race_rx.recv().await.unwrap_or(false);
    drop(wait_task);
    drop(timer_task);
    info!(
        event = "clipboard.ocr.quit_drain.completed",
        worker_count,
        completed,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "clipboard image OCR quit shutdown drain finished"
    );
    completed
}

pub(crate) fn spawn_image_ocr_worker(
    pack_dir: PathBuf,
    image_path: PathBuf,
    correlation_id: Uuid,
    signal: OcrWorkerSignal,
) -> async_channel::Receiver<OcrWorkerOutcome> {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("nxtools-clipboard-ocr-run".to_owned())
        .spawn(move || {
            let result = run_image_ocr_subprocess(
                &pack_dir,
                &image_path,
                correlation_id,
                signal.cancel_flag(),
            );
            // Signal quit waiters only after child.kill() + child.wait() and pipe drain threads finish.
            drop(signal);
            let _ = tx.send_blocking(result);
        })
        .expect("spawn OCR worker supervisor thread");
    rx
}

fn run_image_ocr_subprocess(
    pack_dir: &Path,
    image_path: &Path,
    correlation_id: Uuid,
    cancel: &AtomicBool,
) -> OcrWorkerOutcome {
    let started = Instant::now();
    if cancel.load(Ordering::Relaxed) {
        info!(
            event = "clipboard.ocr.run.cancelled",
            %correlation_id,
            elapsed_ms = 0_u64,
            "clipboard image OCR worker cancelled before spawn"
        );
        return OcrWorkerOutcome::Cancelled;
    }
    if !is_pack_installed(pack_dir) {
        return OcrWorkerOutcome::Failed(
            "OCR 扩展包未安装或不完整，请在剪贴板设置中重新下载".to_owned(),
        );
    }
    if !image_path.is_file() {
        return OcrWorkerOutcome::Failed("剪贴板图片文件不存在".to_owned());
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => return OcrWorkerOutcome::Failed(format!("无法定位主程序：{error}")),
    };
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

    let child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return OcrWorkerOutcome::Failed(format!("无法启动 OCR 工作进程：{error}")),
    };

    run_ocr_child(child, OCR_WORKER_TIMEOUT, cancel, correlation_id, started)
}

enum WaitOutcome {
    Exited(std::process::ExitStatus),
    Cancelled,
    TimedOut,
    Failed(std::io::Error),
}

fn drain_pipe_bounded<R: Read>(mut reader: R, max_retained_bytes: usize) -> (Vec<u8>, bool) {
    let mut retained = Vec::new();
    let mut truncated = false;
    let mut chunk = [0_u8; 8 * 1024];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                let remaining = max_retained_bytes.saturating_sub(retained.len());
                let to_copy = read.min(remaining);
                if to_copy > 0 {
                    retained.extend_from_slice(&chunk[..to_copy]);
                }
                if to_copy < read {
                    truncated = true;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    (retained, truncated)
}

fn run_ocr_child(
    mut child: std::process::Child,
    timeout: Duration,
    cancel: &AtomicBool,
    correlation_id: Uuid,
    started: Instant,
) -> OcrWorkerOutcome {
    // Drain both anonymous pipes concurrently before waiting so dense OCR JSON (> 4 KiB on
    // Windows) and ONNX Runtime stderr chatter can never deadlock the child in WriteFile.
    let stdout_handle = child.stdout.take().map(|out| {
        std::thread::Builder::new()
            .name("nxtools-ocr-stdout".to_owned())
            .spawn(move || drain_pipe_bounded(out, OCR_WORKER_MAX_STDOUT_BYTES))
    });
    let stderr_handle = child.stderr.take().map(|err| {
        std::thread::Builder::new()
            .name("nxtools-ocr-stderr".to_owned())
            .spawn(move || drain_pipe_bounded(err, OCR_WORKER_MAX_STDERR_BYTES))
    });

    let wait_outcome = wait_child_with_timeout(&mut child, timeout, cancel);

    let (stdout, stdout_truncated) = match stdout_handle {
        Some(Ok(handle)) => handle.join().unwrap_or_else(|_| (Vec::new(), false)),
        _ => (Vec::new(), false),
    };
    let (stderr, stderr_truncated) = match stderr_handle {
        Some(Ok(handle)) => handle.join().unwrap_or_else(|_| (Vec::new(), false)),
        _ => (Vec::new(), false),
    };

    let status = match wait_outcome {
        WaitOutcome::Exited(status) => status,
        WaitOutcome::Cancelled => {
            info!(
                event = "clipboard.ocr.run.cancelled",
                %correlation_id,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "clipboard image OCR worker terminated after cancellation"
            );
            return OcrWorkerOutcome::Cancelled;
        }
        WaitOutcome::TimedOut => {
            warn!(
                event = "clipboard.ocr.run.failed",
                %correlation_id,
                reason = "timeout",
                stdout_bytes = stdout.len(),
                stderr_bytes = stderr.len(),
                elapsed_ms = started.elapsed().as_millis() as u64,
                "clipboard image OCR worker timed out"
            );
            return OcrWorkerOutcome::Failed("图片文字识别超时，请重试".to_owned());
        }
        WaitOutcome::Failed(error) => {
            warn!(
                event = "clipboard.ocr.run.failed",
                %correlation_id,
                reason = "wait_failed",
                elapsed_ms = started.elapsed().as_millis() as u64,
                "clipboard image OCR worker wait failed"
            );
            return OcrWorkerOutcome::Failed(format!("等待 OCR 工作进程失败：{error}"));
        }
    };

    if stdout_truncated {
        warn!(
            event = "clipboard.ocr.run.failed",
            %correlation_id,
            reason = "stdout_limit_exceeded",
            exit_code = ?status.code(),
            stdout_bytes = stdout.len(),
            stderr_bytes = stderr.len(),
            stderr_truncated,
            elapsed_ms = started.elapsed().as_millis() as u64,
            "clipboard image OCR worker output exceeded safe limit"
        );
        return OcrWorkerOutcome::Failed("OCR 工作进程输出超出大小上限".to_owned());
    }

    let parsed = parse_worker_output(&stdout);
    match parsed {
        Ok(WorkerOutput::Ok { recognition }) => {
            info!(
                event = "clipboard.ocr.run.completed",
                %correlation_id,
                line_count = recognition.lines.len(),
                char_count = recognition.text.chars().count(),
                stdout_bytes = stdout.len(),
                stderr_bytes = stderr.len(),
                stderr_truncated,
                worker_elapsed_ms = recognition.elapsed_ms,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "clipboard image OCR completed"
            );
            OcrWorkerOutcome::Completed(recognition)
        }
        Ok(WorkerOutput::Error { message }) => {
            warn!(
                event = "clipboard.ocr.run.failed",
                %correlation_id,
                reason = "worker_error",
                exit_code = ?status.code(),
                stderr_bytes = stderr.len(),
                stderr_truncated,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "clipboard image OCR worker returned an error"
            );
            OcrWorkerOutcome::Failed(message)
        }
        Err(parse_err) => {
            warn!(
                event = "clipboard.ocr.run.failed",
                %correlation_id,
                reason = "invalid_output",
                exit_code = ?status.code(),
                stdout_bytes = stdout.len(),
                stderr_bytes = stderr.len(),
                stderr_truncated,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "clipboard image OCR worker produced unexpected output"
            );
            OcrWorkerOutcome::Failed(if status.success() {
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
    cancel: &AtomicBool,
) -> WaitOutcome {
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return WaitOutcome::Cancelled;
        }
        match child.try_wait() {
            Ok(Some(status)) => return WaitOutcome::Exited(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return WaitOutcome::TimedOut;
                }
                std::thread::sleep(OCR_WORKER_POLL_INTERVAL);
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return WaitOutcome::Failed(error);
            }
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
    fn smart_paste_rejects_missing_pack_and_cancels_only_its_own_worker() {
        let dir = tempfile::tempdir().expect("isolated OCR directory");
        let mut state = ClipboardOcrState::new(&dir.path().join("config/config.json"));
        let id = Uuid::new_v4();
        assert!(
            state
                .start_smart_recognition(id, &dir.path().join("missing.png"))
                .is_err()
        );
        assert!(!state.has_active_worker());
        let overlay = state.begin_worker(Uuid::new_v4(), 1);
        let preview = state.begin_worker(id, 2);
        state.cancel_smart_recognition(id);
        assert!(preview.cancel_flag().load(Ordering::SeqCst));
        assert!(!overlay.cancel_flag().load(Ordering::SeqCst));
        assert!(
            state
                .finish_smart_recognition(
                    id,
                    OcrWorkerOutcome::Completed(OcrRecognition {
                        lines: vec![],
                        text: "late".into(),
                        image_width: 1,
                        image_height: 1,
                        elapsed_ms: 1,
                    })
                )
                .is_err()
        );
        assert_eq!(state.active_workers, 1);
    }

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

        for (idx, path) in paths.iter().enumerate().take(4) {
            state.store_cached_recognition(path, make_rec(&format!("line-{idx}")));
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

    #[cfg(windows)]
    #[test]
    fn ocr_subprocess_drains_large_stdout_and_stderr_without_pipe_deadlock() {
        let dir = tempfile::tempdir().expect("tempdir");
        let lines: Vec<nxtools_ocr::OcrLine> = (0..600)
            .map(|idx| nxtools_ocr::OcrLine {
                text: format!(
                    "Dense OCR line {idx:04} with enough text to exceed Windows 4KB pipe buffer"
                ),
                score: 0.98,
                quad: [
                    [10.0, idx as f32 * 18.0],
                    [920.0, idx as f32 * 18.0],
                    [920.0, idx as f32 * 18.0 + 16.0],
                    [10.0, idx as f32 * 18.0 + 16.0],
                ],
            })
            .collect();
        let expected = OcrRecognition {
            text: lines
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            lines,
            image_width: 1920,
            image_height: 10800,
            elapsed_ms: 123,
        };
        let payload = serde_json::to_string(&WorkerOutput::Ok {
            recognition: expected.clone(),
        })
        .expect("serialize large worker output");
        assert!(
            payload.len() > 64 * 1024,
            "test JSON payload must exceed 64 KiB (got {} bytes)",
            payload.len()
        );
        let payload_path = dir.path().join("ocr_payload.json");
        std::fs::write(&payload_path, &payload).expect("write payload json");

        let mut command = std::process::Command::new("powershell.exe");
        command
            .arg("-NoProfile")
            .arg("-NonInteractive")
            .arg("-Command")
            .arg(
                "[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); \
                 $err=('E'*24576); \
                 [Console]::Error.Write($err); \
                 [Console]::Error.Flush(); \
                 $json=[System.IO.File]::ReadAllText($env:OCR_TEST_JSON, [System.Text.UTF8Encoding]::new($false)); \
                 [Console]::Out.WriteLine($json); \
                 [Console]::Out.Flush()",
            )
            .env("OCR_TEST_JSON", &payload_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let child = command.spawn().expect("spawn powershell pipe fixture");
        let cancel = AtomicBool::new(false);
        let outcome = run_ocr_child(
            child,
            Duration::from_secs(15),
            &cancel,
            Uuid::new_v4(),
            Instant::now(),
        );
        match outcome {
            OcrWorkerOutcome::Completed(recognition) => {
                assert_eq!(recognition.lines.len(), 600);
                assert_eq!(recognition.text, expected.text);
                assert_eq!(recognition.image_width, 1920);
                assert_eq!(recognition.image_height, 10800);
            }
            other => panic!("expected completed large OCR output without deadlock, got {other:?}"),
        }
    }

    #[cfg(windows)]
    #[test]
    fn ocr_subprocess_cancellation_kills_child_promptly_and_releases_active_worker() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut state = ClipboardOcrState::new(&dir.path().join("config").join("config.json"));
        let correlation_id = Uuid::new_v4();
        let signal = state.begin_worker(correlation_id, 1);
        assert!(state.has_active_worker());
        assert_eq!(state.active_workers, 1);

        let mut command = std::process::Command::new("ping.exe");
        command
            .arg("-n")
            .arg("30")
            .arg("127.0.0.1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let child = command.spawn().expect("spawn sleeping child process");
        let started = Instant::now();
        let handle = std::thread::spawn(move || {
            let outcome = run_ocr_child(
                child,
                Duration::from_secs(20),
                signal.cancel_flag(),
                correlation_id,
                started,
            );
            drop(signal);
            outcome
        });

        std::thread::sleep(Duration::from_millis(80));
        let cancel_started = Instant::now();
        assert_eq!(state.cancel_active_workers("overlay_closed"), 1);

        let outcome = handle.join().expect("join supervisor thread");
        let cancel_elapsed = cancel_started.elapsed();
        assert_eq!(outcome, OcrWorkerOutcome::Cancelled);
        assert!(
            cancel_elapsed < Duration::from_secs(3),
            "cancelled child should exit promptly, took {cancel_elapsed:?}"
        );

        state.finish_worker(correlation_id);
        assert!(!state.has_active_worker());
        assert_eq!(state.active_workers, 0);
    }

    #[cfg(windows)]
    #[gpui_kit::test]
    fn quit_shutdown_drain_waits_for_active_child_and_bounds_stuck_workers(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use std::cell::RefCell;
        use std::rc::Rc;

        cx.executor().allow_parking();
        let dir = tempfile::tempdir().expect("tempdir");
        let mut state = ClipboardOcrState::new(&dir.path().join("config").join("config.json"));

        // 1. Active child process is killed and reaped before wait_for_workers_shutdown returns true.
        let correlation_id = Uuid::new_v4();
        let signal = state.begin_worker(correlation_id, 1);
        let mut command = std::process::Command::new("ping.exe");
        command
            .arg("-n")
            .arg("30")
            .arg("127.0.0.1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let child = command.spawn().expect("spawn quit-drain child");
        let started = Instant::now();
        let supervisor = std::thread::spawn(move || {
            let outcome = run_ocr_child(
                child,
                Duration::from_secs(20),
                signal.cancel_flag(),
                correlation_id,
                started,
            );
            drop(signal);
            outcome
        });

        std::thread::sleep(Duration::from_millis(60));
        let waiters = state.cancel_and_collect_waiters("app_quit");
        assert_eq!(waiters.len(), 1);

        let completed = Rc::new(RefCell::new(None));
        let completed_slot = Rc::clone(&completed);
        let executor = cx.background_executor.clone();
        cx.spawn(async move |_| {
            let drained =
                wait_for_workers_shutdown(waiters, &executor, OCR_QUIT_WAIT_TIMEOUT).await;
            *completed_slot.borrow_mut() = Some(drained);
        })
        .detach();

        let deadline = Instant::now() + Duration::from_secs(3);
        while completed.borrow().is_none() && Instant::now() < deadline {
            cx.run_until_parked();
            if completed.borrow().is_none() {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        assert_eq!(
            *completed.borrow(),
            Some(true),
            "quit drain must observe real child termination"
        );
        assert_eq!(
            supervisor.join().expect("join supervisor"),
            OcrWorkerOutcome::Cancelled
        );
        state.finish_worker(correlation_id);

        // 2. An unresponsive worker is still bounded by OCR_QUIT_WAIT_TIMEOUT so app exit never hangs.
        let stuck_id = Uuid::new_v4();
        let _stuck_signal = state.begin_worker(stuck_id, 2);
        let stuck_waiters = state.cancel_and_collect_waiters("app_quit");
        assert_eq!(stuck_waiters.len(), 1);
        let bounded = Rc::new(RefCell::new(None));
        let bounded_slot = Rc::clone(&bounded);
        let executor = cx.background_executor.clone();
        cx.spawn(async move |_| {
            let drained =
                wait_for_workers_shutdown(stuck_waiters, &executor, OCR_QUIT_WAIT_TIMEOUT).await;
            *bounded_slot.borrow_mut() = Some(drained);
        })
        .detach();

        cx.run_until_parked();
        assert_eq!(
            *bounded.borrow(),
            None,
            "quit drain should remain waiting before timeout elapses"
        );
        cx.executor().advance_clock(OCR_QUIT_WAIT_TIMEOUT);
        cx.run_until_parked();
        assert_eq!(
            *bounded.borrow(),
            Some(false),
            "quit drain must return false once bounded timeout elapses"
        );
    }
}
