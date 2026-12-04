//! Optional offline PaddleOCR (PP-OCRv5) extension pack installer and dynamic ONNX Runtime engine.

pub mod geometry;
pub mod pack;
pub mod pipeline;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use pack::{
    DEFAULT_PACK_VERSION, OCR_PACK_SUBDIR, OcrInstallPhase, OcrInstallProgress, OcrPackArtifact,
    OcrPackInspection, OcrPackManifest, OcrPackSources, default_pack_dir, inspect_pack,
    install_pack, is_pack_installed, uninstall_pack,
};
pub use pipeline::recognize_image_file;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OcrLine {
    pub text: String,
    pub score: f32,
    /// Four clockwise corners `[x, y]` in original image pixel coordinates:
    /// `[top-left, top-right, bottom-right, bottom-left]`.
    #[serde(default)]
    pub quad: [[f32; 2]; 4],
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OcrRecognition {
    pub lines: Vec<OcrLine>,
    pub text: String,
    #[serde(default)]
    pub image_width: u32,
    #[serde(default)]
    pub image_height: u32,
    pub elapsed_ms: u64,
}

#[derive(Debug, Error)]
pub enum OcrError {
    #[error("OCR 扩展包未安装或不完整：{0}")]
    PackNotInstalled(String),
    #[error("下载已取消")]
    Cancelled,
    #[error("下载失败：{0}")]
    Download(String),
    #[error("校验失败（{file}）：期望 {expected}，实际 {actual}")]
    ChecksumMismatch {
        file: String,
        expected: String,
        actual: String,
    },
    #[error("解压运行时失败：{0}")]
    Archive(String),
    #[error("图片读取失败：{0}")]
    Image(String),
    #[error("OCR 推理失败：{0}")]
    Inference(String),
    #[error("文件读写失败：{0}")]
    Io(#[from] std::io::Error),
}
