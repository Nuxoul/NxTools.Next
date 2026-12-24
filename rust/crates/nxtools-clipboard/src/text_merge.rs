//! 128-character Unicode prefix indexing and same-text cross-app native format merging.
//!
//! Adapted from QcClip (`src/services/database/capture_indexes.sql`,
//! `src/services/capture/text_merge.rs`, `src/services/capture/persistence.rs`, and
//! `docs/capture-performance.md`).
//!
//! Invariants:
//! - `idx_clipboard_items_text_prefix_128` indexes only `substr(text, 1, 128)` so long texts
//!   never bloat SQLite index pages; every candidate is still verified against full exact text.
//! - Same-text cross-app merging applies only to eligible text captures (`has_edited_overlay = 0`,
//!   no embedded non-text media such as HTML `<img>`/`<svg>`/`url(` or RTF `\pict`/`\object`, and
//!   no non-spreadsheet image/file-list formats).
//! - Copying plain text after a rich capture (e.g. Excel -> Notepad/QQ) preserves all existing
//!   rich formats without rewriting `clipboard_item_formats`.
//! - Re-capturing identical format payloads in a different enumeration order is a no-op for
//!   `clipboard_item_formats` (`formats_changed = false`).
//! - Single-cell Excel exports (`XML Spreadsheet` 1x1 cell with trailing `\r\n`) normalize to
//!   their cell text so Excel <-> plain text merges in either direction without collapsing
//!   ordinary trailing newlines.

use std::collections::HashSet;
use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use rusqlite::{Connection, params};

use super::{ClipboardNativeFormat, read_native_formats};

pub(crate) const TEXT_MERGE_PREFIX_CHARS: usize = 128;
const MAX_MEDIA_INSPECT_BYTES: usize = 512 * 1024;
const CF_BITMAP: u32 = 2;
const CF_DIB: u32 = 8;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;
const FIRST_REGISTERED_FORMAT_ID: u32 = 0xC000;

pub(crate) const INDEX_TEXT_PREFIX_128_SQL: &str =
    "CREATE INDEX IF NOT EXISTS idx_clipboard_items_text_prefix_128
     ON clipboard_items(substr(text, 1, 128), id)
     WHERE content_type = 'text'";

pub(crate) const INDEX_IMAGE_DEDUP_SQL: &str =
    "CREATE INDEX IF NOT EXISTS idx_clipboard_items_image_dedup
     ON clipboard_items(image_path, id)
     WHERE content_type = 'image'";

pub(crate) const INDEX_FILES_PREFIX_SQL: &str =
    "CREATE INDEX IF NOT EXISTS idx_clipboard_items_files_prefix
     ON clipboard_items(substr(file_paths_json, 1, 128), id)
     WHERE content_type = 'files'";

/// Candidate SQL query designed to hit `idx_clipboard_items_text_prefix_128` via literal
/// `content_type = 'text'` and `substr(text, 1, 128) IN (?3, ?4)` while verifying full text.
pub(crate) const TEXT_CANDIDATE_QUERY: &str = "SELECT id, text, has_edited_overlay
     FROM clipboard_items
     WHERE content_type = 'text'
       AND substr(text, 1, 128) IN (?3, ?4)
       AND text IN (?1, ?2)
     ORDER BY CASE WHEN deleted_at_unix_ms = 0 THEN 0 ELSE 1 END,
              is_pinned DESC, last_used_at_unix_ms DESC, captured_at_unix_ms DESC, id DESC";

pub(crate) const IMAGE_CANDIDATE_QUERY: &str = "SELECT id
     FROM clipboard_items
     WHERE content_type = 'image'
       AND image_path = ?1
     ORDER BY CASE WHEN deleted_at_unix_ms = 0 THEN 0 ELSE 1 END,
              captured_at_unix_ms DESC, id DESC";

pub(crate) const FILES_CANDIDATE_QUERY: &str = "SELECT id
     FROM clipboard_items
     WHERE content_type = 'files'
       AND substr(file_paths_json, 1, 128) = ?2
       AND file_paths_json = ?1
     ORDER BY CASE WHEN deleted_at_unix_ms = 0 THEN 0 ELSE 1 END,
              captured_at_unix_ms DESC, id DESC";

pub(crate) fn install_capture_indexes(connection: &Connection) -> Result<(), rusqlite::Error> {
    connection.execute(INDEX_TEXT_PREFIX_128_SQL, [])?;
    connection.execute(INDEX_IMAGE_DEDUP_SQL, [])?;
    connection.execute(INDEX_FILES_PREFIX_SQL, [])?;
    Ok(())
}

pub(crate) fn prefix_128(value: &str) -> String {
    value.chars().take(TEXT_MERGE_PREFIX_CHARS).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum FormatIdentity {
    RegisteredName(String),
    StandardId(u32),
}

fn format_identity(format: &ClipboardNativeFormat) -> FormatIdentity {
    let trimmed = format.format_name.trim();
    if (format.format_id >= FIRST_REGISTERED_FORMAT_ID || format.format_id == 0)
        && !trimmed.is_empty()
    {
        FormatIdentity::RegisteredName(trimmed.to_ascii_lowercase())
    } else {
        FormatIdentity::StandardId(format.format_id)
    }
}

#[derive(Debug)]
pub(crate) struct TextMergeMatch {
    pub(crate) item_id: i64,
    pub(crate) merged_formats: Vec<ClipboardNativeFormat>,
    pub(crate) formats_changed: bool,
    pub(crate) replaced_asset_paths: HashSet<String>,
    /// When merging a plain copy with an existing Excel single-cell row (or vice versa),
    /// keeps the cleaner canonical text when appropriate (`None` leaves stored text unchanged).
    pub(crate) canonical_text: Option<String>,
}

/// Evaluates whether a live text capture matches an existing text row via the 128-char prefix
/// index, applying cross-app format merging when both incoming and stored captures are eligible
/// text-only representations (or falling back to exact format matching otherwise).
pub(crate) fn find_text_match_for_capture(
    connection: &Connection,
    incoming_text: &str,
    incoming_formats: &[ClipboardNativeFormat],
    allow_cross_format_merge: bool,
) -> Result<Option<TextMergeMatch>, rusqlite::Error> {
    let incoming_single_cell = is_single_spreadsheet_cell(incoming_text, incoming_formats);
    let incoming_eligible =
        allow_cross_format_merge && is_text_merge_eligible(incoming_formats, incoming_single_cell);

    let canonical_incoming = if incoming_single_cell {
        incoming_text.strip_suffix("\r\n").unwrap_or(incoming_text)
    } else {
        incoming_text
    };
    let excel_variant = format!("{canonical_incoming}\r\n");
    let query_b = if incoming_eligible {
        excel_variant.as_str()
    } else {
        incoming_text
    };
    let query_a = if incoming_eligible {
        canonical_incoming
    } else {
        incoming_text
    };
    let prefix_a = prefix_128(query_a);
    let prefix_b = prefix_128(query_b);

    let candidates: Vec<(i64, String, bool)> = {
        let mut stmt = connection.prepare(TEXT_CANDIDATE_QUERY)?;
        stmt.query_map(params![query_a, query_b, prefix_a, prefix_b], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? != 0,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
    };

    for (candidate_id, stored_text, has_edited_overlay) in candidates {
        if has_edited_overlay {
            continue;
        }
        let stored_formats = read_native_formats(connection, candidate_id)?;

        // Fast exact match (same text + same format identities & payloads, independent of order).
        if stored_text == incoming_text && formats_payload_equal(&stored_formats, incoming_formats)
        {
            return Ok(Some(TextMergeMatch {
                item_id: candidate_id,
                merged_formats: stored_formats,
                formats_changed: false,
                replaced_asset_paths: HashSet::new(),
                canonical_text: None,
            }));
        }

        if !incoming_eligible {
            continue;
        }

        let stored_single_cell = is_single_spreadsheet_cell(&stored_text, &stored_formats);
        if !is_text_merge_eligible(&stored_formats, stored_single_cell) {
            continue;
        }

        let canonical_stored = if stored_single_cell {
            stored_text.strip_suffix("\r\n").unwrap_or(&stored_text)
        } else {
            stored_text.as_str()
        };
        if canonical_stored != canonical_incoming {
            continue;
        }

        let merged = merge_native_formats(&stored_formats, incoming_formats);
        let canonical_text = if stored_text != canonical_incoming && !incoming_single_cell {
            // Plain text copied after an Excel 1x1 cell keeps the richer Excel formats and
            // normalizes the visible list text to the cleaner non-CRLF text.
            Some(canonical_incoming.to_owned())
        } else {
            None
        };
        return Ok(Some(TextMergeMatch {
            item_id: candidate_id,
            merged_formats: merged.formats,
            formats_changed: merged.changed,
            replaced_asset_paths: merged.replaced_paths,
            canonical_text,
        }));
    }

    Ok(None)
}

/// Checks whether two native format lists represent the exact same set of format payloads
/// regardless of Windows clipboard enumeration order.
pub(crate) fn formats_payload_equal(
    stored: &[ClipboardNativeFormat],
    incoming: &[ClipboardNativeFormat],
) -> bool {
    if stored.len() != incoming.len() {
        return false;
    }
    for inc in incoming {
        let inc_id = format_identity(inc);
        let Some(matched) = stored.iter().find(|cur| format_identity(cur) == inc_id) else {
            return false;
        };
        if matched.data_path != inc.data_path || matched.size_bytes != inc.size_bytes {
            return false;
        }
    }
    true
}

pub(crate) struct MergedNativeFormats {
    pub(crate) formats: Vec<ClipboardNativeFormat>,
    pub(crate) changed: bool,
    pub(crate) replaced_paths: HashSet<String>,
}

/// Merges `incoming` formats into `stored`:
/// - Existing formats absent from `incoming` are preserved (e.g., plain copy after Excel).
/// - Matching format identities update to the latest payload only when `data_path` or
///   `size_bytes` actually changed, keeping original `sort_order` intact.
/// - New format identities from `incoming` are appended in order.
pub(crate) fn merge_native_formats(
    stored: &[ClipboardNativeFormat],
    incoming: &[ClipboardNativeFormat],
) -> MergedNativeFormats {
    let mut merged = stored.to_vec();
    let mut changed = false;
    let mut replaced_paths = HashSet::new();

    for inc in incoming {
        let inc_id = format_identity(inc);
        if let Some(existing) = merged.iter_mut().find(|cur| format_identity(cur) == inc_id) {
            if existing.data_path != inc.data_path || existing.size_bytes != inc.size_bytes {
                if !existing.data_path.is_empty() {
                    replaced_paths.insert(existing.data_path.clone());
                }
                existing.format_id = inc.format_id;
                existing.format_name = inc.format_name.clone();
                existing.data_path = inc.data_path.clone();
                existing.size_bytes = inc.size_bytes;
                changed = true;
            }
        } else {
            let mut appended = inc.clone();
            appended.sort_order = merged.len() as u32;
            merged.push(appended);
            changed = true;
        }
    }

    if changed {
        for (idx, fmt) in merged.iter_mut().enumerate() {
            fmt.sort_order = idx as u32;
        }
        // Never mark a path as replaced if it is still referenced by another slot in `merged`.
        let kept: HashSet<&str> = merged
            .iter()
            .filter(|fmt| !fmt.data_path.is_empty())
            .map(|fmt| fmt.data_path.as_str())
            .collect();
        replaced_paths.retain(|path| !kept.contains(path.as_str()));
    }

    MergedNativeFormats {
        formats: merged,
        changed,
        replaced_paths,
    }
}

fn is_image_format(format: &ClipboardNativeFormat) -> bool {
    let lower = format.format_name.trim().to_ascii_lowercase();
    matches!(format.format_id, CF_BITMAP | CF_DIB | CF_DIBV5)
        || matches!(
            lower.as_str(),
            "cf_bitmap" | "cf_dib" | "cf_dibv5" | "png" | "image/png" | "jfif" | "image/jpeg"
        )
}

fn is_file_list_format(format: &ClipboardNativeFormat) -> bool {
    let lower = format.format_name.trim().to_ascii_lowercase();
    format.format_id == CF_HDROP
        || matches!(
            lower.as_str(),
            "cf_hdrop" | "filegroupdescriptorw" | "filegroupdescriptor"
        )
}

fn is_html_format(format: &ClipboardNativeFormat) -> bool {
    let lower = format.format_name.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "html format" | "text/html")
}

fn is_rtf_format(format: &ClipboardNativeFormat) -> bool {
    let lower = format.format_name.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "rich text format" | "text/rtf")
}

fn is_xml_spreadsheet_format(format: &ClipboardNativeFormat) -> bool {
    format
        .format_name
        .trim()
        .eq_ignore_ascii_case("XML Spreadsheet")
}

fn read_bounded_bytes(path: &str) -> Option<Vec<u8>> {
    if path.is_empty() {
        return None;
    }
    let file = File::open(Path::new(path)).ok()?;
    let mut buf = Vec::new();
    file.take((MAX_MEDIA_INSPECT_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .ok()?;
    Some(buf)
}

fn html_contains_embedded_media(bytes: &[u8]) -> bool {
    let Ok(html) = std::str::from_utf8(bytes) else {
        return false;
    };
    let lower = html.to_ascii_lowercase();
    if lower.contains("url(") {
        return true;
    }
    lower.split('<').skip(1).any(|tag| {
        let name = tag
            .trim_start()
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .next()
            .unwrap_or_default();
        matches!(
            name,
            "img"
                | "svg"
                | "canvas"
                | "object"
                | "embed"
                | "iframe"
                | "video"
                | "audio"
                | "picture"
        )
    })
}

fn rtf_contains_embedded_object(bytes: &[u8]) -> bool {
    [b"\\pict".as_slice(), b"\\object", b"\\objdata"]
        .iter()
        .any(|control| {
            bytes
                .windows(control.len())
                .any(|part| part.eq_ignore_ascii_case(control))
        })
}

fn xml_attr_is_nonzero(xml: &str, attr_name: &str) -> bool {
    let needle = format!("{attr_name}=\"");
    let mut rest = xml;
    while let Some(pos) = rest.find(&needle) {
        let after = &rest[pos + needle.len()..];
        let Some(end) = after.find('"') else {
            return true;
        };
        if &after[..end] != "0" {
            return true;
        }
        rest = &after[end + 1..];
    }
    false
}

fn is_single_spreadsheet_cell(text: &str, formats: &[ClipboardNativeFormat]) -> bool {
    let cell_text = text.strip_suffix("\r\n").unwrap_or(text);
    if cell_text.is_empty() || cell_text.contains(['\r', '\n', '\t']) {
        return false;
    }
    let Some(xml_fmt) = formats.iter().find(|fmt| is_xml_spreadsheet_format(fmt)) else {
        return false;
    };
    let Some(bytes) = read_bounded_bytes(&xml_fmt.data_path) else {
        return false;
    };
    let Ok(xml) = std::str::from_utf8(&bytes) else {
        return false;
    };
    let xml = xml.trim_end_matches('\0');
    xml.contains("urn:schemas-microsoft-com:office:spreadsheet")
        && xml.contains("ExpandedColumnCount=\"1\"")
        && xml.contains("ExpandedRowCount=\"1\"")
        && xml.contains("<Cell")
        && xml.contains("<Data")
        && !xml_attr_is_nonzero(xml, "MergeAcross")
        && !xml_attr_is_nonzero(xml, "MergeDown")
        && xml.matches("<Cell").count() == 1
        && xml.matches("<Row").count() == 1
        && xml.matches("<Worksheet").count() == 1
}

fn is_text_merge_eligible(
    formats: &[ClipboardNativeFormat],
    single_spreadsheet_cell: bool,
) -> bool {
    for format in formats {
        if is_file_list_format(format) {
            return false;
        }
        if is_image_format(format) {
            if !single_spreadsheet_cell
                || !matches!(format.format_id, CF_BITMAP | CF_DIB | CF_DIBV5)
            {
                return false;
            }
            continue;
        }
        if is_html_format(format)
            && let Some(bytes) = read_bounded_bytes(&format.data_path)
            && html_contains_embedded_media(&bytes)
        {
            return false;
        }
        if is_rtf_format(format)
            && let Some(bytes) = read_bounded_bytes(&format.data_path)
            && rtf_contains_embedded_object(&bytes)
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CaptureOutcome, CaptureSource, ClipboardHistory, TextCapture};
    use std::collections::HashSet;
    use std::time::Instant;

    fn source(name: &str) -> CaptureSource {
        CaptureSource {
            window_handle: 1,
            process_id: 100,
            process_name: name.into(),
            process_icon_path: String::new(),
            window_title: name.into(),
        }
    }

    fn write_fmt_file(dir: &Path, name: &str, bytes: &[u8]) -> String {
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("write format payload");
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn candidate_queries_use_prefix_and_dedup_indexes_without_table_scan() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut history = ClipboardHistory::open(dir.path().join("history.db")).expect("open");
        history
            .capture(TextCapture {
                text: "hello world".into(),
                native_formats: Vec::new(),
                source: source("notepad.exe"),
                captured_at_unix_ms: 100,
            })
            .expect("seed text");

        let explain = |sql: &str, args: &[&dyn rusqlite::ToSql]| -> Vec<String> {
            let mut stmt = history
                .connection
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .expect("prepare explain");
            stmt.query_map(args, |row| row.get::<_, String>(3))
                .expect("query explain")
                .collect::<Result<Vec<_>, _>>()
                .expect("collect explain")
        };

        let text_plan = explain(
            TEXT_CANDIDATE_QUERY,
            &[
                &"hello world",
                &"hello world\r\n",
                &"hello world",
                &"hello world\r\n",
            ],
        );
        assert!(
            text_plan
                .iter()
                .any(|line| line.contains("USING INDEX idx_clipboard_items_text_prefix_128")),
            "text candidate lookup must use 128-char prefix index: {text_plan:?}"
        );
        assert!(
            !text_plan
                .iter()
                .any(|line| line.starts_with("SCAN clipboard_items")),
            "text candidate lookup must not full-scan clipboard_items: {text_plan:?}"
        );

        let image_plan = explain(IMAGE_CANDIDATE_QUERY, &[&"C:/img.png"]);
        assert!(
            image_plan
                .iter()
                .any(|line| line.contains("USING INDEX idx_clipboard_items_image_dedup")),
            "image candidate lookup must use image dedup index: {image_plan:?}"
        );

        let files_plan = explain(
            FILES_CANDIDATE_QUERY,
            &[&"[\"C:/a.txt\"]", &"[\"C:/a.txt\"]"],
        );
        assert!(
            files_plan
                .iter()
                .any(|line| line.contains("USING INDEX idx_clipboard_items_files_prefix")),
            "files candidate lookup must use files prefix index: {files_plan:?}"
        );
    }

    #[test]
    fn same_text_cross_app_merges_formats_preserves_rich_and_metadata() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut history = ClipboardHistory::open(dir.path().join("history.db")).expect("open");
        let html_a = write_fmt_file(dir.path(), "html-a.bin", b"<b>Hello</b>");
        let html_b = write_fmt_file(dir.path(), "html-b.bin", b"<i>Hello</i>");
        let rtf_a = write_fmt_file(dir.path(), "rtf-a.bin", br"{\rtf1 Hello}");

        // 1. Copy plain text first, add favorite/pin/use_count/note/tag.
        let CaptureOutcome::Inserted(base) = history
            .capture(TextCapture {
                text: "Hello".into(),
                native_formats: Vec::new(),
                source: source("notepad.exe"),
                captured_at_unix_ms: 100,
            })
            .expect("plain insert")
        else {
            panic!("expected insert");
        };
        history.set_favorite(base.id, true).expect("favorite");
        history.set_pinned(base.id, true).expect("pin");
        history.mark_used(base.id, 150).expect("mark used");
        history.set_item_note(base.id, "重要片段").expect("note");
        let tag = history.create_tag("工作", "#1677ff", 160).expect("tag");
        history
            .set_item_tags(base.id, std::slice::from_ref(&tag.id), 160)
            .expect("attach tag");

        // 2. Copy same text with HTML + RTF from Word/Excel -> merges formats into same item.
        let (CaptureOutcome::Updated(enriched), reclaimed_1) = history
            .capture_with_reclaimed_assets(TextCapture {
                text: "Hello".into(),
                native_formats: vec![
                    ClipboardNativeFormat {
                        format_id: 49_200,
                        format_name: "HTML Format".into(),
                        data_path: html_a.clone(),
                        size_bytes: 12,
                        sort_order: 0,
                    },
                    ClipboardNativeFormat {
                        format_id: 49_201,
                        format_name: "Rich Text Format".into(),
                        data_path: rtf_a.clone(),
                        size_bytes: 13,
                        sort_order: 1,
                    },
                ],
                source: source("winword.exe"),
                captured_at_unix_ms: 200,
            })
            .expect("rich merge")
        else {
            panic!("expected merge update");
        };
        assert_eq!(enriched.id, base.id);
        assert!(reclaimed_1.is_empty());
        assert!(enriched.is_favorite);
        assert!(enriched.is_pinned);
        assert_eq!(enriched.copy_count, 2);
        assert_eq!(history.item_note(base.id).expect("note"), "重要片段");
        assert_eq!(history.item_tags(base.id).expect("tags").len(), 1);

        // 3. Copy same text as plain text from QQ/Notepad -> MUST preserve HTML + RTF!
        let (CaptureOutcome::Updated(after_plain), reclaimed_2) = history
            .capture_with_reclaimed_assets(TextCapture {
                text: "Hello".into(),
                native_formats: Vec::new(),
                source: source("qq.exe"),
                captured_at_unix_ms: 300,
            })
            .expect("plain after rich")
        else {
            panic!("expected plain reuse");
        };
        assert_eq!(after_plain.id, base.id);
        assert!(reclaimed_2.is_empty());
        let stored_after_plain = history.native_formats(base.id).expect("stored formats");
        assert_eq!(stored_after_plain.len(), 2);
        assert_eq!(stored_after_plain[0].data_path, html_a);
        assert_eq!(stored_after_plain[1].data_path, rtf_a);

        // 4. Same formats in reversed enumeration order -> keeps original order (no-op rewrite).
        let (CaptureOutcome::Updated(reordered), reclaimed_3) = history
            .capture_with_reclaimed_assets(TextCapture {
                text: "Hello".into(),
                native_formats: vec![
                    ClipboardNativeFormat {
                        format_id: 50_001,
                        format_name: "Rich Text Format".into(),
                        data_path: rtf_a.clone(),
                        size_bytes: 13,
                        sort_order: 0,
                    },
                    ClipboardNativeFormat {
                        format_id: 50_000,
                        format_name: "HTML Format".into(),
                        data_path: html_a.clone(),
                        size_bytes: 12,
                        sort_order: 1,
                    },
                ],
                source: source("excel.exe"),
                captured_at_unix_ms: 400,
            })
            .expect("reordered formats")
        else {
            panic!("expected reuse");
        };
        assert_eq!(reordered.id, base.id);
        assert!(reclaimed_3.is_empty());
        let stored_reordered = history.native_formats(base.id).expect("order preserved");
        assert_eq!(stored_reordered[0].format_name, "HTML Format");
        assert_eq!(stored_reordered[1].format_name, "Rich Text Format");

        // 5. Updating HTML payload replaces only HTML format, preserves RTF, reclaims old HTML path.
        let (CaptureOutcome::Updated(updated_html), reclaimed_4) = history
            .capture_with_reclaimed_assets(TextCapture {
                text: "Hello".into(),
                native_formats: vec![ClipboardNativeFormat {
                    format_id: 49_200,
                    format_name: "HTML Format".into(),
                    data_path: html_b.clone(),
                    size_bytes: 12,
                    sort_order: 0,
                }],
                source: source("chrome.exe"),
                captured_at_unix_ms: 500,
            })
            .expect("html update")
        else {
            panic!("expected html merge");
        };
        assert_eq!(updated_html.id, base.id);
        assert_eq!(reclaimed_4, vec![html_a]);
        let final_formats = history.native_formats(base.id).expect("final formats");
        assert_eq!(final_formats.len(), 2);
        assert_eq!(final_formats[0].data_path, html_b);
        assert_eq!(final_formats[1].data_path, rtf_a);
        assert_eq!(history.recent(10).expect("single item").len(), 1);
    }

    #[test]
    fn prefix_collisions_whitespace_embedded_media_and_edited_overlay_stay_distinct() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut history = ClipboardHistory::open(dir.path().join("history.db")).expect("open");

        // 1. Whitespace / casing variations never merge.
        let variants = [
            "hello",
            " hello",
            "hello ",
            "hello\n",
            "hello\r\n",
            "Hello",
            "hello\n\nworld",
            "hello\nworld",
        ];
        let mut ids = HashSet::new();
        for (i, text) in variants.iter().enumerate() {
            let CaptureOutcome::Inserted(item) = history
                .capture(TextCapture {
                    text: (*text).into(),
                    native_formats: Vec::new(),
                    source: source("notepad.exe"),
                    captured_at_unix_ms: 100 + i as i64,
                })
                .expect("capture variant")
            else {
                panic!("variant `{text:?}` must not merge");
            };
            ids.insert(item.id);
        }
        assert_eq!(ids.len(), variants.len());

        // 2. Identical 128+ char prefix with different tail must not merge.
        let long_prefix = "相同长前缀".repeat(60); // 300 Unicode chars > 128
        let a = history
            .capture(TextCapture {
                text: format!("{long_prefix}甲"),
                native_formats: Vec::new(),
                source: source("notepad.exe"),
                captured_at_unix_ms: 500,
            })
            .expect("long a");
        let b = history
            .capture(TextCapture {
                text: format!("{long_prefix}乙"),
                native_formats: Vec::new(),
                source: source("notepad.exe"),
                captured_at_unix_ms: 501,
            })
            .expect("long b");
        assert!(matches!(a, CaptureOutcome::Inserted(_)));
        assert!(matches!(b, CaptureOutcome::Inserted(_)));

        // 3. Embedded media in HTML (<img> / url()), RTF (\pict), or non-spreadsheet CF_DIB stays distinct.
        let img_html_a = write_fmt_file(dir.path(), "img-a.html", b"<p>hi<img src='a.png'></p>");
        let img_html_b = write_fmt_file(dir.path(), "img-b.html", b"<p>hi<img src='b.png'></p>");
        let rtf_pict = write_fmt_file(dir.path(), "pict.rtf", br"{\rtf1 hi {\pict 00}}");
        let dib_bin = write_fmt_file(dir.path(), "dib.bin", &[0u8; 64]);

        let plain_hi = history
            .capture(TextCapture {
                text: "hi".into(),
                native_formats: Vec::new(),
                source: source("notepad.exe"),
                captured_at_unix_ms: 600,
            })
            .expect("plain hi");
        let CaptureOutcome::Inserted(plain_hi) = plain_hi else {
            panic!("expected insert");
        };
        for (idx, fmt) in [
            ClipboardNativeFormat {
                format_id: 49_200,
                format_name: "HTML Format".into(),
                data_path: img_html_a,
                size_bytes: 27,
                sort_order: 0,
            },
            ClipboardNativeFormat {
                format_id: 49_200,
                format_name: "HTML Format".into(),
                data_path: img_html_b,
                size_bytes: 27,
                sort_order: 0,
            },
            ClipboardNativeFormat {
                format_id: 49_201,
                format_name: "Rich Text Format".into(),
                data_path: rtf_pict,
                size_bytes: 20,
                sort_order: 0,
            },
            ClipboardNativeFormat {
                format_id: CF_DIB,
                format_name: "CF_DIB".into(),
                data_path: dib_bin,
                size_bytes: 64,
                sort_order: 0,
            },
        ]
        .into_iter()
        .enumerate()
        {
            let outcome = history
                .capture(TextCapture {
                    text: "hi".into(),
                    native_formats: vec![fmt],
                    source: source("chrome.exe"),
                    captured_at_unix_ms: 610 + idx as i64,
                })
                .expect("media capture");
            let CaptureOutcome::Inserted(item) = outcome else {
                panic!("embedded media capture #{idx} must stay distinct");
            };
            assert_ne!(item.id, plain_hi.id);
        }

        // 4. Edited overlay row must never be merged into by a later capture.
        let edited = history
            .set_edited_text(plain_hi.id, "manual override")
            .expect("edit overlay");
        assert_eq!(edited.text, "manual override");
        let after_edit = history
            .capture(TextCapture {
                text: "manual override".into(),
                native_formats: Vec::new(),
                source: source("notepad.exe"),
                captured_at_unix_ms: 700,
            })
            .expect("capture matching edited text");
        let CaptureOutcome::Inserted(new_item) = after_edit else {
            panic!("must not merge into an edited overlay item");
        };
        assert_ne!(new_item.id, plain_hi.id);
    }

    #[test]
    fn single_cell_excel_crlf_merges_bidirectionally_with_plain_text() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut history = ClipboardHistory::open(dir.path().join("history.db")).expect("open");
        let xml_1x1 = br#"<?xml version="1.0"?>
<Workbook xmlns="urn:schemas-microsoft-com:office:spreadsheet" xmlns:ss="urn:schemas-microsoft-com:office:spreadsheet">
  <Worksheet ss:Name="Sheet1">
    <Table ss:ExpandedColumnCount="1" ss:ExpandedRowCount="1">
      <Row><Cell><Data ss:Type="Number">42</Data></Cell></Row>
    </Table>
  </Worksheet>
</Workbook>"#;
        let xml_path = write_fmt_file(dir.path(), "excel.xml", xml_1x1);
        let dib_path = write_fmt_file(dir.path(), "excel.dib", &[1u8; 40]);

        let excel_formats = vec![
            ClipboardNativeFormat {
                format_id: 49_300,
                format_name: "XML Spreadsheet".into(),
                data_path: xml_path.clone(),
                size_bytes: xml_1x1.len() as u64,
                sort_order: 0,
            },
            ClipboardNativeFormat {
                format_id: CF_DIB,
                format_name: "CF_DIB".into(),
                data_path: dib_path,
                size_bytes: 40,
                sort_order: 1,
            },
        ];

        // Excel single cell ("42\r\n") -> plain text ("42") merges and preserves Excel formats.
        let CaptureOutcome::Inserted(excel_item) = history
            .capture(TextCapture {
                text: "42\r\n".into(),
                native_formats: excel_formats.clone(),
                source: source("excel.exe"),
                captured_at_unix_ms: 100,
            })
            .expect("capture excel")
        else {
            panic!("expected insert");
        };
        let CaptureOutcome::Updated(plain_merged) = history
            .capture(TextCapture {
                text: "42".into(),
                native_formats: Vec::new(),
                source: source("notepad.exe"),
                captured_at_unix_ms: 200,
            })
            .expect("plain after excel")
        else {
            panic!("plain copy after Excel single cell should merge");
        };
        assert_eq!(plain_merged.id, excel_item.id);
        assert_eq!(plain_merged.text, "42");
        assert_eq!(
            history
                .native_formats(excel_item.id)
                .expect("excel formats kept")
                .len(),
            2
        );

        // Subsequent plain or Excel copy after canonicalization must still merge into the same row.
        let CaptureOutcome::Updated(excel_again) = history
            .capture(TextCapture {
                text: "42\r\n".into(),
                native_formats: excel_formats,
                source: source("excel.exe"),
                captured_at_unix_ms: 250,
            })
            .expect("repeat excel after canonicalized row")
        else {
            panic!("repeat Excel copy after canonicalization must still merge");
        };
        assert_eq!(excel_again.id, excel_item.id);

        // Reverse direction: plain text ("99") -> Excel single cell ("99\r\n") also merges.
        let xml_99 = write_fmt_file(
            dir.path(),
            "excel99.xml",
            &String::from_utf8_lossy(xml_1x1)
                .replace("42", "99")
                .into_bytes(),
        );
        let CaptureOutcome::Inserted(plain_99) = history
            .capture(TextCapture {
                text: "99".into(),
                native_formats: Vec::new(),
                source: source("notepad.exe"),
                captured_at_unix_ms: 300,
            })
            .expect("plain 99")
        else {
            panic!("expected insert");
        };
        let CaptureOutcome::Updated(excel_99) = history
            .capture(TextCapture {
                text: "99\r\n".into(),
                native_formats: vec![ClipboardNativeFormat {
                    format_id: 49_300,
                    format_name: "XML Spreadsheet".into(),
                    data_path: xml_99,
                    size_bytes: xml_1x1.len() as u64,
                    sort_order: 0,
                }],
                source: source("excel.exe"),
                captured_at_unix_ms: 400,
            })
            .expect("excel after plain")
        else {
            panic!("Excel single cell after plain copy should merge");
        };
        assert_eq!(excel_99.id, plain_99.id);
        assert_eq!(
            history
                .native_formats(plain_99.id)
                .expect("xml attached")
                .len(),
            1
        );
    }

    #[test]
    #[ignore = "manual 50k history capture benchmark; run with --ignored --nocapture"]
    fn capture_prefix_index_50k_benchmark() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut history = ClipboardHistory::open(dir.path().join("bench50k.db")).expect("open");
        let body = "benchmark-payload-".repeat(28); // ~504 chars
        {
            let tx = history.connection.transaction().expect("seed tx");
            let mut stmt = tx
                .prepare(
                    "INSERT INTO clipboard_items (
                        content_type, text, image_path, image_width, image_height, file_paths_json,
                        source_window_handle, source_process_id, source_process_name,
                        source_process_icon_path, source_window_title, captured_at_unix_ms,
                        copy_count, last_used_at_unix_ms, use_count, is_favorite, is_pinned
                    ) VALUES ('text', ?1, '', 0, 0, '[]', 1, 1, 'bench.exe', '', 'bench', ?2, 1, ?2, 0, 0, 0)",
                )
                .expect("prepare seed");
            for i in 0..50_000_i64 {
                let text = format!("item-{i:06}-{body}");
                stmt.execute(params![text, 1_000_000 + i]).expect("insert");
            }
            drop(stmt);
            tx.commit().expect("commit seed");
        }
        let rich_html = write_fmt_file(dir.path(), "rich.html", b"<b>Excel Cell Value</b>");
        let target_text = format!("item-025000-{body}");
        history
            .capture(TextCapture {
                text: target_text.clone(),
                native_formats: vec![ClipboardNativeFormat {
                    format_id: 49_200,
                    format_name: "HTML Format".into(),
                    data_path: rich_html,
                    size_bytes: 23,
                    sort_order: 0,
                }],
                source: source("excel.exe"),
                captured_at_unix_ms: 2_000_000,
            })
            .expect("seed rich target");

        fn measure(mut f: impl FnMut(usize)) -> (f64, f64) {
            for w in 0..5 {
                f(w);
            }
            let mut samples = Vec::with_capacity(30);
            for i in 0..30 {
                let t0 = Instant::now();
                f(100 + i);
                samples.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            samples.sort_by(f64::total_cmp);
            (
                samples[samples.len() / 2],
                samples[(samples.len() * 95) / 100],
            )
        }

        let (new_p50, new_p95) = measure(|i| {
            let _ = history
                .capture(TextCapture {
                    text: format!("fresh-capture-{i:06}-{body}"),
                    native_formats: Vec::new(),
                    source: source("notepad.exe"),
                    captured_at_unix_ms: 3_000_000 + i as i64,
                })
                .expect("new capture");
        });
        let (merge_p50, merge_p95) = measure(|i| {
            let _ = history
                .capture(TextCapture {
                    text: target_text.clone(),
                    native_formats: Vec::new(),
                    source: source("qq.exe"),
                    captured_at_unix_ms: 4_000_000 + i as i64,
                })
                .expect("plain merge after rich");
        });
        println!(
            "50k capture benchmark: new_text P50={new_p50:.2}ms P95={new_p95:.2}ms | plain_after_rich_merge P50={merge_p50:.2}ms P95={merge_p95:.2}ms"
        );
        assert!(
            new_p50 < 100.0,
            "50k new capture P50 too slow: {new_p50:.2}ms"
        );
        assert!(
            merge_p50 < 100.0,
            "50k merge capture P50 too slow: {merge_p50:.2}ms"
        );
    }
}
