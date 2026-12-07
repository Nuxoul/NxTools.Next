use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use nxtools_clipboard::ClipboardItem;

fn image_format_from_extension(path: &Path) -> Option<ImageFormat> {
    let ext = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|ext| ext.trim().to_ascii_lowercase())?;
    match ext.as_str() {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::WebP),
        "bmp" => Some(ImageFormat::Bmp),
        "gif" => Some(ImageFormat::Gif),
        _ => None,
    }
}

fn flatten_rgba_to_rgb_white(image: &DynamicImage) -> RgbImage {
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let mut rgb = RgbImage::new(width, height);
    for (x, y, pixel) in rgba.enumerate_pixels() {
        let [r, g, b, a] = pixel.0;
        let alpha = u16::from(a);
        let inv = 255 - alpha;
        let out_r = ((u16::from(r) * alpha + 255 * inv + 127) / 255) as u8;
        let out_g = ((u16::from(g) * alpha + 255 * inv + 127) / 255) as u8;
        let out_b = ((u16::from(b) * alpha + 255 * inv + 127) / 255) as u8;
        rgb.put_pixel(x, y, Rgb([out_r, out_g, out_b]));
    }
    rgb
}

fn write_image_payload_to_temp(
    source_path: &Path,
    destination_path: &Path,
    temp_path: &Path,
) -> Result<()> {
    let target_format = image_format_from_extension(destination_path);
    let source_format = image::ImageReader::open(source_path)
        .ok()
        .and_then(|reader| reader.with_guessed_format().ok())
        .and_then(|reader| reader.format())
        .or_else(|| image_format_from_extension(source_path));
    if target_format.is_none() || target_format == source_format {
        fs::copy(source_path, temp_path)
            .with_context(|| format!("写入临时图片失败：{}", temp_path.display()))?;
        return Ok(());
    }
    let target_format = target_format.expect("checked target_format");
    let decoded = image::ImageReader::open(source_path)
        .with_context(|| format!("读取源图片失败：{}", source_path.display()))?
        .with_guessed_format()
        .with_context(|| format!("识别源图片格式失败：{}", source_path.display()))?
        .decode()
        .with_context(|| format!("解码源图片失败：{}", source_path.display()))?;
    let file = File::create(temp_path)
        .with_context(|| format!("创建临时图片失败：{}", temp_path.display()))?;
    let mut writer = BufWriter::new(file);
    match target_format {
        ImageFormat::Jpeg => {
            let flattened = DynamicImage::ImageRgb8(flatten_rgba_to_rgb_white(&decoded));
            flattened
                .write_to(&mut writer, ImageFormat::Jpeg)
                .with_context(|| format!("编码 JPEG 失败：{}", temp_path.display()))?;
        }
        format => {
            decoded
                .write_to(&mut writer, format)
                .with_context(|| format!("转换图片格式失败：{}", temp_path.display()))?;
        }
    }
    Ok(())
}

pub(crate) fn suggested_image_file_name(entry: &ClipboardItem) -> String {
    let ext = Path::new(&entry.image_path)
        .extension()
        .and_then(|value| value.to_str())
        .map(str::trim)
        .filter(|ext| !ext.is_empty() && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
        .unwrap_or("png")
        .to_ascii_lowercase();
    format!("nxtools-clip-{}.{ext}", entry.id)
}

pub(crate) fn export_clipboard_image_safely(
    source_path: &Path,
    destination_path: &Path,
) -> Result<PathBuf> {
    anyhow::ensure!(!source_path.as_os_str().is_empty(), "图片源路径为空");
    let source_meta = fs::symlink_metadata(source_path)
        .with_context(|| format!("读取源图片失败：{}", source_path.display()))?;
    anyhow::ensure!(
        !source_meta.file_type().is_symlink() && source_meta.is_file(),
        "源图片不是普通文件"
    );

    anyhow::ensure!(!destination_path.as_os_str().is_empty(), "保存路径不能为空");
    let Some(parent) = destination_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    else {
        anyhow::bail!("目标路径缺少有效父目录");
    };
    if parent.exists() {
        let parent_meta = fs::symlink_metadata(parent)
            .with_context(|| format!("检查目标目录失败：{}", parent.display()))?;
        anyhow::ensure!(
            !parent_meta.file_type().is_symlink() && parent_meta.is_dir(),
            "目标父目录无效"
        );
    } else {
        fs::create_dir_all(parent)
            .with_context(|| format!("创建目标目录失败：{}", parent.display()))?;
    }

    if let Ok(dest_meta) = fs::symlink_metadata(destination_path) {
        anyhow::ensure!(
            !dest_meta.file_type().is_symlink() && !dest_meta.is_dir(),
            "拒绝写入符号链接或目录路径"
        );
    }

    let file_name = destination_path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .context("目标文件名无效")?;
    let temp_path = parent.join(format!(
        ".{file_name}.{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    if let Err(error) = write_image_payload_to_temp(source_path, destination_path, &temp_path) {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    if let Err(error) = fs::rename(&temp_path, destination_path) {
        // Fallback when destination exists on Windows rename or cross-device nuance.
        if let Err(copy_err) = fs::copy(&temp_path, destination_path) {
            let _ = fs::remove_file(&temp_path);
            return Err(copy_err).with_context(|| {
                format!("保存图片失败：{error} / {}", destination_path.display())
            });
        }
        let _ = fs::remove_file(&temp_path);
    }
    Ok(destination_path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxtools_clipboard::ClipboardKind;

    #[test]
    fn safe_image_export_copies_bytes_and_rejects_missing_or_directory_target() {
        let temp = tempfile::tempdir().expect("tempdir");
        let source = temp.path().join("source.png");
        let payload = b"\x89PNG\r\n\x1a\nsynthetic-png-payload";
        fs::write(&source, payload).expect("write source png");

        let dest = temp.path().join("exports").join("saved.png");
        let saved = export_clipboard_image_safely(&source, &dest).expect("export image");
        assert_eq!(saved, dest);
        assert_eq!(fs::read(&dest).expect("read saved"), payload);

        // Overwrite after explicit user confirmation path still keeps valid bytes & no temp residue.
        let updated = b"\x89PNG\r\n\x1a\nupdated-png";
        fs::write(&source, updated).expect("update source");
        export_clipboard_image_safely(&source, &dest).expect("re-export");
        assert_eq!(fs::read(&dest).expect("read updated"), updated);
        let leftover_temps = fs::read_dir(dest.parent().expect("destination parent"))
            .expect("read export directory")
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftover_temps, 0);

        // Reject directory destination.
        assert!(export_clipboard_image_safely(&source, temp.path()).is_err());

        // Reject missing source.
        assert!(export_clipboard_image_safely(&temp.path().join("missing.png"), &dest).is_err());

        let item = ClipboardItem {
            id: 42,
            kind: ClipboardKind::Image,
            text: String::new(),
            image_path: source.to_string_lossy().into_owned(),
            image_width: 100,
            image_height: 80,
            file_paths: Vec::new(),
            source: nxtools_clipboard::CaptureSource {
                window_handle: 0,
                process_id: 0,
                process_name: "App".into(),
                process_icon_path: String::new(),
                window_title: String::new(),
            },
            captured_at_unix_ms: 1,
            last_used_at_unix_ms: 1,
            copy_count: 1,
            is_favorite: false,
            is_pinned: false,
            deleted_at_unix_ms: None,
        };
        assert_eq!(suggested_image_file_name(&item), "nxtools-clip-42.png");
    }

    #[test]
    fn safe_image_export_transcodes_png_to_jpeg_bmp_and_webp() {
        let temp = tempfile::tempdir().expect("tempdir");
        let source = temp.path().join("source.png");
        // Use a 16x16 image with the entire left 8x16 strip transparent so JPEG 8x8 MCU blocks
        // flatten cleanly onto white without chroma bleed from adjacent colored pixels.
        let rgba = image::RgbaImage::from_fn(16, 16, |x, y| {
            if x < 8 {
                image::Rgba([0, 0, 0, 0])
            } else {
                image::Rgba([((x - 8) * 30) as u8, (y * 15) as u8, 200, 255])
            }
        });
        DynamicImage::ImageRgba8(rgba)
            .save_with_format(&source, ImageFormat::Png)
            .expect("write valid source png");

        for (name, expected_format) in [
            ("out.jpg", ImageFormat::Jpeg),
            ("out.bmp", ImageFormat::Bmp),
            ("out.webp", ImageFormat::WebP),
        ] {
            let dest = temp.path().join(name);
            export_clipboard_image_safely(&source, &dest).expect("transcode image");
            let detected = image::ImageReader::open(&dest)
                .expect("open transcoded")
                .with_guessed_format()
                .expect("guess format")
                .format();
            assert_eq!(
                detected,
                Some(expected_format),
                "{name} must be encoded as {expected_format:?}"
            );
            let decoded = image::ImageReader::open(&dest)
                .expect("open transcoded")
                .with_guessed_format()
                .expect("guess format")
                .decode()
                .expect("decode transcoded");
            assert_eq!(decoded.width(), 16);
            assert_eq!(decoded.height(), 16);
            if expected_format == ImageFormat::Jpeg {
                // Transparent left strip must flatten onto white, not black.
                let px = decoded.to_rgb8().get_pixel(2, 2).0;
                assert!(px[0] > 240 && px[1] > 240 && px[2] > 240, "got {px:?}");
            }
        }
    }
}
