use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{info, warn};
use uuid::Uuid;
use zip::ZipArchive;

use crate::OcrError;

pub const OCR_PACK_SUBDIR: &str = "tools/clipboard-ocr";
pub const DEFAULT_PACK_VERSION: &str = "PP-OCRv5 Mobile · ONNX Runtime 1.22.1";
pub const MANIFEST_FILE: &str = "manifest.json";
pub const ORT_DLL_FILE: &str = "onnxruntime.dll";
pub const ORT_PROVIDERS_SHARED_DLL_FILE: &str = "onnxruntime_providers_shared.dll";
pub const DET_MODEL_FILE: &str = "ch_PP-OCRv5_mobile_det.onnx";
pub const CLS_MODEL_FILE: &str = "ch_ppocr_mobile_v2.0_cls_infer.onnx";
pub const REC_MODEL_FILE: &str = "ch_PP-OCRv5_rec_mobile_infer.onnx";
pub const REC_DICT_FILE: &str = "ppocrv5_dict.txt";

const PACK_SCHEMA_VERSION: u32 = 1;
const MAX_ARTIFACT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_WHEEL_ENTRY_BYTES: u64 = 64 * 1024 * 1024;
const WHEEL_ORT_DLL_ENTRY: &str = "onnxruntime/capi/onnxruntime.dll";
const WHEEL_PROVIDERS_DLL_ENTRY: &str = "onnxruntime/capi/onnxruntime_providers_shared.dll";
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);

pub const REQUIRED_PACK_FILES: [&str; 6] = [
    ORT_DLL_FILE,
    ORT_PROVIDERS_SHARED_DLL_FILE,
    DET_MODEL_FILE,
    CLS_MODEL_FILE,
    REC_MODEL_FILE,
    REC_DICT_FILE,
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OcrPackArtifact {
    pub file_name: String,
    pub url: String,
    pub sha256: String,
    pub estimated_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrPackSources {
    pub pack_version: String,
    pub runtime_wheel: OcrPackArtifact,
    pub det_model: OcrPackArtifact,
    pub cls_model: OcrPackArtifact,
    pub rec_model: OcrPackArtifact,
    pub rec_dict: OcrPackArtifact,
}

impl Default for OcrPackSources {
    fn default() -> Self {
        Self {
            pack_version: DEFAULT_PACK_VERSION.to_owned(),
            runtime_wheel: OcrPackArtifact {
                file_name: "onnxruntime-1.22.1-cp310-cp310-win_amd64.whl".to_owned(),
                url: "https://files.pythonhosted.org/packages/de/90/d6a1eb9b47e66a18afe7d1cf7cf0b2ef966ffa6f44d9f32d94c2be2860fb/onnxruntime-1.22.1-cp310-cp310-win_amd64.whl".to_owned(),
                sha256: "01e2f21b2793eb0c8642d2be3cee34cc7d96b85f45f6615e4e220424158877ce".to_owned(),
                estimated_bytes: 12_689_001,
            },
            det_model: OcrPackArtifact {
                file_name: DET_MODEL_FILE.to_owned(),
                url: "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.6.0/onnx/PP-OCRv5/det/ch_PP-OCRv5_mobile_det.onnx".to_owned(),
                sha256: "4d97c44a20d30a81aad087d6a396b08f786c4635742afc391f6621f5c6ae78ae".to_owned(),
                estimated_bytes: 4_790_000,
            },
            cls_model: OcrPackArtifact {
                file_name: CLS_MODEL_FILE.to_owned(),
                url: "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.6.0/onnx/PP-OCRv4/cls/ch_ppocr_mobile_v2.0_cls_infer.onnx".to_owned(),
                sha256: "e47acedf663230f8863ff1ab0e64dd2d82b838fceb5957146dab185a89d6215c".to_owned(),
                estimated_bytes: 580_000,
            },
            rec_model: OcrPackArtifact {
                file_name: REC_MODEL_FILE.to_owned(),
                url: "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.6.0/onnx/PP-OCRv5/rec/ch_PP-OCRv5_rec_mobile_infer.onnx".to_owned(),
                sha256: "5825fc7ebf84ae7a412be049820b4d86d77620f204a041697b0494669b1742c5".to_owned(),
                estimated_bytes: 16_500_000,
            },
            rec_dict: OcrPackArtifact {
                file_name: REC_DICT_FILE.to_owned(),
                url: "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.6.0/paddle/PP-OCRv5/rec/ch_PP-OCRv5_rec_mobile_infer/ppocrv5_dict.txt".to_owned(),
                sha256: "d1979e9f794c464c0d2e0b70a7fe14dd978e9dc644c0e71f14158cdf8342af1b".to_owned(),
                estimated_bytes: 74_012,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OcrPackManifest {
    pub schema_version: u32,
    pub pack_version: String,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrPackInspection {
    pub installed: bool,
    pub pack_dir: PathBuf,
    pub pack_version: Option<String>,
    pub total_bytes: u64,
    pub missing_files: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcrInstallPhase {
    DownloadingRuntime,
    ExtractingRuntime,
    DownloadingModels,
    Publishing,
}

impl OcrInstallPhase {
    pub const fn label(self) -> &'static str {
        match self {
            Self::DownloadingRuntime => "正在下载 ONNX Runtime 运行时…",
            Self::ExtractingRuntime => "正在解压运行时组件…",
            Self::DownloadingModels => "正在下载 PP-OCRv5 识别模型…",
            Self::Publishing => "正在校验并完成安装…",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OcrInstallProgress {
    pub phase: OcrInstallPhase,
    pub step_index: usize,
    pub total_steps: usize,
    pub current_item: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub overall_percent: f32,
}

pub fn default_pack_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("tools").join("clipboard-ocr")
}

pub fn is_pack_installed(pack_dir: &Path) -> bool {
    let manifest_path = pack_dir.join(MANIFEST_FILE);
    if !file_non_empty(&manifest_path) {
        return false;
    }
    REQUIRED_PACK_FILES
        .iter()
        .all(|name| file_non_empty(&pack_dir.join(name)))
}

pub fn inspect_pack(pack_dir: &Path) -> OcrPackInspection {
    let mut missing_files = Vec::new();
    let mut total_bytes = 0_u64;
    let manifest_path = pack_dir.join(MANIFEST_FILE);
    let manifest = fs::read(&manifest_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<OcrPackManifest>(&bytes).ok())
        .filter(|manifest| manifest.schema_version == PACK_SCHEMA_VERSION);
    if manifest.is_none() {
        missing_files.push(MANIFEST_FILE.to_owned());
    }
    for name in REQUIRED_PACK_FILES {
        let path = pack_dir.join(name);
        match fs::metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() > 0 => {
                total_bytes = total_bytes.saturating_add(meta.len());
            }
            _ => missing_files.push(name.to_owned()),
        }
    }
    OcrPackInspection {
        installed: missing_files.is_empty(),
        pack_dir: pack_dir.to_path_buf(),
        pack_version: manifest.map(|m| m.pack_version),
        total_bytes,
        missing_files,
    }
}

pub async fn install_pack<F>(
    pack_dir: &Path,
    sources: &OcrPackSources,
    client: &reqwest::Client,
    correlation_id: Uuid,
    cancel: Arc<AtomicBool>,
    mut on_progress: F,
) -> Result<OcrPackInspection, OcrError>
where
    F: FnMut(OcrInstallProgress),
{
    let started = Instant::now();
    info!(
        event = "clipboard.ocr.pack.install_started",
        %correlation_id,
        pack_version = %sources.pack_version,
        "clipboard OCR pack installation started"
    );
    let parent = pack_dir.parent().ok_or_else(|| {
        OcrError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "OCR 扩展包安装目录缺少父级路径",
        ))
    })?;
    fs::create_dir_all(parent)?;
    let staging = parent.join(format!(".clipboard-ocr.staging-{}", Uuid::new_v4()));
    fs::create_dir_all(&staging)?;

    let install_result = install_into_staging(
        &staging,
        sources,
        client,
        correlation_id,
        &cancel,
        &mut on_progress,
    )
    .await;

    if let Err(error) = install_result {
        let _ = fs::remove_dir_all(&staging);
        match &error {
            OcrError::Cancelled => info!(
                event = "clipboard.ocr.pack.install_cancelled",
                %correlation_id,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "clipboard OCR pack installation cancelled"
            ),
            _ => warn!(
                event = "clipboard.ocr.pack.install_failed",
                %correlation_id,
                elapsed_ms = started.elapsed().as_millis() as u64,
                error = %error,
                "clipboard OCR pack installation failed"
            ),
        }
        return Err(error);
    }

    on_progress(OcrInstallProgress {
        phase: OcrInstallPhase::Publishing,
        step_index: 5,
        total_steps: 5,
        current_item: "完成安装".to_owned(),
        downloaded_bytes: 0,
        total_bytes: None,
        overall_percent: 98.0,
    });

    if let Err(error) = publish_staging_dir(&staging, pack_dir) {
        let _ = fs::remove_dir_all(&staging);
        warn!(
            event = "clipboard.ocr.pack.install_failed",
            %correlation_id,
            elapsed_ms = started.elapsed().as_millis() as u64,
            error = %error,
            "clipboard OCR pack publish failed"
        );
        return Err(error);
    }

    let inspection = inspect_pack(pack_dir);
    if !inspection.installed {
        return Err(OcrError::PackNotInstalled(format!(
            "安装后缺少文件：{}",
            inspection.missing_files.join(", ")
        )));
    }
    info!(
        event = "clipboard.ocr.pack.install_completed",
        %correlation_id,
        total_bytes = inspection.total_bytes,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "clipboard OCR pack installed"
    );
    Ok(inspection)
}

pub fn uninstall_pack(pack_dir: &Path, correlation_id: Uuid) -> Result<(), OcrError> {
    let started = Instant::now();
    if pack_dir.exists() {
        fs::remove_dir_all(pack_dir)?;
    }
    if let Some(parent) = pack_dir.parent()
        && let Ok(entries) = fs::read_dir(parent)
    {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let text = name.to_string_lossy();
            if text.starts_with(".clipboard-ocr.staging-")
                || text.starts_with(".clipboard-ocr.backup-")
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
    info!(
        event = "clipboard.ocr.pack.uninstall_completed",
        %correlation_id,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "clipboard OCR pack uninstalled"
    );
    Ok(())
}

async fn install_into_staging<F>(
    staging: &Path,
    sources: &OcrPackSources,
    client: &reqwest::Client,
    correlation_id: Uuid,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<(), OcrError>
where
    F: FnMut(OcrInstallProgress),
{
    let total_estimated: u64 = [
        &sources.runtime_wheel,
        &sources.det_model,
        &sources.cls_model,
        &sources.rec_model,
        &sources.rec_dict,
    ]
    .iter()
    .map(|artifact| artifact.estimated_bytes)
    .sum();
    let mut completed_estimated = 0_u64;

    // Step 1: Download & extract ONNX Runtime DLLs from the verified wheel archive.
    let wheel_path = staging.join(&sources.runtime_wheel.file_name);
    download_verified_artifact(
        client,
        &sources.runtime_wheel,
        &wheel_path,
        OcrInstallPhase::DownloadingRuntime,
        1,
        5,
        completed_estimated,
        total_estimated,
        cancel,
        on_progress,
    )
    .await?;
    completed_estimated = completed_estimated.saturating_add(sources.runtime_wheel.estimated_bytes);

    check_cancelled(cancel)?;
    on_progress(OcrInstallProgress {
        phase: OcrInstallPhase::ExtractingRuntime,
        step_index: 1,
        total_steps: 5,
        current_item: ORT_DLL_FILE.to_owned(),
        downloaded_bytes: 0,
        total_bytes: None,
        overall_percent: overall_ratio(completed_estimated, 0, 0, total_estimated) * 95.0,
    });
    extract_runtime_from_wheel(&wheel_path, staging)?;
    let _ = fs::remove_file(&wheel_path);
    info!(
        event = "clipboard.ocr.pack.runtime_ready",
        %correlation_id,
        "extracted verified ONNX Runtime DLLs"
    );

    // Steps 2-5: Download & verify PP-OCRv5 models and dictionary.
    let model_artifacts = [
        (&sources.det_model, DET_MODEL_FILE, 2usize),
        (&sources.cls_model, CLS_MODEL_FILE, 3usize),
        (&sources.rec_model, REC_MODEL_FILE, 4usize),
        (&sources.rec_dict, REC_DICT_FILE, 5usize),
    ];
    for (artifact, target_name, step_index) in model_artifacts {
        let target_path = staging.join(target_name);
        download_verified_artifact(
            client,
            artifact,
            &target_path,
            OcrInstallPhase::DownloadingModels,
            step_index,
            5,
            completed_estimated,
            total_estimated,
            cancel,
            on_progress,
        )
        .await?;
        completed_estimated = completed_estimated.saturating_add(artifact.estimated_bytes);
    }

    let mut total_bytes = 0_u64;
    for name in REQUIRED_PACK_FILES {
        let meta = fs::metadata(staging.join(name))?;
        total_bytes = total_bytes.saturating_add(meta.len());
    }
    let manifest = OcrPackManifest {
        schema_version: PACK_SCHEMA_VERSION,
        pack_version: sources.pack_version.clone(),
        total_bytes,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|error| OcrError::Io(io::Error::other(error.to_string())))?;
    let mut manifest_file = File::create(staging.join(MANIFEST_FILE))?;
    manifest_file.write_all(&manifest_bytes)?;
    manifest_file.sync_all()?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn download_verified_artifact<F>(
    client: &reqwest::Client,
    artifact: &OcrPackArtifact,
    destination: &Path,
    phase: OcrInstallPhase,
    step_index: usize,
    total_steps: usize,
    completed_estimated: u64,
    total_estimated: u64,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<u64, OcrError>
where
    F: FnMut(OcrInstallProgress),
{
    check_cancelled(cancel)?;
    on_progress(OcrInstallProgress {
        phase,
        step_index,
        total_steps,
        current_item: artifact.file_name.clone(),
        downloaded_bytes: 0,
        total_bytes: Some(artifact.estimated_bytes),
        overall_percent: overall_ratio(
            completed_estimated,
            0,
            artifact.estimated_bytes,
            total_estimated,
        ) * 95.0,
    });

    let mut request = client
        .get(&artifact.url)
        .timeout(DOWNLOAD_TIMEOUT)
        .header(reqwest::header::USER_AGENT, "NxTools-Clipboard-OCR/1.0");
    if artifact.url.contains("modelscope.cn") {
        request = request.header(reqwest::header::REFERER, "https://www.modelscope.cn/");
    }
    let mut response = request
        .send()
        .await
        .map_err(|error| OcrError::Download(format!("{}：{error}", artifact.file_name)))?;
    if !response.status().is_success() {
        return Err(OcrError::Download(format!(
            "{} 返回 HTTP {}",
            artifact.file_name,
            response.status()
        )));
    }
    let content_length = response.content_length();
    if let Some(len) = content_length
        && len > MAX_ARTIFACT_BYTES
    {
        return Err(OcrError::Download(format!(
            "{} 文件大小异常（{len} 字节）",
            artifact.file_name
        )));
    }

    let mut file = File::create(destination)?;
    let mut hasher = Sha256::new();
    let mut downloaded = 0_u64;
    let mut last_emit = Instant::now();

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| OcrError::Download(format!("读取 {} 失败：{error}", artifact.file_name)))?
    {
        check_cancelled(cancel)?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        if downloaded > MAX_ARTIFACT_BYTES {
            return Err(OcrError::Download(format!(
                "{} 超出最大允许大小",
                artifact.file_name
            )));
        }
        hasher.update(&chunk);
        file.write_all(&chunk)?;
        if last_emit.elapsed() >= Duration::from_millis(80) {
            let step_total = content_length
                .unwrap_or(artifact.estimated_bytes)
                .max(downloaded);
            let ratio = overall_ratio(
                completed_estimated,
                downloaded.min(artifact.estimated_bytes),
                step_total,
                total_estimated,
            );
            on_progress(OcrInstallProgress {
                phase,
                step_index,
                total_steps,
                current_item: artifact.file_name.clone(),
                downloaded_bytes: downloaded,
                total_bytes: content_length.or(Some(artifact.estimated_bytes)),
                overall_percent: (ratio * 95.0).clamp(0.0, 95.0),
            });
            last_emit = Instant::now();
        }
    }
    file.flush()?;
    file.sync_all()?;

    let actual_sha256 = format!("{:x}", hasher.finalize());
    if !actual_sha256.eq_ignore_ascii_case(&artifact.sha256) {
        let _ = fs::remove_file(destination);
        return Err(OcrError::ChecksumMismatch {
            file: artifact.file_name.clone(),
            expected: artifact.sha256.clone(),
            actual: actual_sha256,
        });
    }
    Ok(downloaded)
}

fn extract_runtime_from_wheel(wheel_path: &Path, staging: &Path) -> Result<(), OcrError> {
    let file = File::open(wheel_path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|error| OcrError::Archive(format!("无法打开运行时压缩包：{error}")))?;
    let targets = [
        (WHEEL_ORT_DLL_ENTRY, ORT_DLL_FILE),
        (WHEEL_PROVIDERS_DLL_ENTRY, ORT_PROVIDERS_SHARED_DLL_FILE),
    ];
    for (entry_name, output_name) in targets {
        let mut entry = archive.by_name(entry_name).map_err(|error| {
            OcrError::Archive(format!("运行时压缩包缺少 {entry_name}：{error}"))
        })?;
        if entry.size() == 0 || entry.size() > MAX_WHEEL_ENTRY_BYTES {
            return Err(OcrError::Archive(format!(
                "{entry_name} 大小异常（{} 字节）",
                entry.size()
            )));
        }
        let mut out = File::create(staging.join(output_name))?;
        let mut limited = entry.by_ref().take(MAX_WHEEL_ENTRY_BYTES + 1);
        let written = io::copy(&mut limited, &mut out)?;
        if written == 0 || written > MAX_WHEEL_ENTRY_BYTES {
            return Err(OcrError::Archive(format!("{output_name} 解压字节数异常")));
        }
        out.sync_all()?;
    }
    Ok(())
}

fn publish_staging_dir(staging: &Path, destination: &Path) -> Result<(), OcrError> {
    let backup = if destination.exists() {
        let parent = destination.parent().ok_or_else(|| {
            OcrError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "目标安装目录缺少父路径",
            ))
        })?;
        let backup_path = parent.join(format!(".clipboard-ocr.backup-{}", Uuid::new_v4()));
        fs::rename(destination, &backup_path)?;
        Some(backup_path)
    } else {
        None
    };

    if let Err(error) = fs::rename(staging, destination) {
        if let Some(backup_path) = backup {
            let _ = fs::rename(backup_path, destination);
        }
        return Err(OcrError::Io(error));
    }

    if let Some(backup_path) = backup {
        let _ = fs::remove_dir_all(backup_path);
    }
    Ok(())
}

fn check_cancelled(cancel: &AtomicBool) -> Result<(), OcrError> {
    if cancel.load(Ordering::Relaxed) {
        Err(OcrError::Cancelled)
    } else {
        Ok(())
    }
}

fn file_non_empty(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

fn overall_ratio(completed: u64, step_done: u64, _step_total: u64, total: u64) -> f32 {
    if total == 0 {
        return 0.0;
    }
    (completed.saturating_add(step_done) as f32 / total as f32).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use zip::write::SimpleFileOptions;

    fn sha256_hex(bytes: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        format!("{:x}", hasher.finalize())
    }

    fn build_fake_wheel(ort_bytes: &[u8], providers_bytes: &[u8]) -> Vec<u8> {
        let mut cursor = io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = SimpleFileOptions::default();
            writer
                .start_file(WHEEL_ORT_DLL_ENTRY, options)
                .expect("start ort dll");
            writer.write_all(ort_bytes).expect("write ort dll");
            writer
                .start_file(WHEEL_PROVIDERS_DLL_ENTRY, options)
                .expect("start providers dll");
            writer
                .write_all(providers_bytes)
                .expect("write providers dll");
            writer.finish().expect("finish zip");
        }
        cursor.into_inner()
    }

    async fn spawn_fixture_server(files: HashMap<String, Vec<u8>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind local test server");
        let addr = listener.local_addr().expect("local addr");
        let files = Arc::new(files);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let files = Arc::clone(&files);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let Ok(read) = socket.read(&mut buf).await else {
                        return;
                    };
                    let request = String::from_utf8_lossy(&buf[..read]);
                    let path = request
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    if let Some(body) = files.get(path) {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(body).await;
                    } else {
                        let _ = socket
                            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                    }
                });
            }
        });
        format!("http://{addr}")
    }

    fn fixture_sources(base_url: &str, files: &mut HashMap<String, Vec<u8>>) -> OcrPackSources {
        let wheel = build_fake_wheel(b"fake-onnxruntime-dll", b"fake-providers-dll");
        let det = b"fake-det-onnx".to_vec();
        let cls = b"fake-cls-onnx".to_vec();
        let rec = b"fake-rec-onnx".to_vec();
        let dict = "中\n文\nA\n".as_bytes().to_vec();

        files.insert("/ort.whl".to_owned(), wheel.clone());
        files.insert("/det.onnx".to_owned(), det.clone());
        files.insert("/cls.onnx".to_owned(), cls.clone());
        files.insert("/rec.onnx".to_owned(), rec.clone());
        files.insert("/dict.txt".to_owned(), dict.clone());

        OcrPackSources {
            pack_version: "test-pack-v1".to_owned(),
            runtime_wheel: OcrPackArtifact {
                file_name: "ort.whl".to_owned(),
                url: format!("{base_url}/ort.whl"),
                sha256: sha256_hex(&wheel),
                estimated_bytes: wheel.len() as u64,
            },
            det_model: OcrPackArtifact {
                file_name: DET_MODEL_FILE.to_owned(),
                url: format!("{base_url}/det.onnx"),
                sha256: sha256_hex(&det),
                estimated_bytes: det.len() as u64,
            },
            cls_model: OcrPackArtifact {
                file_name: CLS_MODEL_FILE.to_owned(),
                url: format!("{base_url}/cls.onnx"),
                sha256: sha256_hex(&cls),
                estimated_bytes: cls.len() as u64,
            },
            rec_model: OcrPackArtifact {
                file_name: REC_MODEL_FILE.to_owned(),
                url: format!("{base_url}/rec.onnx"),
                sha256: sha256_hex(&rec),
                estimated_bytes: rec.len() as u64,
            },
            rec_dict: OcrPackArtifact {
                file_name: REC_DICT_FILE.to_owned(),
                url: format!("{base_url}/dict.txt"),
                sha256: sha256_hex(&dict),
                estimated_bytes: dict.len() as u64,
            },
        }
    }

    #[tokio::test]
    async fn install_verify_inspect_and_uninstall_round_trip() {
        let temp = tempfile::tempdir().expect("temp dir");
        let pack_dir = default_pack_dir(temp.path());
        assert!(!is_pack_installed(&pack_dir));

        let mut files = HashMap::new();
        let placeholder_sources = fixture_sources("http://placeholder", &mut files);
        let base_url = spawn_fixture_server(files).await;
        let mut sources = placeholder_sources;
        sources.runtime_wheel.url = sources
            .runtime_wheel
            .url
            .replace("http://placeholder", &base_url);
        sources.det_model.url = sources
            .det_model
            .url
            .replace("http://placeholder", &base_url);
        sources.cls_model.url = sources
            .cls_model
            .url
            .replace("http://placeholder", &base_url);
        sources.rec_model.url = sources
            .rec_model
            .url
            .replace("http://placeholder", &base_url);
        sources.rec_dict.url = sources
            .rec_dict
            .url
            .replace("http://placeholder", &base_url);

        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("client");
        let mut phases = Vec::new();
        let inspection = install_pack(
            &pack_dir,
            &sources,
            &client,
            Uuid::new_v4(),
            Arc::new(AtomicBool::new(false)),
            |progress| phases.push(progress.phase),
        )
        .await
        .expect("pack install succeeds");

        assert!(inspection.installed);
        assert!(is_pack_installed(&pack_dir));
        assert_eq!(inspection.pack_version.as_deref(), Some("test-pack-v1"));
        assert!(phases.contains(&OcrInstallPhase::DownloadingRuntime));
        assert!(phases.contains(&OcrInstallPhase::ExtractingRuntime));
        assert!(phases.contains(&OcrInstallPhase::DownloadingModels));
        assert!(phases.contains(&OcrInstallPhase::Publishing));
        assert_eq!(
            fs::read(pack_dir.join(ORT_DLL_FILE)).expect("ort dll"),
            b"fake-onnxruntime-dll"
        );

        uninstall_pack(&pack_dir, Uuid::new_v4()).expect("uninstall succeeds");
        assert!(!is_pack_installed(&pack_dir));
        assert!(!pack_dir.exists());
    }

    #[tokio::test]
    async fn checksum_mismatch_and_cancellation_leave_no_partial_pack() {
        let temp = tempfile::tempdir().expect("temp dir");
        let pack_dir = default_pack_dir(temp.path());

        let mut files = HashMap::new();
        let mut sources = fixture_sources("http://placeholder", &mut files);
        let base_url = spawn_fixture_server(files).await;
        sources.runtime_wheel.url = sources
            .runtime_wheel
            .url
            .replace("http://placeholder", &base_url);
        sources.det_model.url = sources
            .det_model
            .url
            .replace("http://placeholder", &base_url);
        sources.det_model.sha256 = "0".repeat(64);
        sources.cls_model.url = sources
            .cls_model
            .url
            .replace("http://placeholder", &base_url);
        sources.rec_model.url = sources
            .rec_model
            .url
            .replace("http://placeholder", &base_url);
        sources.rec_dict.url = sources
            .rec_dict
            .url
            .replace("http://placeholder", &base_url);

        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("client");
        let mismatch = install_pack(
            &pack_dir,
            &sources,
            &client,
            Uuid::new_v4(),
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .await;
        assert!(matches!(mismatch, Err(OcrError::ChecksumMismatch { .. })));
        assert!(!is_pack_installed(&pack_dir));
        assert!(!pack_dir.exists());

        let cancelled = install_pack(
            &pack_dir,
            &sources,
            &client,
            Uuid::new_v4(),
            Arc::new(AtomicBool::new(true)),
            |_| {},
        )
        .await;
        assert!(matches!(cancelled, Err(OcrError::Cancelled)));
        assert!(!is_pack_installed(&pack_dir));
    }
}
