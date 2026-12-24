//! Multi-select ordering and mixed-content merge paste synthesis.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use gpui_kit::{Context, Task, WeakEntity};
use nxtools_clipboard::{ClipboardAction, ClipboardItem, ClipboardKind};
use nxtools_protocol::{
    ClipboardNativeFormat as ProtocolClipboardNativeFormat, ForegroundContext, PasteImageCommand,
    PasteNativeFormatsCommand, PasteTextCommand, PlatformCommand, PlatformCommandResult,
};
use tracing::{info, warn};

use super::{ClipboardApplication, SuppressedWritePayload};
use crate::ui::ClipboardPanel;

const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const REGISTERED_HTML_FORMAT_HINT: u32 = 0xC000;
const REGISTERED_DROP_EFFECT_HINT: u32 = 0xC001;
const MAX_INLINE_IMAGE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TOTAL_INLINE_IMAGE_BYTES: u64 = 5 * 1024 * 1024;
/// Longer than the bridge's own command timeout, whose result names the native cause.
const MERGE_STAGE_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct MultiSelectState {
    pub(crate) mode_active: bool,
    pub(crate) selected_ids: Vec<i64>,
    pub(crate) anchor_id: Option<i64>,
}

impl MultiSelectState {
    pub(crate) fn is_visible(&self) -> bool {
        self.mode_active || !self.selected_ids.is_empty()
    }

    pub(crate) fn is_active(&self) -> bool {
        !self.selected_ids.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.selected_ids.len()
    }

    pub(crate) fn position_of(&self, item_id: i64) -> Option<usize> {
        self.selected_ids
            .iter()
            .position(|&id| id == item_id)
            .map(|idx| idx + 1)
    }

    pub(crate) fn toggle_mode(&mut self) -> bool {
        if self.is_visible() {
            self.clear();
            false
        } else {
            self.mode_active = true;
            true
        }
    }

    pub(crate) fn toggle(&mut self, item_id: i64) -> bool {
        self.mode_active = true;
        self.anchor_id = Some(item_id);
        if let Some(pos) = self.selected_ids.iter().position(|&id| id == item_id) {
            self.selected_ids.remove(pos);
            false
        } else {
            self.selected_ids.push(item_id);
            true
        }
    }

    pub(crate) fn select_range(&mut self, visible_ids: &[i64], target_id: i64) {
        self.mode_active = true;
        let Some(anchor) = self.anchor_id else {
            self.toggle(target_id);
            return;
        };
        let Some(start) = visible_ids.iter().position(|&id| id == anchor) else {
            self.toggle(target_id);
            return;
        };
        let Some(end) = visible_ids.iter().position(|&id| id == target_id) else {
            self.toggle(target_id);
            return;
        };
        let range: Vec<i64> = if start <= end {
            visible_ids[start..=end].to_vec()
        } else {
            visible_ids[end..=start].iter().rev().copied().collect()
        };
        for id in range {
            if !self.selected_ids.contains(&id) {
                self.selected_ids.push(id);
            }
        }
        self.anchor_id = Some(target_id);
    }

    pub(crate) fn prune_item(&mut self, item_id: i64) {
        self.selected_ids.retain(|&id| id != item_id);
        if self.anchor_id == Some(item_id) {
            self.anchor_id = self.selected_ids.last().copied();
        }
    }

    pub(crate) fn clear(&mut self) {
        self.mode_active = false;
        self.selected_ids.clear();
        self.anchor_id = None;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MergedClipboardPayload {
    Text(String),
    SingleImage {
        path: String,
    },
    FilesAndPaths {
        paths: Vec<String>,
        joined_paths: String,
    },
    RichHtmlAndText {
        cf_html_bytes: Vec<u8>,
        plain_text: String,
    },
}

/// Synthesize one merged clipboard payload from items ordered by user click sequence.
pub(crate) fn synthesize_merged_payload(
    items: &[ClipboardItem],
) -> Result<MergedClipboardPayload, &'static str> {
    if items.is_empty() {
        return Err("没有可合并的选中条目");
    }

    let has_text = items.iter().any(|item| item.kind == ClipboardKind::Text);
    let has_files = items.iter().any(|item| item.kind == ClipboardKind::Files);
    let has_images = items.iter().any(|item| item.kind == ClipboardKind::Image);

    // Pure files or files + images: provide CF_HDROP + plain-text paths simultaneously.
    if !has_text {
        if !has_files && items.len() == 1 && items[0].kind == ClipboardKind::Image {
            let path = items[0].image_path.trim();
            if path.is_empty() {
                return Err("选中的图片路径无效");
            }
            return Ok(MergedClipboardPayload::SingleImage {
                path: path.to_owned(),
            });
        }
        let mut paths = Vec::new();
        let mut seen = HashSet::new();
        for item in items {
            match item.kind {
                ClipboardKind::Files => {
                    for path in &item.file_paths {
                        let trimmed = path.trim();
                        if !trimmed.is_empty() && seen.insert(trimmed.to_ascii_lowercase()) {
                            paths.push(trimmed.to_owned());
                        }
                    }
                }
                ClipboardKind::Image => {
                    let trimmed = item.image_path.trim();
                    if !trimmed.is_empty() && seen.insert(trimmed.to_ascii_lowercase()) {
                        paths.push(trimmed.to_owned());
                    }
                }
                ClipboardKind::Text => {}
            }
        }
        if paths.is_empty() {
            return Err("选中的文件或图片缺少有效路径");
        }
        let joined_paths = paths.join("\n");
        return Ok(MergedClipboardPayload::FilesAndPaths {
            paths,
            joined_paths,
        });
    }

    // Pure text: join in exact selection order with newline.
    if !has_files && !has_images {
        let joined = items
            .iter()
            .map(|item| item.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        return Ok(MergedClipboardPayload::Text(joined));
    }

    // Mixed (text + files and/or images):
    // - Plain text fallback joins text and file/image paths in order.
    // - When decodable images exist, synthesize Windows CF_HTML embedding inline data-URI <img>
    //   alongside escaped text/file path paragraphs.
    let mut plain_parts: Vec<String> = Vec::with_capacity(items.len());
    let mut html_parts: Vec<String> = Vec::with_capacity(items.len());
    let mut embedded_image_count = 0usize;
    let mut inline_image_budget = 0u64;

    for item in items {
        match item.kind {
            ClipboardKind::Text => {
                plain_parts.push(item.text.clone());
                html_parts.push(format!("<p>{}</p>", escape_html_with_breaks(&item.text)));
            }
            ClipboardKind::Files => {
                let valid_paths: Vec<&str> = item
                    .file_paths
                    .iter()
                    .map(|p| p.trim())
                    .filter(|p| !p.is_empty())
                    .collect();
                if !valid_paths.is_empty() {
                    let block = valid_paths.join("\n");
                    plain_parts.push(block.clone());
                    html_parts.push(format!("<p>{}</p>", escape_html_with_breaks(&block)));
                }
            }
            ClipboardKind::Image => {
                let path = item.image_path.trim();
                if !path.is_empty() {
                    plain_parts.push(path.to_owned());
                }
                if let Some((mime, encoded, raw_len)) =
                    try_encode_inline_image(Path::new(path), inline_image_budget)
                {
                    inline_image_budget = inline_image_budget.saturating_add(raw_len);
                    embedded_image_count += 1;
                    html_parts.push(format!(
                        "<p><img src=\"data:{mime};base64,{encoded}\" alt=\"clipboard-image\" /></p>"
                    ));
                } else if !path.is_empty() {
                    html_parts.push(format!("<p>{}</p>", escape_html_with_breaks(path)));
                }
            }
        }
    }

    let plain_text = plain_parts.join("\n");
    if embedded_image_count > 0 {
        let cf_html_bytes = encode_cf_html(&html_parts.join("\n"));
        Ok(MergedClipboardPayload::RichHtmlAndText {
            cf_html_bytes,
            plain_text,
        })
    } else {
        Ok(MergedClipboardPayload::Text(plain_text))
    }
}

fn try_encode_inline_image(path: &Path, used_budget: u64) -> Option<(&'static str, String, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let len = meta.len();
    if len == 0 || len > MAX_INLINE_IMAGE_BYTES || used_budget + len > MAX_TOTAL_INLINE_IMAGE_BYTES
    {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let mime = sniff_image_mime(&bytes, path)?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Some((mime, encoded, len))
}

fn sniff_image_mime(bytes: &[u8], path: &Path) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"BM") {
        return Some("image/bmp");
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg" | "jpeg") => Some("image/jpeg"),
        Some("gif") => Some("image/gif"),
        Some("webp") => Some("image/webp"),
        Some("bmp") => Some("image/bmp"),
        _ => None,
    }
}

fn escape_html_with_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\r' => {}
            '\n' => out.push_str("<br/>"),
            other => out.push(other),
        }
    }
    out
}

/// Encode an HTML fragment into Windows `CF_HTML` ("HTML Format") with exact UTF-8 byte offsets.
pub(crate) fn encode_cf_html(fragment: &str) -> Vec<u8> {
    const PREFIX: &str = "<html><body>\r\n<!--StartFragment-->";
    const SUFFIX: &str = "<!--EndFragment-->\r\n</body></html>";
    const HEADER_TEMPLATE: &str = "Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n";

    let start_html = HEADER_TEMPLATE.len();
    let start_fragment = start_html + PREFIX.len();
    let end_fragment = start_fragment + fragment.len();
    let end_html = end_fragment + SUFFIX.len();

    let header = format!(
        "Version:0.9\r\nStartHTML:{start_html:010}\r\nEndHTML:{end_html:010}\r\nStartFragment:{start_fragment:010}\r\nEndFragment:{end_fragment:010}\r\n"
    );
    debug_assert_eq!(header.len(), HEADER_TEMPLATE.len());

    let mut payload = Vec::with_capacity(end_html + 1);
    payload.extend_from_slice(header.as_bytes());
    payload.extend_from_slice(PREFIX.as_bytes());
    payload.extend_from_slice(fragment.as_bytes());
    payload.extend_from_slice(SUFFIX.as_bytes());
    payload.push(0);
    payload
}

/// Encode file paths into a Windows `CF_HDROP` (`DROPFILES` struct, `fWide = 1`) byte buffer.
pub(crate) fn encode_cf_hdrop(paths: &[String]) -> Vec<u8> {
    let mut bytes = Vec::new();
    // DROPFILES (20 bytes): pFiles=20, pt.x=0, pt.y=0, fNC=0, fWide=1
    bytes.extend_from_slice(&20u32.to_le_bytes());
    bytes.extend_from_slice(&0i32.to_le_bytes());
    bytes.extend_from_slice(&0i32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    for path in paths {
        for unit in path.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes.extend_from_slice(&0u16.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes
}

pub(crate) fn encode_utf16le_nul(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity((text.len() + 1) * 2);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes
}

pub(crate) struct PendingMergePaste {
    pub(crate) command_id: uuid::Uuid,
    pub(crate) item_ids: Vec<i64>,
    pub(crate) paste_after_write: bool,
    pub(crate) panel: Option<WeakEntity<ClipboardPanel>>,
    pub(crate) staging_files: Vec<PathBuf>,
    pub(crate) started_at: Instant,
}

impl PendingMergePaste {
    pub(crate) fn cleanup_staging(&self) {
        remove_staging_files(&self.staging_files);
    }
}

/// Admission of the one merge that may run. Work that returns after its token was replaced or
/// cleared is discarded, and dropping the token cancels its timeout.
pub(crate) struct MergeInFlight {
    command_id: uuid::Uuid,
    _timeout: Task<()>,
}

struct PreparedMerge {
    command: PlatformCommand,
    suppression: SuppressedWritePayload,
    staging_files: Vec<PathBuf>,
}

fn remove_staging_files(paths: &[PathBuf]) {
    for path in paths {
        let _ = std::fs::remove_file(path);
    }
}

/// Returns the path as the protocol carries it. The file is listed in `staging_files` before it is
/// written, so a partial write is cleaned up as well.
fn write_merge_staging_file(
    correlation_id: uuid::Uuid,
    suffix: &str,
    bytes: &[u8],
    staging_files: &mut Vec<PathBuf>,
) -> std::io::Result<String> {
    let dir = std::env::temp_dir().join("nxtools-merge-paste");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{correlation_id}-{suffix}.bin"));
    staging_files.push(path.clone());
    std::fs::write(&path, bytes)?;
    Ok(path.to_string_lossy().into_owned())
}

/// Reads the source images, encodes the payload and writes the staging files. Blocking; runs on
/// the background executor.
fn prepare_merge(
    command_id: uuid::Uuid,
    items: &[ClipboardItem],
    target: &ForegroundContext,
    paste_after_write: bool,
) -> Result<PreparedMerge, &'static str> {
    let payload = synthesize_merged_payload(items)?;
    let mut staging_files = Vec::new();
    let command = merge_command(
        command_id,
        payload,
        target,
        paste_after_write,
        &mut staging_files,
    );
    match command {
        Ok((command, suppression)) => Ok(PreparedMerge {
            command,
            suppression,
            staging_files,
        }),
        Err(reason) => {
            remove_staging_files(&staging_files);
            Err(reason)
        }
    }
}

fn merge_command(
    command_id: uuid::Uuid,
    payload: MergedClipboardPayload,
    target: &ForegroundContext,
    paste_after_write: bool,
    staging_files: &mut Vec<PathBuf>,
) -> Result<(PlatformCommand, SuppressedWritePayload), &'static str> {
    Ok(match payload {
        MergedClipboardPayload::Text(text) => (
            PlatformCommand::PasteText(PasteTextCommand {
                text: text.clone(),
                paste_after_write,
                target_window_handle: target.window_handle,
                target_focus_window_handle: target.focus_window_handle,
            }),
            SuppressedWritePayload::Text(text),
        ),
        MergedClipboardPayload::SingleImage { path } => (
            PlatformCommand::PasteImage(PasteImageCommand {
                image_path: path.clone(),
                include_file_drop_fallback: true,
                image_fallback_text_path: paste_after_write.then(|| path.clone()),
                paste_after_write,
                target_window_handle: target.window_handle,
                target_focus_window_handle: target.focus_window_handle,
            }),
            SuppressedWritePayload::Image { path },
        ),
        MergedClipboardPayload::FilesAndPaths {
            paths,
            joined_paths,
        } => {
            const FAILURE: &str = "准备合并文件数据失败";
            let hdrop_bytes = encode_cf_hdrop(&paths);
            let drop_effect_bytes = 1u32.to_le_bytes();
            let text_bytes = encode_utf16le_nul(&joined_paths);
            let hdrop_path =
                write_merge_staging_file(command_id, "hdrop", &hdrop_bytes, staging_files)
                    .map_err(|_| FAILURE)?;
            let effect_path = write_merge_staging_file(
                command_id,
                "dropeffect",
                &drop_effect_bytes,
                staging_files,
            )
            .map_err(|_| FAILURE)?;
            let text_path =
                write_merge_staging_file(command_id, "text", &text_bytes, staging_files)
                    .map_err(|_| FAILURE)?;
            let formats = vec![
                ProtocolClipboardNativeFormat {
                    format_id: CF_HDROP,
                    format_name: String::new(),
                    data_path: hdrop_path,
                    size_bytes: hdrop_bytes.len() as u64,
                    sort_order: 0,
                },
                ProtocolClipboardNativeFormat {
                    format_id: REGISTERED_DROP_EFFECT_HINT,
                    format_name: "Preferred DropEffect".into(),
                    data_path: effect_path,
                    size_bytes: drop_effect_bytes.len() as u64,
                    sort_order: 1,
                },
                ProtocolClipboardNativeFormat {
                    format_id: CF_UNICODETEXT,
                    format_name: String::new(),
                    data_path: text_path,
                    size_bytes: text_bytes.len() as u64,
                    sort_order: 2,
                },
            ];
            (
                PlatformCommand::PasteNativeFormats(PasteNativeFormatsCommand {
                    formats,
                    image_path_fallback: None,
                    image_fallback_text_path: None,
                    paste_after_write,
                    target_window_handle: target.window_handle,
                    target_focus_window_handle: target.focus_window_handle,
                }),
                SuppressedWritePayload::Files(paths),
            )
        }
        MergedClipboardPayload::RichHtmlAndText {
            cf_html_bytes,
            plain_text,
        } => {
            const FAILURE: &str = "准备混合富文本数据失败";
            let text_bytes = encode_utf16le_nul(&plain_text);
            let html_path =
                write_merge_staging_file(command_id, "html", &cf_html_bytes, staging_files)
                    .map_err(|_| FAILURE)?;
            let text_path =
                write_merge_staging_file(command_id, "text", &text_bytes, staging_files)
                    .map_err(|_| FAILURE)?;
            let formats = vec![
                ProtocolClipboardNativeFormat {
                    format_id: REGISTERED_HTML_FORMAT_HINT,
                    format_name: "HTML Format".into(),
                    data_path: html_path,
                    size_bytes: cf_html_bytes.len() as u64,
                    sort_order: 0,
                },
                ProtocolClipboardNativeFormat {
                    format_id: CF_UNICODETEXT,
                    format_name: String::new(),
                    data_path: text_path,
                    size_bytes: text_bytes.len() as u64,
                    sort_order: 1,
                },
            ];
            (
                PlatformCommand::PasteNativeFormats(PasteNativeFormatsCommand {
                    formats,
                    image_path_fallback: None,
                    image_fallback_text_path: None,
                    paste_after_write,
                    target_window_handle: target.window_handle,
                    target_focus_window_handle: target.focus_window_handle,
                }),
                SuppressedWritePayload::Text(plain_text),
            )
        }
    })
}

impl ClipboardApplication {
    pub(crate) fn execute_multi_select_merge(
        &mut self,
        item_ids: Vec<i64>,
        target: ForegroundContext,
        paste_after_write: bool,
        panel: Option<WeakEntity<ClipboardPanel>>,
        cx: &mut Context<Self>,
    ) {
        if !self.config.clipboard.enabled
            || item_ids.is_empty()
            || self.merge_in_flight.is_some()
            || self.pending_merge_paste.is_some()
        {
            return;
        }
        if paste_after_write && target.window_handle == 0 {
            if let Some(panel) = panel {
                let _ = panel.update(cx, |panel, cx| {
                    panel.set_operation_status_error("原目标窗口已经不可用".into(), cx);
                });
            }
            return;
        }
        let command_id = uuid::Uuid::new_v4();
        self.enter_merge_stage(command_id, panel.clone(), cx);
        let started_at = Instant::now();
        info!(
            event = "clipboard.multi_select.merge_started",
            correlation_id = %command_id,
            count = item_ids.len(),
            paste_after_write
        );
        let worker = self.history_worker.clone();
        let application = cx.entity().downgrade();
        let ids_for_hydrate = item_ids.clone();
        cx.spawn(async move |_, cx| {
            let mut hydrated = Vec::with_capacity(ids_for_hydrate.len());
            for id in &ids_for_hydrate {
                if let Ok(item) = worker.active_item_async(*id).await {
                    hydrated.push(item);
                }
            }
            let prepared = cx
                .background_executor()
                .spawn(
                    async move { prepare_merge(command_id, &hydrated, &target, paste_after_write) },
                )
                .await;
            let _ = application.update(cx, |app, cx| {
                app.dispatch_prepared_merge(
                    command_id,
                    item_ids,
                    prepared,
                    paste_after_write,
                    panel,
                    started_at,
                    cx,
                );
            });
        })
        .detach();
    }

    /// Preparation and the native write are bounded separately; entering a stage replaces the
    /// timeout of the previous one.
    fn enter_merge_stage(
        &mut self,
        command_id: uuid::Uuid,
        panel: Option<WeakEntity<ClipboardPanel>>,
        cx: &mut Context<Self>,
    ) {
        let timeout = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MERGE_STAGE_TIMEOUT).await;
            let _ = this.update(cx, |app, cx| app.time_out_merge(command_id, panel, cx));
        });
        self.merge_in_flight = Some(MergeInFlight {
            command_id,
            _timeout: timeout,
        });
    }

    fn time_out_merge(
        &mut self,
        command_id: uuid::Uuid,
        panel: Option<WeakEntity<ClipboardPanel>>,
        cx: &mut Context<Self>,
    ) {
        if !self.owns_merge(command_id) {
            return;
        }
        warn!(
            event = "clipboard.multi_select.merge_timed_out",
            correlation_id = %command_id,
            native_pending = self.pending_merge_paste.is_some()
        );
        let result = PlatformCommandResult {
            success: false,
            error: Some("操作超时，请重试".into()),
            native_error_code: None,
            data: None,
        };
        if !self.finish_pending_merge_paste(command_id, &result, cx) {
            self.notify_merge_dispatch_failure(panel, "合并操作失败：操作超时，请重试", cx);
        }
        cx.notify();
    }

    fn owns_merge(&self, command_id: uuid::Uuid) -> bool {
        self.merge_in_flight
            .as_ref()
            .is_some_and(|merge| merge.command_id == command_id)
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_prepared_merge(
        &mut self,
        command_id: uuid::Uuid,
        item_ids: Vec<i64>,
        prepared: Result<PreparedMerge, &'static str>,
        paste_after_write: bool,
        panel: Option<WeakEntity<ClipboardPanel>>,
        started_at: Instant,
        cx: &mut Context<Self>,
    ) {
        if !self.owns_merge(command_id) {
            if let Ok(prepared) = prepared {
                remove_staging_files(&prepared.staging_files);
            }
            return;
        }
        let PreparedMerge {
            command,
            suppression,
            staging_files,
        } = match prepared {
            Ok(prepared) => prepared,
            Err(reason) => {
                self.notify_merge_dispatch_failure(panel, reason, cx);
                return;
            }
        };
        let action = if paste_after_write {
            ClipboardAction::OriginalPaste
        } else {
            ClipboardAction::CopyOnly
        };
        self.arm_action_capture_suppression(command_id, action, suppression);
        match self.platform.send_command_with_id(command, command_id) {
            Ok(_) => {
                self.enter_merge_stage(command_id, panel.clone(), cx);
                self.pending_merge_paste = Some(PendingMergePaste {
                    command_id,
                    item_ids,
                    paste_after_write,
                    panel: panel.clone(),
                    staging_files,
                    started_at,
                });
                if let Some(panel) = panel {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.set_operation_status_notice(
                            if paste_after_write {
                                "正在合并粘贴…".into()
                            } else {
                                "正在合并复制…".into()
                            },
                            cx,
                        );
                    });
                }
            }
            Err(error) => {
                remove_staging_files(&staging_files);
                if self
                    .capture_suppression
                    .as_ref()
                    .is_some_and(|s| s.command_id == Some(command_id))
                {
                    self.capture_suppression = None;
                }
                self.notify_merge_dispatch_failure(panel, &format!("合并操作失败：{error}"), cx);
            }
        }
        cx.notify();
    }

    fn notify_merge_dispatch_failure(
        &mut self,
        panel: Option<WeakEntity<ClipboardPanel>>,
        message: &str,
        cx: &mut Context<Self>,
    ) {
        self.merge_in_flight = None;
        if let Some(panel) = panel {
            let message = message.to_owned();
            let _ = panel.update(cx, |panel, cx| {
                panel.set_operation_status_error(message, cx);
            });
        }
    }

    pub(crate) fn finish_pending_merge_paste(
        &mut self,
        correlation_id: uuid::Uuid,
        result: &PlatformCommandResult,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pending) = self.pending_merge_paste.as_ref() else {
            return false;
        };
        if pending.command_id != correlation_id {
            return false;
        }
        let pending = self
            .pending_merge_paste
            .take()
            .expect("matching merge paste must exist");
        self.merge_in_flight = None;
        pending.cleanup_staging();
        let elapsed_ms = pending.started_at.elapsed().as_millis();
        info!(
            event = "clipboard.multi_select.merge_completed",
            %correlation_id,
            count = pending.item_ids.len(),
            paste_after_write = pending.paste_after_write,
            success = result.success,
            native_error_code = ?result.native_error_code,
            elapsed_ms
        );
        if result.success {
            let worker = self.history_worker.clone();
            let ids = pending.item_ids.clone();
            cx.spawn(async move |_, _| {
                let now = nxtools_ipc::unix_time_ms();
                for id in ids {
                    let _ = worker.mark_used_async(id, now).await;
                }
            })
            .detach();
        }
        if let Some(current) = self.popup.lifecycle.current().cloned() {
            let error = result.error.clone();
            let success = result.success;
            let pasted = pending.paste_after_write;
            let _ = current.window.update(cx, |_, window, app| {
                let _ = current.panel.update(app, |panel, cx| {
                    panel.handle_multi_select_merge_completed(success, error, pasted, window, cx);
                });
            });
        } else if let Some(panel) = pending.panel {
            let error = result.error.clone();
            let success = result.success;
            let _ = panel.update(cx, |panel, cx| {
                if success {
                    panel.clear_multi_select(cx);
                } else {
                    panel.set_operation_status_error(
                        format!(
                            "合并操作失败：{}",
                            error.unwrap_or_else(|| "未知 Windows 错误".into())
                        ),
                        cx,
                    );
                }
            });
        }
        true
    }

    pub(crate) fn enqueue_multi_select_items(
        &mut self,
        item_ids: Vec<i64>,
        panel: Option<WeakEntity<ClipboardPanel>>,
        cx: &mut Context<Self>,
    ) {
        if item_ids.is_empty() {
            return;
        }
        let worker = self.history_worker.clone();
        let application = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let mut hydrated = Vec::with_capacity(item_ids.len());
            for id in item_ids {
                if let Ok(item) = worker.active_item_async(id).await {
                    hydrated.push(item);
                }
            }
            let _ = application.update(cx, |app, cx| {
                match app.paste_queue.enqueue_batch(hydrated) {
                    Ok(added) => {
                        info!(
                            event = "clipboard.multi_select.enqueued",
                            added,
                            queue_len = app.paste_queue.len()
                        );
                        app.sync_panel_paste_queue(panel.clone(), cx);
                        app.sync_queue_capsule_after_update(None, cx);
                        if let Some(panel) = panel {
                            let _ = panel.update(cx, |panel, cx| {
                                panel.clear_multi_select(cx);
                                panel.set_operation_status_notice(
                                    format!(
                                        "已批量加入粘贴队列（+{added} 项，共 {} 项）",
                                        app.paste_queue.len()
                                    ),
                                    cx,
                                );
                            });
                        }
                    }
                    Err(reason) => {
                        if let Some(panel) = panel {
                            let _ = panel.update(cx, |panel, cx| {
                                panel.set_operation_status_error(reason, cx);
                            });
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn delete_multi_select_items(
        &mut self,
        item_ids: Vec<i64>,
        panel: Option<WeakEntity<ClipboardPanel>>,
        cx: &mut Context<Self>,
    ) {
        if item_ids.is_empty() {
            return;
        }
        let worker = self.history_worker.clone();
        let application = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let now = nxtools_ipc::unix_time_ms();
            let mut deleted_ids = Vec::new();
            for id in item_ids {
                if worker.soft_delete_async(id, now).await.is_ok() {
                    deleted_ids.push(id);
                }
            }
            let _ = application.update(cx, |app, cx| {
                for &id in &deleted_ids {
                    app.paste_queue.remove_item(id);
                    app.prune_deleted_sticky_note(id, cx);
                }
                let count = deleted_ids.len();
                info!(event = "clipboard.multi_select.deleted", count);
                app.sync_panel_paste_queue(panel.clone(), cx);
                app.sync_queue_capsule_after_update(None, cx);
                if let Some(panel) = panel {
                    let _ = panel.update(cx, |panel, cx| {
                        panel.handle_multi_select_deleted(count, cx);
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxtools_clipboard::CaptureSource;

    fn text_item(id: i64, text: &str) -> ClipboardItem {
        ClipboardItem {
            id,
            kind: ClipboardKind::Text,
            text: text.into(),
            image_path: String::new(),
            image_width: 0,
            image_height: 0,
            file_paths: Vec::new(),
            source: CaptureSource {
                window_handle: 1,
                process_id: 1,
                process_name: "test.exe".into(),
                process_icon_path: String::new(),
                window_title: "test".into(),
            },
            captured_at_unix_ms: id * 1000,
            last_used_at_unix_ms: id * 1000,
            copy_count: 1,
            is_favorite: false,
            is_pinned: false,
            deleted_at_unix_ms: None,
        }
    }

    fn files_item(id: i64, paths: &[&str]) -> ClipboardItem {
        ClipboardItem {
            kind: ClipboardKind::Files,
            text: paths.join("\n"),
            file_paths: paths.iter().map(|s| (*s).to_owned()).collect(),
            ..text_item(id, "")
        }
    }

    fn image_item(id: i64, path: &str) -> ClipboardItem {
        ClipboardItem {
            kind: ClipboardKind::Image,
            text: String::new(),
            image_path: path.into(),
            image_width: 2,
            image_height: 2,
            ..text_item(id, "")
        }
    }

    #[test]
    fn multi_select_preserves_click_order_and_shift_range() {
        let mut state = MultiSelectState::default();
        assert!(!state.is_visible());

        assert!(state.toggle(30));
        assert!(state.toggle(10));
        assert_eq!(state.selected_ids, vec![30, 10]);
        assert_eq!(state.position_of(30), Some(1));
        assert_eq!(state.position_of(10), Some(2));

        state.select_range(&[50, 40, 30, 20, 10], 40);
        // Anchor was 10 (index 4), target is 40 (index 1) -> adds 20, 30 (already present), 40 in anchor-to-target order.
        assert_eq!(state.selected_ids, vec![30, 10, 20, 40]);

        state.prune_item(10);
        assert_eq!(state.selected_ids, vec![30, 20, 40]);
    }

    #[test]
    fn synthesize_text_and_files_and_mixed_rules() {
        let merged_text =
            synthesize_merged_payload(&[text_item(2, "second"), text_item(1, "first")])
                .expect("text merge");
        assert_eq!(
            merged_text,
            MergedClipboardPayload::Text("second\nfirst".into())
        );

        let merged_files = synthesize_merged_payload(&[
            files_item(1, &[r"C:\a.txt", r"C:\b.txt"]),
            image_item(2, r"C:\img.png"),
            files_item(3, &[r"c:\A.txt", r"C:\c.txt"]),
        ])
        .expect("files+image merge");
        assert_eq!(
            merged_files,
            MergedClipboardPayload::FilesAndPaths {
                paths: vec![
                    r"C:\a.txt".into(),
                    r"C:\b.txt".into(),
                    r"C:\img.png".into(),
                    r"C:\c.txt".into(),
                ],
                joined_paths: "C:\\a.txt\nC:\\b.txt\nC:\\img.png\nC:\\c.txt".into(),
            }
        );

        let mixed_text_files = synthesize_merged_payload(&[
            text_item(1, "See attached:"),
            files_item(2, &[r"C:\report.pdf"]),
        ])
        .expect("mixed text+files");
        assert_eq!(
            mixed_text_files,
            MergedClipboardPayload::Text("See attached:\nC:\\report.pdf".into())
        );
    }

    #[test]
    fn synthesize_mixed_text_and_real_png_builds_valid_cf_html_offsets() {
        let dir = std::env::temp_dir().join(format!("nxtools-ms-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let png_path = dir.join("tiny.png");
        // Minimal valid PNG header signature bytes for mime sniffing.
        std::fs::write(&png_path, b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR").expect("write png");

        let payload = synthesize_merged_payload(&[
            text_item(1, "你好 & <world>"),
            image_item(2, &png_path.to_string_lossy()),
        ])
        .expect("mixed text+image");

        let MergedClipboardPayload::RichHtmlAndText {
            cf_html_bytes,
            plain_text,
        } = payload
        else {
            panic!("expected RichHtmlAndText");
        };
        assert!(plain_text.contains("你好 & <world>"));
        let raw = std::str::from_utf8(&cf_html_bytes[..cf_html_bytes.len() - 1]).expect("utf8");
        assert!(raw.contains("你好 &amp; &lt;world&gt;"));
        assert!(raw.contains("data:image/png;base64,"));

        // Verify byte offsets match actual fragment boundaries.
        let parse_offset = |key: &str| -> usize {
            raw.lines()
                .find_map(|line| line.strip_prefix(key))
                .expect("header key")
                .parse()
                .expect("usize")
        };
        let sf = parse_offset("StartFragment:");
        let ef = parse_offset("EndFragment:");
        let sh = parse_offset("StartHTML:");
        let eh = parse_offset("EndHTML:");
        assert!(sh < sf && sf < ef && ef < eh);
        assert_eq!(&raw.as_bytes()[sh..sh + 6], b"<html>");
        assert!(raw[sf..ef].starts_with("<p>你好"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn encode_cf_hdrop_writes_valid_dropfiles_header_and_double_nul() {
        let buf = encode_cf_hdrop(&[r"C:\a.txt".into(), r"D:\中文.png".into()]);
        assert_eq!(
            u32::from_le_bytes(buf[0..4].try_into().expect("4-byte pFiles slice")),
            20
        );
        assert_eq!(
            u32::from_le_bytes(buf[16..20].try_into().expect("4-byte fWide slice")),
            1
        );
        assert_eq!(&buf[buf.len() - 4..], &[0, 0, 0, 0]);
    }
}
