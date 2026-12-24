use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, Write};
use std::path::{Component, Path, PathBuf};

use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::tags::{add_item_tag, ensure_tag, read_note, write_note};
use crate::{
    CaptureOutcome, CaptureSource, ClipboardHistory, ClipboardHistoryError, ClipboardKind,
    ClipboardNativeFormat, ClipboardPageCursor, HistoryPayload, RestoreMetadata,
};

const ARCHIVE_VERSION: u32 = 1;
const EXPORT_PAGE_SIZE: usize = 32;

#[derive(Clone, Copy)]
struct ArchiveLimits {
    items: usize,
    manifest_bytes: u64,
    asset_bytes: u64,
    total_asset_bytes: u64,
}

const LIMITS: ArchiveLimits = ArchiveLimits {
    items: 100_000,
    manifest_bytes: 32 * 1024 * 1024,
    asset_bytes: 128 * 1024 * 1024,
    total_asset_bytes: 1024 * 1024 * 1024,
};

impl ArchiveLimits {
    fn charge_asset(self, total: &mut u64, bytes: u64) -> Result<(), ClipboardArchiveError> {
        if bytes > self.asset_bytes {
            return Err(ClipboardArchiveError::AssetTooLarge);
        }
        *total += bytes;
        if *total > self.total_asset_bytes {
            return Err(ClipboardArchiveError::AssetsTooLarge);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipboardArchiveExportReport {
    pub item_count: usize,
    pub asset_count: usize,
    /// Records whose referenced source icon was unavailable, not records without an icon.
    pub omitted_icons: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClipboardArchiveImportReport {
    pub inserted: usize,
    pub updated: usize,
    pub skipped: usize,
    pub assets_written: usize,
}

#[derive(Debug, Error)]
pub enum ClipboardArchiveError {
    #[error("clipboard history operation failed: {0}")]
    History(#[from] ClipboardHistoryError),
    #[error("clipboard archive I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid clipboard ZIP archive: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("invalid clipboard archive manifest: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported clipboard archive: {0}")]
    Invalid(String),
    #[error("历史记录超过 100,000 条，请减少记录后重试。")]
    TooManyItems,
    #[error("未压缩的历史清单超过 32 MiB，请减少记录或超长文本后重试。")]
    ManifestTooLarge,
    #[error("单个资源超过 128 MiB，请检查大图片或原始格式文件后重试。")]
    AssetTooLarge,
    #[error("去重后的资源超过 1 GiB，请减少大文件后重试。")]
    AssetsTooLarge,
    #[error(
        "缺少 {images} 条记录的图片原件、{native_formats} 个原始格式文件。请恢复文件后重试，原备份未更改。"
    )]
    MissingAssets {
        images: usize,
        native_formats: usize,
    },
    #[error(
        "archive import partially applied ({inserted} inserted, {updated} updated, {skipped} skipped): {reason}"
    )]
    Partial {
        inserted: usize,
        updated: usize,
        skipped: usize,
        reason: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
struct ArchiveTag {
    name: String,
    color: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct ArchiveManifest {
    version: u32,
    items: Vec<ArchiveItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tags: Vec<ArchiveTag>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ArchiveItem {
    kind: String,
    text: String,
    image_entry: Option<String>,
    image_width: u32,
    image_height: u32,
    file_paths: Vec<String>,
    source: ArchiveSource,
    captured_at_unix_ms: i64,
    #[serde(default)]
    last_used_at_unix_ms: Option<i64>,
    is_favorite: bool,
    is_pinned: bool,
    formats: Vec<ArchiveFormat>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    note: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tag_names: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ArchiveSource {
    window_handle: i64,
    process_id: u32,
    process_name: String,
    icon_entry: Option<String>,
    window_title: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct ArchiveFormat {
    format_id: u32,
    format_name: String,
    data_entry: String,
    size_bytes: u64,
    sort_order: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum AssetKind {
    Image,
    Icon,
    NativeFormat,
}

impl AssetKind {
    fn archive_directory(self) -> &'static str {
        match self {
            Self::Image => "images",
            Self::Icon => "icons",
            Self::NativeFormat => "formats",
        }
    }

    fn destination(self, root: &Path, digest: &str) -> PathBuf {
        match self {
            Self::Image => root.join(format!("{digest}.png")),
            Self::Icon => root.join(format!("source-{digest}.png")),
            Self::NativeFormat => root.join("native-formats").join(format!("{digest}.bin")),
        }
    }
}

pub(crate) fn export_archive(
    history: &ClipboardHistory,
    destination: &Path,
) -> Result<ClipboardArchiveExportReport, ClipboardArchiveError> {
    export_with_limits(history, destination, LIMITS)
}

fn export_with_limits(
    history: &ClipboardHistory,
    destination: &Path,
    limits: ArchiveLimits,
) -> Result<ClipboardArchiveExportReport, ClipboardArchiveError> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = destination.with_extension(format!("nxtclip-{}.tmp", uuid::Uuid::new_v4()));
    let output = File::create_new(&temporary)?;
    let result = export_archive_to(history, output, limits).and_then(|report| {
        fs::rename(&temporary, destination)?;
        Ok(report)
    });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

// ZIP entries cannot be interleaved. Keep serialized JSON, not the history rows,
// while streaming assets. Stop even a single heavily escaped string at the limit.
struct ManifestBuffer {
    bytes: Vec<u8>,
    limit: u64,
}

impl Write for ManifestBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.bytes.len() as u64 + bytes.len() as u64 > self.limit {
            return Err(std::io::Error::other("manifest limit exceeded"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn export_archive_to(
    history: &ClipboardHistory,
    output: File,
    limits: ArchiveLimits,
) -> Result<ClipboardArchiveExportReport, ClipboardArchiveError> {
    let snapshot = history
        .connection
        .unchecked_transaction()
        .map_err(ClipboardHistoryError::from)?;
    let total = history.counts()?.total;
    if total > limits.items {
        return Err(ClipboardArchiveError::TooManyItems);
    }
    let mut assets = ExportAssets {
        archive: ZipWriter::new(output),
        options: SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
        limits,
        total_bytes: 0,
        paths: HashMap::new(),
        entries: HashSet::new(),
    };
    let mut manifest = ManifestBuffer {
        bytes: format!(r#"{{"version":{ARCHIVE_VERSION},"items":["#).into_bytes(),
        limit: limits.manifest_bytes,
    };
    let mut cursor = None;
    let mut item_count = 0;
    let mut omitted_icons = 0;
    let mut missing_images = 0;
    let mut missing_formats = 0;
    for _ in (0..total).step_by(EXPORT_PAGE_SIZE) {
        let items = history.archive_page(cursor, EXPORT_PAGE_SIZE)?;
        cursor = items.last().map(ClipboardPageCursor::from);
        let mut grouped = history.native_formats_for_page(&items)?;
        let item_ids: Vec<i64> = items.iter().map(|i| i.id).collect();
        let mut item_tags_map = history.item_tags_for_ids(&item_ids)?;
        let mut item_notes_map = history.item_notes_for_ids(&item_ids)?;
        for item in items {
            let image_entry = assets.add(item.image_path, AssetKind::Image)?;
            if item.kind == ClipboardKind::Image && image_entry.is_none() {
                missing_images += 1;
            }
            let icon_path = item.source.process_icon_path;
            let has_icon = !icon_path.is_empty();
            let icon_entry = assets.add(icon_path, AssetKind::Icon)?;
            if has_icon && icon_entry.is_none() {
                omitted_icons += 1;
            }
            let mut formats = Vec::new();
            for format in grouped.remove(&item.id).unwrap_or_default() {
                let Some(data_entry) = assets.add(format.data_path, AssetKind::NativeFormat)?
                else {
                    missing_formats += 1;
                    continue;
                };
                formats.push(ArchiveFormat {
                    format_id: format.format_id,
                    format_name: format.format_name,
                    data_entry,
                    size_bytes: format.size_bytes,
                    sort_order: format.sort_order,
                });
            }
            if missing_images != 0 || missing_formats != 0 {
                continue;
            }
            let entry = ArchiveItem {
                kind: item.kind.as_str().into(),
                text: item.text,
                image_entry,
                image_width: item.image_width,
                image_height: item.image_height,
                file_paths: item.file_paths,
                source: ArchiveSource {
                    window_handle: item.source.window_handle,
                    process_id: item.source.process_id,
                    process_name: item.source.process_name,
                    icon_entry,
                    window_title: item.source.window_title,
                },
                captured_at_unix_ms: item.captured_at_unix_ms,
                last_used_at_unix_ms: Some(item.last_used_at_unix_ms),
                is_favorite: item.is_favorite,
                is_pinned: item.is_pinned,
                formats,
                note: item_notes_map.remove(&item.id).unwrap_or_default(),
                tag_names: item_tags_map
                    .remove(&item.id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|tag| tag.name)
                    .collect(),
            };
            if !importable(&entry) {
                return Err(ClipboardArchiveError::Invalid(
                    "历史记录缺少可恢复的内容".into(),
                ));
            }
            if item_count != 0 {
                manifest
                    .write_all(b",")
                    .map_err(|_| ClipboardArchiveError::ManifestTooLarge)?;
            }
            serde_json::to_writer(&mut manifest, &entry).map_err(|error| {
                if error.is_io() {
                    ClipboardArchiveError::ManifestTooLarge
                } else {
                    ClipboardArchiveError::Json(error)
                }
            })?;
            item_count += 1;
        }
    }
    let archive_tags: Vec<ArchiveTag> = history
        .tags()?
        .into_iter()
        .map(|tag| ArchiveTag {
            name: tag.name,
            color: tag.color,
        })
        .collect();
    snapshot.commit().map_err(ClipboardHistoryError::from)?;
    if missing_images != 0 || missing_formats != 0 {
        return Err(ClipboardArchiveError::MissingAssets {
            images: missing_images,
            native_formats: missing_formats,
        });
    }
    if item_count != total {
        return Err(ClipboardArchiveError::Invalid(
            "历史记录读取不完整，请重试".into(),
        ));
    }
    if archive_tags.is_empty() {
        manifest
            .write_all(b"]}")
            .map_err(|_| ClipboardArchiveError::ManifestTooLarge)?;
    } else {
        manifest
            .write_all(b"],\"tags\":")
            .map_err(|_| ClipboardArchiveError::ManifestTooLarge)?;
        serde_json::to_writer(&mut manifest, &archive_tags).map_err(|error| {
            if error.is_io() {
                ClipboardArchiveError::ManifestTooLarge
            } else {
                ClipboardArchiveError::Json(error)
            }
        })?;
        manifest
            .write_all(b"}")
            .map_err(|_| ClipboardArchiveError::ManifestTooLarge)?;
    }
    assets.archive.start_file("manifest.json", assets.options)?;
    assets.archive.write_all(&manifest.bytes)?;
    let output = assets.archive.finish()?;
    output.sync_all()?;
    drop(output);
    Ok(ClipboardArchiveExportReport {
        item_count,
        asset_count: assets.entries.len(),
        omitted_icons,
    })
}

struct ExportAssets {
    archive: ZipWriter<File>,
    options: SimpleFileOptions,
    limits: ArchiveLimits,
    total_bytes: u64,
    paths: HashMap<(AssetKind, String), Option<String>>,
    entries: HashSet<String>,
}

impl ExportAssets {
    fn add(
        &mut self,
        source: String,
        kind: AssetKind,
    ) -> Result<Option<String>, ClipboardArchiveError> {
        if source.is_empty() {
            return Ok(None);
        }
        let key = (kind, source);
        if let Some(entry) = self.paths.get(&key) {
            return Ok(entry.clone());
        }
        let path = Path::new(&key.1);
        if !path.is_file() {
            self.paths.insert(key, None);
            return Ok(None);
        }
        let mut input = File::open(path)?;
        let size = input.metadata()?.len();
        if size > self.limits.asset_bytes {
            return Err(ClipboardArchiveError::AssetTooLarge);
        }
        if size == 0 && kind != AssetKind::NativeFormat {
            self.paths.insert(key, None);
            return Ok(None);
        }
        let digest = file_digest(&mut Read::by_ref(&mut input).take(size + 1))?;
        let entry = format!(
            "{}/{}",
            kind.archive_directory(),
            archive_file_name(kind, &digest)
        );
        if self.entries.insert(entry.clone()) {
            self.limits.charge_asset(&mut self.total_bytes, size)?;
            self.archive.start_file(&entry, self.options)?;
            input.rewind()?;
            if std::io::copy(&mut input.take(size + 1), &mut self.archive)? != size {
                return Err(ClipboardArchiveError::Invalid(
                    "资源大小已变化，请重试".into(),
                ));
            }
        }
        self.paths.insert(key, Some(entry.clone()));
        Ok(Some(entry))
    }
}

fn archive_file_name(kind: AssetKind, digest: &str) -> String {
    match kind {
        AssetKind::Image | AssetKind::Icon => format!("{digest}.png"),
        AssetKind::NativeFormat => format!("{digest}.bin"),
    }
}

// Tracks only files created by this import. Reused content-addressed files are
// never owned by the attempt, and preflight finishes before the first DB write.
struct ImportAssets {
    new_paths: Vec<PathBuf>,
    committed: bool,
}

impl Drop for ImportAssets {
    fn drop(&mut self) {
        if !self.committed {
            for path in &self.new_paths {
                let _ = fs::remove_file(path);
            }
        }
    }
}

pub(crate) fn import_archive(
    history: &mut ClipboardHistory,
    archive_path: &Path,
    asset_root: &Path,
) -> Result<ClipboardArchiveImportReport, ClipboardArchiveError> {
    import_with_limits(history, archive_path, asset_root, LIMITS)
}

fn import_with_limits(
    history: &mut ClipboardHistory,
    archive_path: &Path,
    asset_root: &Path,
    limits: ArchiveLimits,
) -> Result<ClipboardArchiveImportReport, ClipboardArchiveError> {
    fs::create_dir_all(asset_root.join("native-formats"))?;
    let input = File::open(archive_path)?;
    let mut archive = ZipArchive::new(input)?;
    let manifest = read_manifest(&mut archive, limits)?;
    if manifest.version != ARCHIVE_VERSION {
        return Err(ClipboardArchiveError::Invalid(format!(
            "manifest version {} is not supported",
            manifest.version
        )));
    }
    if manifest.items.len() > limits.items {
        return Err(ClipboardArchiveError::TooManyItems);
    }

    let mut owned = ImportAssets {
        new_paths: Vec::new(),
        committed: false,
    };
    let mut extracted = HashMap::new();
    let mut total_asset_bytes = 0_u64;
    // Validate and materialize every asset referenced by an importable row before
    // any row can commit. Malformed/skipped rows never create orphan assets.
    for item in &manifest.items {
        if !importable(item) {
            continue;
        }
        let entries = item
            .image_entry
            .iter()
            .map(|entry| (entry.as_str(), AssetKind::Image))
            .chain(
                item.source
                    .icon_entry
                    .iter()
                    .map(|entry| (entry.as_str(), AssetKind::Icon)),
            )
            .chain(
                item.formats
                    .iter()
                    .map(|format| (format.data_entry.as_str(), AssetKind::NativeFormat)),
            );
        for (entry, kind) in entries {
            let key = (entry.to_owned(), kind.archive_directory());
            if extracted.contains_key(&key) {
                continue;
            }
            let path = extract_asset(
                &mut archive,
                entry,
                kind,
                asset_root,
                &mut total_asset_bytes,
                limits,
                &mut owned.new_paths,
            )?;
            extracted.insert(key, path);
        }
    }
    // The guard remains active through database writes; after a partial commit,
    // only resources proven unreferenced may be removed.

    let mut report = ClipboardArchiveImportReport::default();
    let tag_colors: HashMap<String, String> = manifest
        .tags
        .iter()
        .map(|t| (t.name.to_ascii_lowercase(), t.color.clone()))
        .collect();
    // One transaction spares a sync per row. Each row has its own savepoint, so a failing row
    // is undone alone and the rows before it still commit.
    let mut transaction = history
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(ClipboardHistoryError::from)?;
    let imported = (|| -> Result<(), ClipboardArchiveError> {
        for tag in &manifest.tags {
            let _ = ensure_tag(&transaction, &tag.name, &tag.color, 0);
        }
        for item in manifest.items {
            if !importable(&item) {
                report.skipped += 1;
                continue;
            }
            let image_path = item
                .image_entry
                .as_deref()
                .map(|entry| extracted[&(entry.to_owned(), "images")].clone())
                .unwrap_or_default();
            let icon_path = item
                .source
                .icon_entry
                .as_deref()
                .map(|entry| extracted[&(entry.to_owned(), "icons")].clone())
                .unwrap_or_default();
            let mut formats = Vec::with_capacity(item.formats.len());
            for format in item.formats {
                let data_path = extracted[&(format.data_entry, "formats")].clone();
                formats.push(ClipboardNativeFormat {
                    format_id: format.format_id,
                    format_name: format.format_name,
                    data_path,
                    size_bytes: format.size_bytes,
                    sort_order: format.sort_order,
                });
            }
            let source = CaptureSource {
                window_handle: item.source.window_handle,
                process_id: item.source.process_id,
                process_name: item.source.process_name,
                process_icon_path: icon_path,
                window_title: item.source.window_title,
            };
            let payload = match item.kind.as_str() {
                "text" => HistoryPayload::Text(item.text),
                "image" => HistoryPayload::Image {
                    path: image_path,
                    width: item.image_width,
                    height: item.image_height,
                },
                "files" => HistoryPayload::Files(item.file_paths),
                _ => unreachable!("only importable rows reach persistence"),
            };
            let savepoint = transaction
                .savepoint()
                .map_err(ClipboardHistoryError::from)?;
            let (outcome, _) = ClipboardHistory::persist_payload_in(
                &savepoint,
                payload,
                formats,
                source,
                item.captured_at_unix_ms,
                Some(RestoreMetadata {
                    last_used_at_unix_ms: item
                        .last_used_at_unix_ms
                        .unwrap_or(item.captured_at_unix_ms),
                    is_favorite: item.is_favorite,
                    is_pinned: item.is_pinned,
                }),
            )?;
            let item_note = item.note;
            let item_tag_names = item.tag_names;
            let restored_id = match &outcome {
                CaptureOutcome::Inserted(saved) | CaptureOutcome::Updated(saved) => Some(saved.id),
                CaptureOutcome::IgnoredEmpty => None,
            };
            if let Some(item_id) = restored_id {
                if !item_note.trim().is_empty()
                    && read_note(&savepoint, item_id)
                        .unwrap_or_default()
                        .trim()
                        .is_empty()
                {
                    let _ = write_note(&savepoint, item_id, &item_note);
                }
                if !item_tag_names.is_empty() {
                    let mut tag_ids = Vec::with_capacity(item_tag_names.len());
                    for name in &item_tag_names {
                        let color = tag_colors
                            .get(&name.to_ascii_lowercase())
                            .map(String::as_str)
                            .unwrap_or(crate::DEFAULT_TAG_COLOR);
                        if let Ok(tag) = ensure_tag(&savepoint, name, color, 0) {
                            tag_ids.push(tag.id);
                        }
                    }
                    for tag_id in &tag_ids {
                        let _ = add_item_tag(&savepoint, item_id, tag_id, 0);
                    }
                }
            }
            savepoint.commit().map_err(ClipboardHistoryError::from)?;
            match outcome {
                CaptureOutcome::Inserted(_) => report.inserted += 1,
                CaptureOutcome::Updated(_) => report.updated += 1,
                CaptureOutcome::IgnoredEmpty => report.skipped += 1,
            }
        }
        Ok(())
    })();
    let committed = transaction.commit();
    let mut assets_written = owned.new_paths.len();
    match history.referenced_asset_paths() {
        Ok(referenced) => {
            owned
                .new_paths
                .retain(|path| !referenced.contains(&path.to_string_lossy().into_owned()));
            assets_written -= owned.new_paths.len();
            // Drop removes only this attempt's unreferenced new resources.
        }
        Err(_) => {
            // Reference lookup failure cannot justify deleting committed data.
            owned.committed = true;
        }
    }
    match (imported, committed) {
        (Ok(()), Ok(())) => Ok(ClipboardArchiveImportReport {
            assets_written,
            ..report
        }),
        (Err(error), Ok(())) => Err(ClipboardArchiveError::Partial {
            inserted: report.inserted,
            updated: report.updated,
            skipped: report.skipped,
            reason: error.to_string(),
        }),
        // Without a commit no row was kept, so there are no partial counts to report.
        (Err(error), Err(_)) => Err(error),
        (Ok(()), Err(error)) => Err(ClipboardHistoryError::from(error).into()),
    }
}

fn importable(item: &ArchiveItem) -> bool {
    match item.kind.as_str() {
        "text" => !item.text.trim().is_empty(),
        "image" => item.image_entry.is_some(),
        "files" => !item.file_paths.is_empty(),
        _ => false,
    }
}

fn read_manifest(
    archive: &mut ZipArchive<File>,
    limits: ArchiveLimits,
) -> Result<ArchiveManifest, ClipboardArchiveError> {
    let entry = archive.by_name("manifest.json")?;
    if entry.size() > limits.manifest_bytes {
        return Err(ClipboardArchiveError::ManifestTooLarge);
    }
    let mut bytes = Vec::with_capacity(entry.size() as usize);
    entry
        .take(limits.manifest_bytes + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limits.manifest_bytes {
        return Err(ClipboardArchiveError::ManifestTooLarge);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn extract_asset(
    archive: &mut ZipArchive<File>,
    entry_name: &str,
    kind: AssetKind,
    asset_root: &Path,
    total_asset_bytes: &mut u64,
    limits: ArchiveLimits,
    new_paths: &mut Vec<PathBuf>,
) -> Result<String, ClipboardArchiveError> {
    validate_entry_name(entry_name, kind.archive_directory())?;
    let mut entry = archive.by_name(entry_name)?;
    if !entry.is_file() {
        return Err(ClipboardArchiveError::Invalid("asset is not a file".into()));
    }
    let size = entry.size();
    limits.charge_asset(total_asset_bytes, size)?;

    let temporary = asset_root.join(format!(".import-{}.tmp", uuid::Uuid::new_v4()));
    let mut output = File::create_new(&temporary)?;
    let written = (|| -> Result<PathBuf, ClipboardArchiveError> {
        let mut bytes = 0_u64;
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let read = entry.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            bytes += read as u64;
            if bytes > size {
                return Err(ClipboardArchiveError::Invalid(
                    "asset exceeds declared size".into(),
                ));
            }
            output.write_all(&buffer[..read])?;
            hasher.update(&buffer[..read]);
        }
        if bytes != size {
            return Err(ClipboardArchiveError::Invalid("incomplete asset".into()));
        }
        output.sync_all()?;
        drop(output);
        let digest = format!("{:x}", hasher.finalize());
        let destination = kind.destination(asset_root, &digest);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        if destination.exists() {
            fs::remove_file(&temporary)?;
        } else {
            fs::rename(&temporary, &destination)?;
            new_paths.push(destination.clone());
        }
        Ok(destination)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    Ok(written?.to_string_lossy().into_owned())
}

fn validate_entry_name(
    entry_name: &str,
    expected_directory: &str,
) -> Result<(), ClipboardArchiveError> {
    if entry_name.contains('\\') || !entry_name.starts_with(&format!("{expected_directory}/")) {
        return Err(ClipboardArchiveError::Invalid(format!(
            "unsafe asset entry: {entry_name}"
        )));
    }
    let path = Path::new(entry_name);
    if path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(ClipboardArchiveError::Invalid(format!(
            "unsafe asset entry: {entry_name}"
        )));
    }
    Ok(())
}

fn file_digest(input: &mut impl Read) -> Result<String, std::io::Error> {
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(test)]
mod tests;
