//! Per-item color tags and free-form annotations (decoupled from source-process categories).

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use super::{ClipboardHistory, ClipboardHistoryError};

pub const MAX_TAG_NAME_CHARS: usize = 40;
pub const MAX_NOTE_CHARS: usize = 1_000;
pub const DEFAULT_TAG_COLOR: &str = "#3b82f6";

pub const TAG_COLOR_PALETTE: [&str; 8] = [
    "#ef4444", "#f97316", "#eab308", "#22c55e", "#06b6d4", "#3b82f6", "#8b5cf6", "#ec4899",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardTag {
    pub id: String,
    pub name: String,
    pub color: String,
    pub sort_order: i64,
    pub item_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedClipboardSearchQuery {
    pub text_query: String,
    pub tag_names: Vec<String>,
    pub note_query: Option<String>,
}

/// Parse user search input into free-text query plus optional `tag:` / `note:` tokens.
/// Supports quoted multi-word values such as `tag:"待办 事项"` or `note:"发票 报销"`.
pub fn parse_clipboard_search_query(raw: &str) -> ParsedClipboardSearchQuery {
    let mut text_tokens = Vec::new();
    let mut tag_names = Vec::new();
    let mut note_parts = Vec::new();

    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let start = i;
        let mut in_quotes = false;
        while i < chars.len() {
            let ch = chars[i];
            if ch == '"' {
                in_quotes = !in_quotes;
                i += 1;
            } else if ch.is_whitespace() && !in_quotes {
                break;
            } else {
                i += 1;
            }
        }
        let token: String = chars[start..i].iter().collect();
        if let Some(rest) = strip_prefix_ignore_ascii_case(&token, "tag:") {
            let cleaned = unquote(rest).trim();
            if !cleaned.is_empty() {
                tag_names.push(cleaned.to_owned());
            }
        } else if let Some(rest) = strip_prefix_ignore_ascii_case(&token, "note:") {
            let cleaned = unquote(rest).trim();
            if !cleaned.is_empty() {
                note_parts.push(cleaned.to_owned());
            }
        } else {
            text_tokens.push(token);
        }
    }

    ParsedClipboardSearchQuery {
        text_query: text_tokens.join(" "),
        tag_names,
        note_query: (!note_parts.is_empty()).then(|| note_parts.join(" ")),
    }
}

fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

fn unquote(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(s)
}

fn normalize_tag_name(name: &str) -> Result<String, ClipboardHistoryError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(ClipboardHistoryError::EmptyCategoryName);
    }
    let clipped: String = trimmed.chars().take(MAX_TAG_NAME_CHARS).collect();
    Ok(clipped)
}

pub(super) fn normalize_tag_color(color: &str) -> String {
    let trimmed = color.trim();
    if let Some(hex) = trimmed.strip_prefix('#')
        && hex.len() == 6
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return format!("#{}", hex.to_ascii_lowercase());
    }
    DEFAULT_TAG_COLOR.to_owned()
}

fn normalize_note(note: &str) -> String {
    note.trim().chars().take(MAX_NOTE_CHARS).collect()
}

// Connection-level writes, shared by the history methods and the archive import, which runs them
// inside its own savepoints.
fn insert_tag(
    connection: &Connection,
    name: &str,
    color: &str,
    now_unix_ms: i64,
) -> Result<ClipboardTag, ClipboardHistoryError> {
    let name = normalize_tag_name(name)?;
    let color = normalize_tag_color(color);
    let duplicate: Option<String> = connection
        .query_row(
            "SELECT id FROM clipboard_tags WHERE name = ?1 COLLATE NOCASE",
            params![&name],
            |row| row.get(0),
        )
        .optional()?;
    if duplicate.is_some() {
        return Err(ClipboardHistoryError::CategoryNameInUse(name));
    }
    let next_order: i64 = connection.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM clipboard_tags",
        [],
        |row| row.get(0),
    )?;
    let id = format!("tag-{}", Uuid::new_v4());
    connection.execute(
        "INSERT INTO clipboard_tags (id, name, color, sort_order, created_at_unix_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![&id, &name, &color, next_order, now_unix_ms],
    )?;
    Ok(ClipboardTag {
        id,
        name,
        color,
        sort_order: next_order,
        item_count: 0,
    })
}

pub(super) fn ensure_tag(
    connection: &Connection,
    name: &str,
    color: &str,
    now_unix_ms: i64,
) -> Result<ClipboardTag, ClipboardHistoryError> {
    let normalized = normalize_tag_name(name)?;
    if let Some(existing) = connection
        .query_row(
            "SELECT id, name, color, sort_order FROM clipboard_tags WHERE name = ?1 COLLATE NOCASE",
            params![&normalized],
            |row| {
                Ok(ClipboardTag {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    color: row.get(2)?,
                    sort_order: row.get(3)?,
                    item_count: 0,
                })
            },
        )
        .optional()?
    {
        return Ok(existing);
    }
    insert_tag(connection, &normalized, color, now_unix_ms)
}

pub(super) fn add_item_tag(
    connection: &Connection,
    item_id: i64,
    tag_id: &str,
    now_unix_ms: i64,
) -> Result<usize, rusqlite::Error> {
    connection.execute(
        "INSERT OR IGNORE INTO clipboard_item_tags (item_id, tag_id, created_at_unix_ms)
         VALUES (?1, ?2, ?3)",
        params![item_id, tag_id, now_unix_ms],
    )
}

pub(super) fn read_note(
    connection: &Connection,
    item_id: i64,
) -> Result<String, ClipboardHistoryError> {
    connection
        .query_row(
            "SELECT note FROM clipboard_items WHERE id = ?1",
            params![item_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(ClipboardHistoryError::ItemNotFound(item_id))
}

pub(super) fn write_note(
    connection: &Connection,
    item_id: i64,
    note: &str,
) -> Result<String, ClipboardHistoryError> {
    let normalized = normalize_note(note);
    let changed = connection.execute(
        "UPDATE clipboard_items SET note = ?1 WHERE id = ?2",
        params![&normalized, item_id],
    )?;
    if changed == 0 {
        return Err(ClipboardHistoryError::ItemNotFound(item_id));
    }
    Ok(normalized)
}

impl ClipboardHistory {
    pub fn tags(&self) -> Result<Vec<ClipboardTag>, ClipboardHistoryError> {
        let mut statement = self.connection.prepare(
            "SELECT t.id, t.name, t.color, t.sort_order,
                    (SELECT COUNT(*)
                     FROM clipboard_item_tags it
                     INNER JOIN clipboard_items i ON i.id = it.item_id
                     WHERE it.tag_id = t.id AND i.deleted_at_unix_ms = 0) AS item_count
             FROM clipboard_tags t
             ORDER BY t.sort_order ASC, t.name COLLATE NOCASE ASC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(ClipboardTag {
                id: row.get(0)?,
                name: row.get(1)?,
                color: row.get(2)?,
                sort_order: row.get(3)?,
                item_count: row.get::<_, i64>(4)?.max(0) as usize,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn create_tag(
        &mut self,
        name: &str,
        color: &str,
        now_unix_ms: i64,
    ) -> Result<ClipboardTag, ClipboardHistoryError> {
        insert_tag(&self.connection, name, color, now_unix_ms)
    }

    pub fn ensure_tag_by_name(
        &mut self,
        name: &str,
        color: &str,
        now_unix_ms: i64,
    ) -> Result<ClipboardTag, ClipboardHistoryError> {
        ensure_tag(&self.connection, name, color, now_unix_ms)
    }

    pub fn update_tag(
        &mut self,
        tag_id: &str,
        name: &str,
        color: &str,
    ) -> Result<ClipboardTag, ClipboardHistoryError> {
        let name = normalize_tag_name(name)?;
        let color = normalize_tag_color(color);
        let duplicate: Option<String> = self
            .connection
            .query_row(
                "SELECT id FROM clipboard_tags WHERE name = ?1 COLLATE NOCASE AND id != ?2",
                params![&name, tag_id],
                |row| row.get(0),
            )
            .optional()?;
        if duplicate.is_some() {
            return Err(ClipboardHistoryError::CategoryNameInUse(name));
        }
        let changed = self.connection.execute(
            "UPDATE clipboard_tags SET name = ?1, color = ?2 WHERE id = ?3",
            params![&name, &color, tag_id],
        )?;
        if changed == 0 {
            return Err(ClipboardHistoryError::CategoryNotFound(tag_id.to_owned()));
        }
        let sort_order: i64 = self.connection.query_row(
            "SELECT sort_order FROM clipboard_tags WHERE id = ?1",
            params![tag_id],
            |row| row.get(0),
        )?;
        let item_count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM clipboard_item_tags it
             INNER JOIN clipboard_items i ON i.id = it.item_id
             WHERE it.tag_id = ?1 AND i.deleted_at_unix_ms = 0",
            params![tag_id],
            |row| row.get(0),
        )?;
        Ok(ClipboardTag {
            id: tag_id.to_owned(),
            name,
            color,
            sort_order,
            item_count: item_count.max(0) as usize,
        })
    }

    pub fn delete_tag(&mut self, tag_id: &str) -> Result<bool, ClipboardHistoryError> {
        let tx = self.connection.transaction()?;
        tx.execute(
            "DELETE FROM clipboard_item_tags WHERE tag_id = ?1",
            params![tag_id],
        )?;
        let deleted = tx.execute("DELETE FROM clipboard_tags WHERE id = ?1", params![tag_id])?;
        tx.commit()?;
        Ok(deleted > 0)
    }

    pub fn item_tags(&self, item_id: i64) -> Result<Vec<ClipboardTag>, ClipboardHistoryError> {
        let mut map = self.item_tags_for_ids(&[item_id])?;
        Ok(map.remove(&item_id).unwrap_or_default())
    }

    pub fn item_tags_for_ids(
        &self,
        item_ids: &[i64],
    ) -> Result<HashMap<i64, Vec<ClipboardTag>>, ClipboardHistoryError> {
        let mut grouped: HashMap<i64, Vec<ClipboardTag>> = HashMap::new();
        if item_ids.is_empty() {
            return Ok(grouped);
        }
        let placeholders = vec!["?"; item_ids.len()].join(", ");
        let sql = format!(
            "SELECT it.item_id, t.id, t.name, t.color, t.sort_order
             FROM clipboard_item_tags it
             INNER JOIN clipboard_tags t ON t.id = it.tag_id
             WHERE it.item_id IN ({placeholders})
             ORDER BY t.sort_order ASC, t.name COLLATE NOCASE ASC"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let params_refs: Vec<&dyn rusqlite::ToSql> = item_ids
            .iter()
            .map(|id| id as &dyn rusqlite::ToSql)
            .collect();
        let rows = statement.query_map(params_refs.as_slice(), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                ClipboardTag {
                    id: row.get(1)?,
                    name: row.get(2)?,
                    color: row.get(3)?,
                    sort_order: row.get(4)?,
                    item_count: 0,
                },
            ))
        })?;
        for row in rows {
            let (item_id, tag) = row?;
            grouped.entry(item_id).or_default().push(tag);
        }
        Ok(grouped)
    }

    pub fn item_notes_for_ids(
        &self,
        item_ids: &[i64],
    ) -> Result<HashMap<i64, String>, ClipboardHistoryError> {
        let mut notes = HashMap::new();
        if item_ids.is_empty() {
            return Ok(notes);
        }
        let placeholders = vec!["?"; item_ids.len()].join(", ");
        let sql = format!(
            "SELECT id, note FROM clipboard_items WHERE id IN ({placeholders}) AND note != ''"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let params_refs: Vec<&dyn rusqlite::ToSql> = item_ids
            .iter()
            .map(|id| id as &dyn rusqlite::ToSql)
            .collect();
        let rows = statement.query_map(params_refs.as_slice(), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, note) = row?;
            notes.insert(id, note);
        }
        Ok(notes)
    }

    pub fn toggle_item_tag(
        &mut self,
        item_id: i64,
        tag_id: &str,
        now_unix_ms: i64,
    ) -> Result<bool, ClipboardHistoryError> {
        let exists: Option<i64> = self
            .connection
            .query_row(
                "SELECT 1 FROM clipboard_item_tags WHERE item_id = ?1 AND tag_id = ?2",
                params![item_id, tag_id],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_some() {
            self.connection.execute(
                "DELETE FROM clipboard_item_tags WHERE item_id = ?1 AND tag_id = ?2",
                params![item_id, tag_id],
            )?;
            Ok(false)
        } else {
            self.connection.execute(
                "INSERT OR IGNORE INTO clipboard_item_tags (item_id, tag_id, created_at_unix_ms)
                 VALUES (?1, ?2, ?3)",
                params![item_id, tag_id, now_unix_ms],
            )?;
            Ok(true)
        }
    }

    pub fn set_item_tags(
        &mut self,
        item_id: i64,
        tag_ids: &[String],
        now_unix_ms: i64,
    ) -> Result<Vec<ClipboardTag>, ClipboardHistoryError> {
        let tx = self.connection.transaction()?;
        tx.execute(
            "DELETE FROM clipboard_item_tags WHERE item_id = ?1",
            params![item_id],
        )?;
        let mut seen = HashSet::new();
        for tag_id in tag_ids {
            if seen.insert(tag_id.as_str()) {
                tx.execute(
                    "INSERT OR IGNORE INTO clipboard_item_tags (item_id, tag_id, created_at_unix_ms)
                     VALUES (?1, ?2, ?3)",
                    params![item_id, tag_id, now_unix_ms],
                )?;
            }
        }
        tx.commit()?;
        self.item_tags(item_id)
    }

    pub fn batch_add_tag(
        &mut self,
        item_ids: &[i64],
        tag_id: &str,
        now_unix_ms: i64,
    ) -> Result<usize, ClipboardHistoryError> {
        let tx = self.connection.transaction()?;
        let mut added = 0usize;
        for &item_id in item_ids {
            added += add_item_tag(&tx, item_id, tag_id, now_unix_ms)?;
        }
        tx.commit()?;
        Ok(added)
    }

    pub fn batch_remove_tag(
        &mut self,
        item_ids: &[i64],
        tag_id: &str,
    ) -> Result<usize, ClipboardHistoryError> {
        let tx = self.connection.transaction()?;
        let mut removed = 0usize;
        for &item_id in item_ids {
            removed += tx.execute(
                "DELETE FROM clipboard_item_tags WHERE item_id = ?1 AND tag_id = ?2",
                params![item_id, tag_id],
            )?;
        }
        tx.commit()?;
        Ok(removed)
    }

    pub fn item_note(&self, item_id: i64) -> Result<String, ClipboardHistoryError> {
        read_note(&self.connection, item_id)
    }

    pub fn set_item_note(
        &mut self,
        item_id: i64,
        note: &str,
    ) -> Result<String, ClipboardHistoryError> {
        write_note(&self.connection, item_id, note)
    }

    pub(super) fn resolve_tag_ids_by_names(
        &self,
        names: &[String],
    ) -> Result<(Vec<String>, bool), ClipboardHistoryError> {
        if names.is_empty() {
            return Ok((Vec::new(), false));
        }
        let mut resolved = Vec::with_capacity(names.len());
        for name in names {
            let found: Option<String> = self
                .connection
                .query_row(
                    "SELECT id FROM clipboard_tags WHERE name = ?1 COLLATE NOCASE",
                    params![name],
                    |row| row.get(0),
                )
                .optional()?;
            match found {
                Some(id) => {
                    if !resolved.contains(&id) {
                        resolved.push(id);
                    }
                }
                None => return Ok((Vec::new(), true)),
            }
        }
        Ok((resolved, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BUILTIN_ALL_CATEGORY_ID, CaptureSource, ClipboardHistoryFilter, ClipboardSearchScope,
        SearchSnippetSource, TextCapture,
    };

    fn source() -> CaptureSource {
        CaptureSource {
            window_handle: 1,
            process_id: 100,
            process_name: "code.exe".into(),
            process_icon_path: String::new(),
            window_title: "editor".into(),
        }
    }

    #[test]
    fn parse_search_query_splits_tag_note_and_free_text() {
        let parsed =
            parse_clipboard_search_query(r#"tag:work tag:"前端 样式" note:发票 hello world"#);
        assert_eq!(parsed.tag_names, vec!["work", "前端 样式"]);
        assert_eq!(parsed.note_query.as_deref(), Some("发票"));
        assert_eq!(parsed.text_query, "hello world");
    }

    #[test]
    fn tags_and_notes_crud_filtering_revival_and_note_snippet() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("tags.sqlite");
        let mut history = ClipboardHistory::open(&db).expect("open");

        let item_a = match history
            .capture(TextCapture {
                text: "alpha content".into(),
                native_formats: Vec::new(),
                source: source(),
                captured_at_unix_ms: 1_000,
            })
            .expect("capture a")
        {
            crate::CaptureOutcome::Inserted(item) | crate::CaptureOutcome::Updated(item) => item,
            other => panic!("unexpected capture outcome: {other:?}"),
        };
        let item_b = match history
            .capture(TextCapture {
                text: "beta content".into(),
                native_formats: Vec::new(),
                source: source(),
                captured_at_unix_ms: 2_000,
            })
            .expect("capture b")
        {
            crate::CaptureOutcome::Inserted(item) | crate::CaptureOutcome::Updated(item) => item,
            other => panic!("unexpected capture outcome: {other:?}"),
        };

        let tag_work = history
            .create_tag("工作", "#3b82f6", 3_000)
            .expect("tag work");
        let tag_urgent = history
            .create_tag("紧急", "#ef4444", 3_001)
            .expect("tag urgent");
        assert!(
            history
                .toggle_item_tag(item_a.id, &tag_work.id, 3_010)
                .expect("add tag")
        );
        assert!(
            history
                .toggle_item_tag(item_a.id, &tag_urgent.id, 3_011)
                .expect("add urgent")
        );
        history
            .set_item_note(item_a.id, "报销发票 2026-12")
            .expect("set note");
        assert_eq!(
            history.item_note(item_a.id).expect("read note"),
            "报销发票 2026-12"
        );

        // Filter by tag via ClipboardHistoryFilter
        let filter = ClipboardHistoryFilter {
            tag_ids: vec![tag_work.id.clone()],
            ..Default::default()
        };
        let page = history
            .filtered_summary_page(
                "",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Content,
                0,
                20,
                None,
                None,
                &filter,
            )
            .expect("filter by tag");
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].item.id, item_a.id);
        assert_eq!(page.items[0].tags.len(), 2);
        assert_eq!(page.items[0].note, "报销发票 2026-12");

        // Search via tag: and note: tokens -> note snippet highlighted with SearchSnippetSource::Note
        let note_page = history
            .filtered_summary_page(
                "tag:工作 note:发票",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Content,
                0,
                20,
                None,
                None,
                &ClipboardHistoryFilter::default(),
            )
            .expect("tag + note search");
        assert_eq!(note_page.total, 1);
        assert_eq!(note_page.items[0].item.id, item_a.id);
        let snippet = note_page.items[0]
            .search_match
            .as_ref()
            .expect("note match snippet");
        assert_eq!(snippet.source, SearchSnippetSource::Note);
        assert!(!snippet.highlight_ranges.is_empty());

        // Duplicate capture revives existing item and preserves both tags and note!
        let revived = match history
            .capture(TextCapture {
                text: "alpha content".into(),
                native_formats: Vec::new(),
                source: source(),
                captured_at_unix_ms: 9_000,
            })
            .expect("revive a")
        {
            crate::CaptureOutcome::Inserted(item) | crate::CaptureOutcome::Updated(item) => item,
            other => panic!("unexpected revive outcome: {other:?}"),
        };
        assert_eq!(revived.id, item_a.id);
        assert_eq!(
            history.item_tags(item_a.id).expect("tags preserved").len(),
            2
        );
        assert_eq!(
            history.item_note(item_a.id).expect("note preserved"),
            "报销发票 2026-12"
        );

        // Batch add tag and delete tag
        assert_eq!(
            history
                .batch_add_tag(&[item_a.id, item_b.id], &tag_work.id, 9_500)
                .expect("batch add"),
            1
        );
        assert!(history.delete_tag(&tag_urgent.id).expect("delete tag"));
        assert_eq!(
            history.item_tags(item_a.id).expect("remaining tags").len(),
            1
        );
    }
}
