//! Worker-only image intake shared by the reader and offline export.

mod cache;
mod decode;
mod remote;
mod svg;
#[cfg(test)]
mod tests;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui_kit::{Image, ImageFormat};
use nxtools_network::NetworkPolicy;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const TOO_LARGE: &str = "图片大小或尺寸超出限制";
const CANCELLED: &str = "图片加载已取消";
const INVALID: &str = "图片解码失败";
const UNSUPPORTED: &str = "不支持的图片格式";

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(super) enum Source {
    Local(PathBuf),
    Remote(String),
    Data(String),
}

#[derive(Clone)]
pub(super) struct Loaded {
    pub bytes: Arc<Vec<u8>>,
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
    pub decoded_bytes: u64,
    pub image: Arc<Image>,
}

pub(super) fn load(
    source: &Source,
    policy: Option<&NetworkPolicy>,
) -> Result<Loaded, &'static str> {
    load_cancellable(source, policy, &AtomicBool::new(false))
}

/// Call on a non-Tokio worker. Set `cancelled` to true when the owning generation retires.
pub(super) fn load_cancellable(
    source: &Source,
    policy: Option<&NetworkPolicy>,
    cancelled: &AtomicBool,
) -> Result<Loaded, &'static str> {
    current(cancelled)?;
    let (bytes, declared) = match source {
        Source::Local(path) => (read_local(path, cancelled)?, None),
        Source::Data(uri) => {
            let (bytes, mime) = read_data(uri)?;
            (bytes, Some(mime))
        }
        Source::Remote(url) => {
            return remote::load(url, policy.ok_or("未启用网络图片加载")?, cancelled);
        }
    };
    current(cancelled)?;
    let (loaded, hit) = match cache::find(None, &bytes) {
        Some(loaded) => (loaded, true),
        None => (
            decode::validate(bytes, declared.is_none(), cancelled)?,
            false,
        ),
    };
    if declared.is_some_and(|format| format != loaded.image.format) {
        return Err("图片类型与内容不符");
    }
    current(cancelled)?;
    if !hit {
        cache::insert(None, &loaded);
    }
    Ok(loaded)
}

fn current(cancelled: &AtomicBool) -> Result<(), &'static str> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(CANCELLED);
    }
    Ok(())
}

fn read_local(path: &Path, cancelled: &AtomicBool) -> Result<Vec<u8>, &'static str> {
    const READ_ERROR: &str = "无法读取本地图片";
    #[cfg(windows)]
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next()
        && !matches!(
            prefix.kind(),
            std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
        )
    {
        return Err(READ_ERROR);
    }
    let mut file = File::open(path).map_err(|_| READ_ERROR)?;
    let metadata = file.metadata().map_err(|_| READ_ERROR)?;
    if !metadata.is_file() {
        return Err(READ_ERROR);
    }
    if metadata.len() > MAX_BYTES as u64 {
        return Err(TOO_LARGE);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    let mut buffer = [0; 32 * 1024];
    loop {
        current(cancelled)?;
        let count = file.read(&mut buffer).map_err(|_| READ_ERROR)?;
        if count == 0 {
            return Ok(bytes);
        }
        if count > MAX_BYTES - bytes.len() {
            return Err(TOO_LARGE);
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
}

fn read_data(uri: &str) -> Result<(Vec<u8>, ImageFormat), &'static str> {
    const INVALID_DATA: &str = "内嵌图片数据无效";
    const MAX_BASE64: usize = MAX_BYTES.div_ceil(3) * 4;
    if uri.len() > MAX_BASE64 + 64 {
        return Err(TOO_LARGE);
    }
    let (header, payload) = uri.split_once(',').ok_or(INVALID_DATA)?;
    if header.len() > 64 || payload.len() > MAX_BASE64 {
        return Err(TOO_LARGE);
    }
    let header = header.to_ascii_lowercase();
    let format = header
        .strip_prefix("data:")
        .and_then(|mime| mime.strip_suffix(";base64"))
        .and_then(ImageFormat::from_mime_type)
        .filter(|format| *format != ImageFormat::Svg)
        .ok_or(INVALID_DATA)?;
    let bytes = STANDARD.decode(payload).map_err(|_| INVALID_DATA)?;
    if bytes.len() > MAX_BYTES {
        return Err(TOO_LARGE);
    }
    Ok((bytes, format))
}
