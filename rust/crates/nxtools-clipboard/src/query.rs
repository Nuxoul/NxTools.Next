use std::collections::HashMap;

use rusqlite::{Row, params};

use super::{
    CLIPBOARD_SUMMARY_CHARACTERS, ClipboardCategoryKind, ClipboardHistory, ClipboardHistoryCounts,
    ClipboardHistoryError, ClipboardHistoryPage, ClipboardItem, ClipboardItemSummary,
    ClipboardKind, ClipboardNativeFormat, ClipboardPageCursor, ClipboardSearchScope,
    ClipboardSummaryPage, SEARCH_SNIPPET_MAX_HIGHLIGHTS, SearchSnippet, SearchSnippetSource,
    find_highlight_ranges, map_item, map_native_format,
    search_snippet::extract_search_snippet_text, tags::parse_clipboard_search_query,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClipboardHistoryFilter {
    pub source_process: Option<String>,
    /// Inclusive start, exclusive end; both refer to capture time, not last use.
    pub captured_between_unix_ms: Option<(i64, i64)>,
    /// Optional per-item color tag IDs (all specified tags must match).
    pub tag_ids: Vec<String>,
    /// When true, restrict results to entries with a non-empty user note.
    pub note_only: bool,
    /// Optional content kind filter orthogonal to History/Favorites view selection.
    pub kind: Option<ClipboardKind>,
    /// When true, restrict results to text entries containing an http(s) link.
    pub links_only: bool,
    /// Optional paste-status filter (`Some(true)` = pasted at least once, `Some(false)` = never pasted).
    pub pasted_state: Option<bool>,
}

fn encode_pasted_state(state: Option<bool>) -> i64 {
    match state {
        Some(true) => 1,
        Some(false) => -1,
        None => 0,
    }
}

// One filtered/order owner for the original full and bounded summary projections.
const FILTER: &str = "deleted_at_unix_ms = 0
    AND (?1 IS NULL OR content_type = ?1)
    AND (?2 = 0 OR is_favorite = 1)
    AND (?3 IS NULL OR EXISTS (
        SELECT 1 FROM clipboard_category_sources AS category_source
        WHERE category_source.category_id = ?3
          AND category_source.process_name = clipboard_items.source_process_name
    ))
    AND (?6 IS NULL OR source_process_name = ?6 COLLATE NOCASE)
    AND (?7 IS NULL OR captured_at_unix_ms >= ?7)
    AND (?8 IS NULL OR captured_at_unix_ms < ?8)
    AND (?9 = '' OR (
        SELECT COUNT(DISTINCT item_tag.tag_id)
        FROM clipboard_item_tags AS item_tag
        WHERE item_tag.item_id = clipboard_items.id
          AND instr(?9, char(31) || item_tag.tag_id || char(31)) > 0
    ) = ?10)
    AND (?11 = 0 OR note != '')
    AND (?12 = '' OR instr(lower(note), lower(?12)) > 0)
    AND (?13 = 0 OR (content_type = 'text' AND (instr(lower(text), 'http://') > 0 OR instr(lower(text), 'https://') > 0)))
    AND (?14 = 0 OR (?14 > 0 AND use_count > 0) OR (?14 < 0 AND use_count = 0))
    AND (?4 = '' OR instr(lower(text), lower(?4)) > 0
        OR instr(lower(note), lower(?4)) > 0
        OR (content_type = 'files' AND instr(lower(file_paths_json), lower(?4)) > 0)
        OR (?5 = 1 AND (instr(lower(image_path), lower(?4)) > 0
            OR instr(lower(file_paths_json), lower(?4)) > 0
            OR instr(lower(source_process_name), lower(?4)) > 0
            OR instr(lower(source_window_title), lower(?4)) > 0)))";
const ORDER: &str = "is_pinned DESC, last_used_at_unix_ms DESC, captured_at_unix_ms DESC, id DESC";
const FULL_COLUMNS: &str = "id, content_type, text, image_path, image_width, image_height,
    file_paths_json, source_window_handle, source_process_id, source_process_name,
    source_process_icon_path, source_window_title, captured_at_unix_ms,
    last_used_at_unix_ms, copy_count, is_favorite, is_pinned, deleted_at_unix_ms";
const SUMMARY_COLUMNS: &str = "id, content_type, nxt_clip_summary(text), image_path,
    image_width, image_height, file_paths_json, source_window_handle, source_process_id,
    source_process_name, source_process_icon_path, source_window_title, captured_at_unix_ms,
    last_used_at_unix_ms, copy_count, is_favorite, is_pinned, deleted_at_unix_ms,
    nxt_clip_chars(text), nxt_clip_search_window(text, ?4), note,
    nxt_clip_search_window(note, CASE WHEN ?12 != '' THEN ?12 ELSE ?4 END),
    has_edited_overlay, use_count,
    CASE WHEN has_edited_overlay = 0 AND EXISTS (
        SELECT 1 FROM clipboard_item_formats AS fmt
        WHERE fmt.clipboard_item_id = clipboard_items.id
          AND lower(fmt.format_name) IN ('html format', 'text/html')
    ) THEN 1 ELSE 0 END";
// Keep the SQL projection's scalar limit tied to the public API constant.
const _: [(); CLIPBOARD_SUMMARY_CHARACTERS] = [(); 400];
// Every ORDER column is NOT NULL and descending, so one row-value bound matches the page
// boundary and lets SQLite seek the usage index instead of walking the preceding rows.
const AFTER_CURSOR: &str =
    "(is_pinned, last_used_at_unix_ms, captured_at_unix_ms, id) < (?15, ?16, ?17, ?18)";

fn map_summary(
    row: &Row<'_>,
    text_query: &str,
    note_query: &str,
) -> rusqlite::Result<ClipboardItemSummary> {
    let item = map_item(row)?;
    let text_character_count = row.get::<_, i64>(18)? as usize;
    let body_snippet = row.get::<_, Option<String>>(19)?;
    let note = row.get::<_, String>(20)?;
    let note_snippet = row.get::<_, Option<String>>(21)?;
    let has_edited_overlay = row.get::<_, i64>(22)? != 0;
    let use_count = row.get::<_, u32>(23)?;
    let has_html_format = row.get::<_, i64>(24)? != 0;
    let search_match = if let Some(snippet) = body_snippet {
        let highlight_ranges =
            find_highlight_ranges(&snippet, text_query, SEARCH_SNIPPET_MAX_HIGHLIGHTS);
        Some(SearchSnippet {
            snippet,
            highlight_ranges,
            source: SearchSnippetSource::Body,
        })
    } else if let Some(snippet) = note_snippet {
        let effective_note_query = if !note_query.is_empty() {
            note_query
        } else {
            text_query
        };
        let highlight_ranges = find_highlight_ranges(
            &snippet,
            effective_note_query,
            SEARCH_SNIPPET_MAX_HIGHLIGHTS,
        );
        Some(SearchSnippet {
            snippet,
            highlight_ranges,
            source: SearchSnippetSource::Note,
        })
    } else {
        None
    };
    Ok(ClipboardItemSummary {
        item,
        text_character_count,
        search_match,
        note,
        tags: Vec::new(),
        has_edited_overlay,
        use_count,
        has_html_format,
    })
}

fn encode_tag_filter_ids(tag_ids: &[String]) -> (String, i64) {
    if tag_ids.is_empty() {
        return (String::new(), 0);
    }
    let mut unique: Vec<&str> = Vec::with_capacity(tag_ids.len());
    for id in tag_ids {
        let trimmed = id.trim();
        if !trimmed.is_empty() && !unique.contains(&trimmed) {
            unique.push(trimmed);
        }
    }
    if unique.is_empty() {
        return (String::new(), 0);
    }
    let mut encoded = String::from("\x1f");
    for id in &unique {
        encoded.push_str(id);
        encoded.push('\x1f');
    }
    (encoded, unique.len() as i64)
}

pub(super) fn register_summary_functions(
    connection: &rusqlite::Connection,
) -> rusqlite::Result<()> {
    let flags = rusqlite::functions::FunctionFlags::SQLITE_UTF8
        | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC
        | rusqlite::functions::FunctionFlags::SQLITE_INNOCUOUS;
    connection.create_scalar_function("nxt_clip_summary", 1, flags, |context| {
        let text = context.get_raw(0).as_str()?;
        Ok(text
            .chars()
            .take(CLIPBOARD_SUMMARY_CHARACTERS)
            .collect::<String>())
    })?;
    connection.create_scalar_function("nxt_clip_chars", 1, flags, |context| {
        Ok(context.get_raw(0).as_str()?.chars().count() as i64)
    })?;
    connection.create_scalar_function("nxt_clip_search_window", 2, flags, |context| {
        let text = context.get_raw(0).as_str()?;
        let query = context.get_raw(1).as_str()?;
        Ok(extract_search_snippet_text(text, query))
    })
}

impl ClipboardHistory {
    /// Resolve a real active item into the original all-history order without loading
    /// unbounded payloads. Count and page use the same worker-owned SQLite transaction.
    pub fn page_containing_item(
        &mut self,
        item_id: i64,
        limit: usize,
    ) -> Result<(usize, ClipboardHistoryPage), ClipboardHistoryError> {
        let transaction = self.connection.unchecked_transaction()?;
        let position = self.position_before_item(item_id)?;
        let page_limit = limit.clamp(1, 500);
        let offset = position / page_limit * page_limit;
        let page = self.query_page(
            "",
            None,
            false,
            None,
            ClipboardSearchScope::Content,
            offset,
            page_limit,
            None,
            None,
        )?;
        if !page.items.iter().any(|item| item.id == item_id) {
            return Err(ClipboardHistoryError::ItemNotFound(item_id));
        }
        transaction.commit()?;
        Ok((offset, page))
    }

    /// Locate an active row in the all-history summary order within one SQLite snapshot.
    pub fn summary_page_containing_item(
        &mut self,
        item_id: i64,
        limit: usize,
    ) -> Result<(usize, ClipboardSummaryPage), ClipboardHistoryError> {
        let transaction = self.connection.unchecked_transaction()?;
        let position = self.position_before_item(item_id)?;
        let page_limit = limit.clamp(1, 500);
        let offset = position / page_limit * page_limit;
        let page = self.summary_category_page_with_total(
            "",
            super::BUILTIN_ALL_CATEGORY_ID,
            ClipboardSearchScope::Content,
            offset,
            page_limit,
            None,
        )?;
        if !page.items.iter().any(|row| row.item.id == item_id) {
            return Err(ClipboardHistoryError::ItemNotFound(item_id));
        }
        transaction.commit()?;
        Ok((offset, page))
    }

    fn position_before_item(&self, item_id: i64) -> Result<usize, ClipboardHistoryError> {
        Ok(self.connection.query_row(
            "SELECT COUNT(*) FROM clipboard_items AS candidate
             JOIN clipboard_items AS target ON target.id = ?1 AND target.deleted_at_unix_ms = 0
             WHERE candidate.deleted_at_unix_ms = 0 AND
               (candidate.is_pinned, candidate.last_used_at_unix_ms, candidate.captured_at_unix_ms, candidate.id)
               > (target.is_pinned, target.last_used_at_unix_ms, target.captured_at_unix_ms, target.id)",
            params![item_id], |row| row.get::<_, i64>(0),
        )? as usize)
    }

    pub fn recent(&self, limit: usize) -> Result<Vec<ClipboardItem>, ClipboardHistoryError> {
        self.query("", None, false, None, ClipboardSearchScope::Content, limit)
    }

    // Export has a fixed active-row snapshot and a known total. Seek the usage
    // index directly rather than re-counting or walking the preceding pages.
    pub(super) fn archive_page(
        &self,
        cursor: Option<ClipboardPageCursor>,
        limit: usize,
    ) -> Result<Vec<ClipboardItem>, ClipboardHistoryError> {
        let Some(cursor) = cursor else {
            return self.recent(limit);
        };
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT {FULL_COLUMNS} FROM clipboard_items
             WHERE deleted_at_unix_ms = 0
               AND (is_pinned, last_used_at_unix_ms, captured_at_unix_ms, id) < (?1, ?2, ?3, ?4)
             ORDER BY {ORDER} LIMIT ?5"
        ))?;
        let rows = statement.query_map(
            params![
                cursor.is_pinned,
                cursor.last_used_at_unix_ms,
                cursor.captured_at_unix_ms,
                cursor.id,
                limit as i64,
            ],
            map_item,
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn native_formats_for_page(
        &self,
        items: &[ClipboardItem],
    ) -> Result<HashMap<i64, Vec<ClipboardNativeFormat>>, ClipboardHistoryError> {
        let placeholders = vec!["?"; items.len()].join(",");
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT f.format_id, f.format_name, f.data_path, f.size_bytes, f.sort_order, f.clipboard_item_id
             FROM clipboard_item_formats f
             INNER JOIN clipboard_items i ON i.id = f.clipboard_item_id
             WHERE f.clipboard_item_id IN ({placeholders})
               AND i.has_edited_overlay = 0
             ORDER BY f.clipboard_item_id, f.sort_order, f.format_id, f.format_name"
        ))?;
        let ids = rusqlite::params_from_iter(items.iter().map(|item| item.id));
        let mut rows = statement.query(ids)?;
        let mut formats = HashMap::<i64, Vec<ClipboardNativeFormat>>::new();
        while let Some(row) = rows.next()? {
            formats
                .entry(row.get(5)?)
                .or_default()
                .push(map_native_format(row)?);
        }
        Ok(formats)
    }

    pub fn counts(&self) -> Result<ClipboardHistoryCounts, ClipboardHistoryError> {
        self.connection
            .query_row(
                "SELECT COUNT(*),
                        COALESCE(SUM(content_type = 'text'), 0),
                        COALESCE(SUM(content_type = 'image'), 0),
                        COALESCE(SUM(content_type = 'files'), 0)
                 FROM clipboard_items
                 WHERE deleted_at_unix_ms = 0",
                [],
                |row| {
                    Ok(ClipboardHistoryCounts {
                        total: row.get::<_, i64>(0)? as usize,
                        text: row.get::<_, i64>(1)? as usize,
                        images: row.get::<_, i64>(2)? as usize,
                        files: row.get::<_, i64>(3)? as usize,
                    })
                },
            )
            .map_err(Into::into)
    }

    pub fn recent_by_kind(
        &self,
        kind: ClipboardKind,
        limit: usize,
    ) -> Result<Vec<ClipboardItem>, ClipboardHistoryError> {
        self.query(
            "",
            Some(kind),
            false,
            None,
            ClipboardSearchScope::Content,
            limit,
        )
    }

    pub fn search(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<ClipboardItem>, ClipboardHistoryError> {
        self.query(
            query,
            None,
            false,
            None,
            ClipboardSearchScope::Content,
            limit,
        )
    }

    /// Independent full-content keyset page for trusted extension reads. The worker
    /// compares this connection's mutation count before continuing an existing cursor.
    pub fn extension_page(
        &self,
        query: &str,
        cursor: Option<ClipboardPageCursor>,
        limit: usize,
    ) -> Result<(ClipboardHistoryPage, String), ClipboardHistoryError> {
        let revision = self.mutation_revision()?;
        let page = self.query_page(
            query,
            None,
            false,
            None,
            ClipboardSearchScope::Extended,
            0,
            limit.clamp(1, 32),
            None,
            cursor,
        )?;
        Ok((page, revision))
    }

    pub fn mutation_revision(&self) -> Result<String, ClipboardHistoryError> {
        let external: i64 = self
            .connection
            .query_row("PRAGMA data_version", [], |row| row.get(0))?;
        Ok(format!(
            "{}:{}:{external}",
            self.read_session,
            self.connection.total_changes()
        ))
    }

    pub fn search_extended(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<ClipboardItem>, ClipboardHistoryError> {
        self.query(
            query,
            None,
            false,
            None,
            ClipboardSearchScope::Extended,
            limit,
        )
    }

    pub fn search_by_kind(
        &self,
        query: &str,
        kind: ClipboardKind,
        limit: usize,
    ) -> Result<Vec<ClipboardItem>, ClipboardHistoryError> {
        self.query(
            query,
            Some(kind),
            false,
            None,
            ClipboardSearchScope::Content,
            limit,
        )
    }

    pub fn query_category(
        &self,
        query: &str,
        category_id: &str,
        limit: usize,
    ) -> Result<Vec<ClipboardItem>, ClipboardHistoryError> {
        self.query_category_with_scope(query, category_id, ClipboardSearchScope::Content, limit)
    }

    pub fn query_category_with_scope(
        &self,
        query: &str,
        category_id: &str,
        search_scope: ClipboardSearchScope,
        limit: usize,
    ) -> Result<Vec<ClipboardItem>, ClipboardHistoryError> {
        let category = self.category_by_id(category_id)?;
        match category.kind {
            ClipboardCategoryKind::All => self.query(query, None, false, None, search_scope, limit),
            ClipboardCategoryKind::Favorite => {
                self.query(query, None, true, None, search_scope, limit)
            }
            ClipboardCategoryKind::Text => self.query(
                query,
                Some(ClipboardKind::Text),
                false,
                None,
                search_scope,
                limit,
            ),
            ClipboardCategoryKind::Image => self.query(
                query,
                Some(ClipboardKind::Image),
                false,
                None,
                search_scope,
                limit,
            ),
            ClipboardCategoryKind::Files => self.query(
                query,
                Some(ClipboardKind::Files),
                false,
                None,
                search_scope,
                limit,
            ),
            ClipboardCategoryKind::Custom => {
                self.query(query, None, false, Some(category_id), search_scope, limit)
            }
        }
    }

    pub fn query_category_page(
        &self,
        query: &str,
        category_id: &str,
        search_scope: ClipboardSearchScope,
        offset: usize,
        limit: usize,
    ) -> Result<ClipboardHistoryPage, ClipboardHistoryError> {
        self.query_category_page_with_total(query, category_id, search_scope, offset, limit, None)
    }

    pub fn query_category_page_with_total(
        &self,
        query: &str,
        category_id: &str,
        search_scope: ClipboardSearchScope,
        offset: usize,
        limit: usize,
        known_total: Option<usize>,
    ) -> Result<ClipboardHistoryPage, ClipboardHistoryError> {
        self.query_category_page_with_cursor(
            query,
            category_id,
            search_scope,
            offset,
            limit,
            None,
            known_total,
        )
    }

    pub fn query_category_page_after(
        &self,
        query: &str,
        category_id: &str,
        search_scope: ClipboardSearchScope,
        cursor: ClipboardPageCursor,
        limit: usize,
        known_total: Option<usize>,
    ) -> Result<ClipboardHistoryPage, ClipboardHistoryError> {
        self.query_category_page_with_cursor(
            query,
            category_id,
            search_scope,
            0,
            limit,
            Some(cursor),
            known_total,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn query_category_page_with_cursor(
        &self,
        query: &str,
        category_id: &str,
        search_scope: ClipboardSearchScope,
        offset: usize,
        limit: usize,
        cursor: Option<ClipboardPageCursor>,
        known_total: Option<usize>,
    ) -> Result<ClipboardHistoryPage, ClipboardHistoryError> {
        let category = self.category_by_id(category_id)?;
        match category.kind {
            ClipboardCategoryKind::All => self.query_page(
                query,
                None,
                false,
                None,
                search_scope,
                offset,
                limit,
                known_total,
                cursor,
            ),
            ClipboardCategoryKind::Favorite => self.query_page(
                query,
                None,
                true,
                None,
                search_scope,
                offset,
                limit,
                known_total,
                cursor,
            ),
            ClipboardCategoryKind::Text => self.query_page(
                query,
                Some(ClipboardKind::Text),
                false,
                None,
                search_scope,
                offset,
                limit,
                known_total,
                cursor,
            ),
            ClipboardCategoryKind::Image => self.query_page(
                query,
                Some(ClipboardKind::Image),
                false,
                None,
                search_scope,
                offset,
                limit,
                known_total,
                cursor,
            ),
            ClipboardCategoryKind::Files => self.query_page(
                query,
                Some(ClipboardKind::Files),
                false,
                None,
                search_scope,
                offset,
                limit,
                known_total,
                cursor,
            ),
            ClipboardCategoryKind::Custom => self.query_page(
                query,
                None,
                false,
                Some(category_id),
                search_scope,
                offset,
                limit,
                known_total,
                cursor,
            ),
        }
    }

    /// Bounded list projection; search, categories and ordering use the full-history predicate.
    pub fn summary_category_page_with_total(
        &self,
        query: &str,
        category_id: &str,
        scope: ClipboardSearchScope,
        offset: usize,
        limit: usize,
        known_total: Option<usize>,
    ) -> Result<ClipboardSummaryPage, ClipboardHistoryError> {
        self.filtered_summary_page(
            query,
            category_id,
            scope,
            offset,
            limit,
            None,
            known_total,
            &ClipboardHistoryFilter::default(),
        )
    }

    pub fn summary_category_page_after(
        &self,
        query: &str,
        category_id: &str,
        scope: ClipboardSearchScope,
        cursor: ClipboardPageCursor,
        limit: usize,
        known_total: Option<usize>,
    ) -> Result<ClipboardSummaryPage, ClipboardHistoryError> {
        self.filtered_summary_page(
            query,
            category_id,
            scope,
            0,
            limit,
            Some(cursor),
            known_total,
            &ClipboardHistoryFilter::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn filtered_summary_page(
        &self,
        query: &str,
        category_id: &str,
        scope: ClipboardSearchScope,
        offset: usize,
        limit: usize,
        cursor: Option<ClipboardPageCursor>,
        known_total: Option<usize>,
        filters: &ClipboardHistoryFilter,
    ) -> Result<ClipboardSummaryPage, ClipboardHistoryError> {
        let category = self.category_by_id(category_id)?;
        let (cat_kind, favorite, source) = match category.kind {
            ClipboardCategoryKind::All => (None, false, None),
            ClipboardCategoryKind::Favorite => (None, true, None),
            ClipboardCategoryKind::Text => (Some(ClipboardKind::Text), false, None),
            ClipboardCategoryKind::Image => (Some(ClipboardKind::Image), false, None),
            ClipboardCategoryKind::Files => (Some(ClipboardKind::Files), false, None),
            ClipboardCategoryKind::Custom => (None, false, Some(category_id)),
        };
        let kind = match (cat_kind, filters.kind) {
            (Some(a), Some(b)) if a != b => {
                return Ok(ClipboardSummaryPage {
                    items: Vec::new(),
                    total: 0,
                    has_more: false,
                });
            }
            (Some(a), _) => Some(a),
            (None, b) => b,
        };
        let parsed = parse_clipboard_search_query(query);
        let (query_tag_ids, missing_named_tag) =
            self.resolve_tag_ids_by_names(&parsed.tag_names)?;
        if missing_named_tag {
            return Ok(ClipboardSummaryPage {
                items: Vec::new(),
                total: 0,
                has_more: false,
            });
        }
        let mut effective_filters = filters.clone();
        for tag_id in query_tag_ids {
            if !effective_filters.tag_ids.contains(&tag_id) {
                effective_filters.tag_ids.push(tag_id);
            }
        }
        let text_query = parsed.text_query.as_str();
        let note_query = parsed.note_query.as_deref().unwrap_or("");
        let total = self.filtered_total(
            text_query,
            note_query,
            kind,
            favorite,
            source,
            scope,
            known_total,
            &effective_filters,
        )?;
        let page_limit = limit.clamp(1, 500);
        let (mut items, has_more) = if let Some(cursor) = cursor {
            let mut items = self.select_items_after(
                text_query,
                note_query,
                kind,
                favorite,
                source,
                scope,
                &effective_filters,
                cursor,
                page_limit.saturating_add(1),
                SUMMARY_COLUMNS,
                |row| map_summary(row, text_query, note_query),
            )?;
            let more = items.len() > page_limit;
            items.truncate(page_limit);
            (items, more)
        } else {
            let items = self.select_items(
                text_query,
                note_query,
                kind,
                favorite,
                source,
                scope,
                &effective_filters,
                offset,
                page_limit,
                SUMMARY_COLUMNS,
                |row| map_summary(row, text_query, note_query),
            )?;
            let more = offset.saturating_add(items.len()) < total;
            (items, more)
        };
        let ids: Vec<i64> = items.iter().map(|summary| summary.item.id).collect();
        let mut grouped_tags = self.item_tags_for_ids(&ids)?;
        for summary in &mut items {
            summary.tags = grouped_tags.remove(&summary.item.id).unwrap_or_default();
        }
        Ok(ClipboardSummaryPage {
            items: std::mem::take(&mut items),
            total,
            has_more,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn filtered_total(
        &self,
        query: &str,
        note_query: &str,
        kind: Option<ClipboardKind>,
        favorite: bool,
        source: Option<&str>,
        scope: ClipboardSearchScope,
        known_total: Option<usize>,
        filters: &ClipboardHistoryFilter,
    ) -> Result<usize, ClipboardHistoryError> {
        if let Some(total) = known_total {
            return Ok(total);
        }
        let (tag_ids_delimited, tag_ids_count) = encode_tag_filter_ids(&filters.tag_ids);
        let sql = format!("SELECT COUNT(*) FROM clipboard_items WHERE {FILTER}");
        Ok(self.connection.query_row(
            &sql,
            params![
                kind.map(ClipboardKind::as_str),
                favorite,
                source,
                query,
                scope == ClipboardSearchScope::Extended,
                filters.source_process.as_deref(),
                filters.captured_between_unix_ms.map(|(start, _)| start),
                filters.captured_between_unix_ms.map(|(_, end)| end),
                tag_ids_delimited,
                tag_ids_count,
                filters.note_only,
                note_query,
                filters.links_only,
                encode_pasted_state(filters.pasted_state),
            ],
            |row| row.get::<_, i64>(0),
        )? as usize)
    }

    #[allow(clippy::too_many_arguments)]
    fn select_items<T>(
        &self,
        query: &str,
        note_query: &str,
        kind: Option<ClipboardKind>,
        favorite: bool,
        source: Option<&str>,
        scope: ClipboardSearchScope,
        filters: &ClipboardHistoryFilter,
        offset: usize,
        limit: usize,
        columns: &str,
        map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, ClipboardHistoryError> {
        let (tag_ids_delimited, tag_ids_count) = encode_tag_filter_ids(&filters.tag_ids);
        let sql = format!(
            "SELECT {columns} FROM clipboard_items WHERE {FILTER} ORDER BY {ORDER} LIMIT ?15 OFFSET ?16"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map(
            params![
                kind.map(ClipboardKind::as_str),
                favorite,
                source,
                query,
                scope == ClipboardSearchScope::Extended,
                filters.source_process.as_deref(),
                filters.captured_between_unix_ms.map(|(start, _)| start),
                filters.captured_between_unix_ms.map(|(_, end)| end),
                tag_ids_delimited,
                tag_ids_count,
                filters.note_only,
                note_query,
                filters.links_only,
                encode_pasted_state(filters.pasted_state),
                limit as i64,
                offset as i64,
            ],
            map,
        )?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    #[allow(clippy::too_many_arguments)]
    fn select_items_after<T>(
        &self,
        query: &str,
        note_query: &str,
        kind: Option<ClipboardKind>,
        favorite: bool,
        source: Option<&str>,
        scope: ClipboardSearchScope,
        filters: &ClipboardHistoryFilter,
        cursor: ClipboardPageCursor,
        limit: usize,
        columns: &str,
        map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, ClipboardHistoryError> {
        let (tag_ids_delimited, tag_ids_count) = encode_tag_filter_ids(&filters.tag_ids);
        let sql = format!(
            "SELECT {columns} FROM clipboard_items WHERE {FILTER} AND {AFTER_CURSOR} ORDER BY {ORDER} LIMIT ?19"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map(
            params![
                kind.map(ClipboardKind::as_str),
                favorite,
                source,
                query,
                scope == ClipboardSearchScope::Extended,
                filters.source_process.as_deref(),
                filters.captured_between_unix_ms.map(|(start, _)| start),
                filters.captured_between_unix_ms.map(|(_, end)| end),
                tag_ids_delimited,
                tag_ids_count,
                filters.note_only,
                note_query,
                filters.links_only,
                encode_pasted_state(filters.pasted_state),
                i64::from(cursor.is_pinned),
                cursor.last_used_at_unix_ms,
                cursor.captured_at_unix_ms,
                cursor.id,
                limit as i64,
            ],
            map,
        )?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    fn query(
        &self,
        query: &str,
        kind: Option<ClipboardKind>,
        favorite_only: bool,
        source_category_id: Option<&str>,
        search_scope: ClipboardSearchScope,
        limit: usize,
    ) -> Result<Vec<ClipboardItem>, ClipboardHistoryError> {
        self.query_items(
            query,
            kind,
            favorite_only,
            source_category_id,
            search_scope,
            0,
            limit,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn query_page(
        &self,
        query: &str,
        kind: Option<ClipboardKind>,
        favorite_only: bool,
        source_category_id: Option<&str>,
        search_scope: ClipboardSearchScope,
        offset: usize,
        limit: usize,
        known_total: Option<usize>,
        cursor: Option<ClipboardPageCursor>,
    ) -> Result<ClipboardHistoryPage, ClipboardHistoryError> {
        let total = self.filtered_total(
            query,
            "",
            kind,
            favorite_only,
            source_category_id,
            search_scope,
            known_total,
            &ClipboardHistoryFilter::default(),
        )?;
        let page_limit = limit.clamp(1, 500);
        let (mut items, has_more) = if let Some(cursor) = cursor {
            let mut items = self.query_items_after(
                query,
                kind,
                favorite_only,
                source_category_id,
                search_scope,
                cursor,
                page_limit.saturating_add(1),
            )?;
            let has_more = items.len() > page_limit;
            items.truncate(page_limit);
            (items, has_more)
        } else {
            let items = self.query_items(
                query,
                kind,
                favorite_only,
                source_category_id,
                search_scope,
                offset,
                page_limit,
            )?;
            let has_more = offset.saturating_add(items.len()) < total;
            (items, has_more)
        };
        Ok(ClipboardHistoryPage {
            has_more,
            items: std::mem::take(&mut items),
            total,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn query_items(
        &self,
        query: &str,
        kind: Option<ClipboardKind>,
        favorite_only: bool,
        source_category_id: Option<&str>,
        search_scope: ClipboardSearchScope,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<ClipboardItem>, ClipboardHistoryError> {
        self.select_items(
            query,
            "",
            kind,
            favorite_only,
            source_category_id,
            search_scope,
            &ClipboardHistoryFilter::default(),
            offset,
            limit,
            FULL_COLUMNS,
            map_item,
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn query_items_after(
        &self,
        query: &str,
        kind: Option<ClipboardKind>,
        favorite_only: bool,
        source_category_id: Option<&str>,
        search_scope: ClipboardSearchScope,
        cursor: ClipboardPageCursor,
        limit: usize,
    ) -> Result<Vec<ClipboardItem>, ClipboardHistoryError> {
        self.select_items_after(
            query,
            "",
            kind,
            favorite_only,
            source_category_id,
            search_scope,
            &ClipboardHistoryFilter::default(),
            cursor,
            limit,
            FULL_COLUMNS,
            map_item,
        )
    }
}

#[cfg(test)]
mod result_location_tests {
    use super::*;
    use crate::{CaptureOutcome, CaptureSource, TextCapture};
    #[test]
    fn page_containing_item_preserves_actual_order_beyond_first_page_and_missing_is_error() {
        let directory = tempfile::tempdir().expect("owned history directory");
        let mut history =
            ClipboardHistory::open(directory.path().join("history.db")).expect("owned history");
        let mut ids = Vec::new();
        for index in 0..190 {
            let result = history
                .capture(TextCapture {
                    text: format!("fixture-{index}"),
                    native_formats: Vec::new(),
                    source: CaptureSource {
                        window_handle: 0,
                        process_id: 0,
                        process_name: String::new(),
                        process_icon_path: String::new(),
                        window_title: String::new(),
                    },
                    captured_at_unix_ms: index + 1,
                })
                .expect("capture");
            if let CaptureOutcome::Inserted(item) = result {
                ids.push(item.id);
            }
        }
        let target = ids[20];
        history.set_pinned(ids[0], true).expect("pin");
        let ordered = history.recent(500).expect("full ordering");
        let position = ordered
            .iter()
            .position(|item| item.id == target)
            .expect("target");
        assert!(position >= 80);
        let (offset, page) = history.page_containing_item(target, 80).expect("locate");
        assert_eq!(offset, position / 80 * 80);
        assert_eq!(
            page.items,
            ordered[offset..(offset + 80).min(ordered.len())]
        );
        assert_eq!(page.total, 190);
        history.soft_delete(target, 1000).expect("delete");
        assert!(
            matches!(history.page_containing_item(target,80),Err(ClipboardHistoryError::ItemNotFound(id)) if id==target)
        );
        assert!(matches!(
            history.page_containing_item(i64::MAX, 80),
            Err(ClipboardHistoryError::ItemNotFound(_))
        ));
        assert_eq!(history.counts().expect("count").total, 189);
    }
}

#[cfg(test)]
mod summary_seam_tests {
    use super::*;
    use crate::{
        BUILTIN_ALL_CATEGORY_ID, BUILTIN_FAVORITE_CATEGORY_ID, BUILTIN_TEXT_CATEGORY_ID,
        CLIPBOARD_SUMMARY_CHARACTERS, CaptureOutcome, CaptureSource, ClipboardNativeFormat,
        TextCapture,
    };

    fn capture(
        history: &mut ClipboardHistory,
        text: String,
        source: &str,
        time: i64,
        formats: Vec<ClipboardNativeFormat>,
    ) -> ClipboardItem {
        let outcome = history
            .capture(TextCapture {
                text,
                native_formats: formats,
                source: CaptureSource {
                    window_handle: 7,
                    process_id: 8,
                    process_name: source.into(),
                    process_icon_path: String::new(),
                    window_title: "fixture title".into(),
                },
                captured_at_unix_ms: time,
            })
            .expect("capture fixture");
        match outcome {
            CaptureOutcome::Inserted(item) => item,
            other => panic!("expected new row: {other:?}"),
        }
    }

    #[test]
    fn combined_filter_reuses_the_same_predicate_for_count_offset_and_cursor() {
        let directory = tempfile::tempdir().expect("history directory");
        let mut history =
            ClipboardHistory::open(directory.path().join("history.db")).expect("history");
        let older = capture(&mut history, "invoice A".into(), "EXCEL.exe", 20, vec![]);
        let newer = capture(&mut history, "invoice B".into(), "excel.exe", 29, vec![]);
        capture(&mut history, "invoice C".into(), "excel.exe", 30, vec![]);
        capture(&mut history, "invoice D".into(), "excel.exe", 19, vec![]);
        capture(&mut history, "invoice E".into(), "word.exe", 24, vec![]);
        capture(&mut history, "report F".into(), "excel.exe", 25, vec![]);
        let filters = ClipboardHistoryFilter {
            source_process: Some("Excel.exe".into()),
            captured_between_unix_ms: Some((20, 30)),
            ..Default::default()
        };
        let page = |offset, cursor, total| {
            history
                .filtered_summary_page(
                    "invoice",
                    BUILTIN_TEXT_CATEGORY_ID,
                    ClipboardSearchScope::Content,
                    offset,
                    1,
                    cursor,
                    total,
                    &filters,
                )
                .expect("filtered page")
        };
        let first = page(0, None, None);
        assert_eq!(first.total, 2);
        assert_eq!(first.items[0].item.id, newer.id);
        assert!(first.has_more);
        let cursor = ClipboardPageCursor::from(&first.items[0].item);
        let next = page(0, Some(cursor), Some(first.total));
        assert_eq!(next, page(1, None, None));
        assert_eq!(next.items[0].item.id, older.id);
        assert!(!next.has_more);
    }

    #[test]
    fn summary_projects_unicode_scalar_prefix_and_count_without_truncating_full_search() {
        let directory = tempfile::tempdir().expect("history directory");
        let mut history =
            ClipboardHistory::open(directory.path().join("history.db")).expect("history");
        let text = format!("{}needle-tail", "🦀中".repeat(50_000));
        let full = capture(&mut history, text.clone(), "fixture", 1, Vec::new());
        let page = history
            .summary_category_page_with_total(
                "needle-tail",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Content,
                0,
                10,
                None,
            )
            .expect("summary search");
        assert_eq!(page.total, 1);
        assert!(!page.has_more);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].text_character_count, text.chars().count());
        assert_eq!(
            page.items[0].item.text,
            text.chars()
                .take(CLIPBOARD_SUMMARY_CHARACTERS)
                .collect::<String>()
        );
        assert_eq!(
            page.items[0].item.text.chars().count(),
            CLIPBOARD_SUMMARY_CHARACTERS
        );
        println!(
            "synthetic summary UTF-8 body bytes: full={} projected={}",
            text.len(),
            page.items[0].item.text.len()
        );
        assert_eq!(
            history
                .query_category_page_with_total(
                    "needle-tail",
                    BUILTIN_ALL_CATEGORY_ID,
                    ClipboardSearchScope::Content,
                    0,
                    10,
                    None
                )
                .expect("original full page")
                .items,
            vec![full.clone()]
        );
        assert_eq!(
            history
                .search("needle-tail", 10)
                .expect("original full search"),
            vec![full.clone()]
        );
        assert_eq!(history.active_item(full.id).expect("full lookup"), full);

        // The bounded projection and count must include embedded NUL, not SQLite's short prefix.
        let nul_text = format!("{}\0后🦀", "a".repeat(30));
        let nul_item = capture(&mut history, nul_text.clone(), "fixture", 2, Vec::new());
        let short = history
            .summary_category_page_with_total(
                "",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Content,
                0,
                2,
                None,
            )
            .expect("short summary");
        let row = short
            .items
            .iter()
            .find(|row| row.item.id == nul_item.id)
            .expect("NUL row");
        assert_eq!(row.item.text, nul_text);
        assert_eq!(row.text_character_count, 33);
        assert_eq!(
            history.active_item(nul_item.id).expect("full NUL row").text,
            nul_text
        );
    }

    #[test]
    fn summary_cursor_offset_category_scope_and_known_total_match_full_pages() {
        let directory = tempfile::tempdir().expect("history directory");
        let mut history =
            ClipboardHistory::open(directory.path().join("history.db")).expect("history");
        for index in 0..9 {
            let item = capture(
                &mut history,
                format!("item-{index} {}", "🦀".repeat(700)),
                if index % 2 == 0 { "alpha" } else { "beta" },
                index + 1,
                Vec::new(),
            );
            if index % 3 == 0 {
                history.set_favorite(item.id, true).expect("favorite");
            }
            if index == 0 {
                history.set_pinned(item.id, true).expect("pin");
            }
        }
        let custom = history.create_category("alpha-group").expect("category");
        history
            .replace_category_sources(&custom.id, &["alpha".into()])
            .expect("sources");
        for (category, query, scope) in [
            (BUILTIN_ALL_CATEGORY_ID, "", ClipboardSearchScope::Content),
            (
                BUILTIN_TEXT_CATEGORY_ID,
                "item",
                ClipboardSearchScope::Content,
            ),
            (
                BUILTIN_FAVORITE_CATEGORY_ID,
                "",
                ClipboardSearchScope::Content,
            ),
            (custom.id.as_str(), "alpha", ClipboardSearchScope::Extended),
        ] {
            let full = history
                .query_category_page_with_total(query, category, scope, 0, 2, None)
                .expect("full first");
            let summary = history
                .summary_category_page_with_total(query, category, scope, 0, 2, None)
                .expect("summary first");
            assert_eq!(
                (summary.total, summary.has_more),
                (full.total, full.has_more)
            );
            assert_eq!(
                summary
                    .items
                    .iter()
                    .map(|row| row.item.id)
                    .collect::<Vec<_>>(),
                full.items.iter().map(|item| item.id).collect::<Vec<_>>()
            );
            if let Some(last) = full.items.last() {
                let cursor = ClipboardPageCursor::from(last);
                let full_next = history
                    .query_category_page_after(query, category, scope, cursor, 2, Some(full.total))
                    .expect("full cursor");
                let summary_next = history
                    .summary_category_page_after(
                        query,
                        category,
                        scope,
                        cursor,
                        2,
                        Some(full.total),
                    )
                    .expect("summary cursor");
                let offset_next = history
                    .summary_category_page_with_total(
                        query,
                        category,
                        scope,
                        2,
                        2,
                        Some(full.total),
                    )
                    .expect("summary offset");
                assert_eq!(
                    (summary_next.total, summary_next.has_more),
                    (full_next.total, full_next.has_more)
                );
                assert_eq!(summary_next, offset_next);
                assert_eq!(
                    summary_next
                        .items
                        .iter()
                        .map(|row| row.item.id)
                        .collect::<Vec<_>>(),
                    full_next
                        .items
                        .iter()
                        .map(|item| item.id)
                        .collect::<Vec<_>>()
                );
            }
        }
        assert!(matches!(
            history.summary_category_page_with_total(
                "",
                "missing",
                ClipboardSearchScope::Content,
                0,
                2,
                None
            ),
            Err(ClipboardHistoryError::CategoryNotFound(_))
        ));
    }

    #[test]
    fn active_item_and_native_formats_hydrate_exact_live_row_only() {
        let directory = tempfile::tempdir().expect("history directory");
        let mut history =
            ClipboardHistory::open(directory.path().join("history.db")).expect("history");
        let format = ClipboardNativeFormat {
            format_id: 42,
            format_name: "fixture".into(),
            data_path: "owned/fixture".into(),
            size_bytes: 512,
            sort_order: 1,
        };
        let item = capture(
            &mut history,
            format!("{}end", "🦀".repeat(800)),
            "fixture",
            1,
            vec![format.clone()],
        );
        assert_eq!(history.active_item(item.id).expect("full row"), item);
        assert_eq!(
            history
                .active_item_with_native_formats(item.id)
                .expect("atomic full row and formats"),
            (item.clone(), vec![format])
        );
        history.soft_delete(item.id, 100).expect("delete");
        for id in [item.id, i64::MAX] {
            assert!(
                matches!(history.active_item(id), Err(ClipboardHistoryError::ItemNotFound(value)) if value == id)
            );
            assert!(
                matches!(history.active_item_with_native_formats(id), Err(ClipboardHistoryError::ItemNotFound(value)) if value == id)
            );
        }
        // The pre-existing private lookup still returns soft-deleted rows for restoration.
        assert_eq!(
            history.item_by_id(item.id).expect("legacy lookup").id,
            item.id
        );
    }

    #[test]
    fn summary_page_containing_item_locates_later_page_without_full_text() {
        let directory = tempfile::tempdir().expect("history directory");
        let mut history =
            ClipboardHistory::open(directory.path().join("history.db")).expect("history");
        let mut ids = Vec::new();
        for index in 0..11 {
            ids.push(
                capture(
                    &mut history,
                    format!("{}-{index}", "🦀".repeat(1000)),
                    "fixture",
                    index + 1,
                    Vec::new(),
                )
                .id,
            );
        }
        history.set_pinned(ids[0], true).expect("pin");
        let (offset, page) = history
            .summary_page_containing_item(ids[2], 3)
            .expect("locate");
        let (full_offset, full_page) = history
            .page_containing_item(ids[2], 3)
            .expect("full locate");
        assert!(offset >= 3);
        assert_eq!(offset, full_offset);
        assert_eq!(
            (page.total, page.has_more),
            (full_page.total, full_page.has_more)
        );
        assert_eq!(
            page.items.iter().map(|row| row.item.id).collect::<Vec<_>>(),
            full_page
                .items
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>()
        );
        assert!(
            page.items
                .iter()
                .all(|row| row.item.text.chars().count() <= CLIPBOARD_SUMMARY_CHARACTERS)
        );
        history.soft_delete(ids[2], 100).expect("delete");
        assert!(matches!(
            history.summary_page_containing_item(ids[2], 3),
            Err(ClipboardHistoryError::ItemNotFound(_))
        ));
        assert!(matches!(
            history.summary_page_containing_item(i64::MAX, 3),
            Err(ClipboardHistoryError::ItemNotFound(_))
        ));
    }

    #[test]
    fn content_search_matches_copied_file_paths_without_widening_to_metadata() {
        let directory = tempfile::tempdir().expect("history directory");
        let mut history =
            ClipboardHistory::open(directory.path().join("history.db")).expect("history");
        let file_item = match history
            .capture_files(super::super::FilesCapture {
                paths: vec![
                    "D:\\Projects\\QuarterReport_2026.pdf".into(),
                    "D:\\Projects\\预算表.xlsx".into(),
                ],
                native_formats: Vec::new(),
                source: CaptureSource {
                    window_handle: 1,
                    process_id: 2,
                    process_name: "ExplorerUnique.exe".into(),
                    process_icon_path: String::new(),
                    window_title: "ArchiveWindowTitle".into(),
                },
                captured_at_unix_ms: 100,
            })
            .expect("record files")
        {
            CaptureOutcome::Inserted(item) => item,
            other => panic!("expected inserted file row: {other:?}"),
        };

        let by_english = history
            .summary_category_page_with_total(
                "quarterreport",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Content,
                0,
                10,
                None,
            )
            .expect("content file path search");
        assert_eq!(by_english.total, 1);
        assert_eq!(by_english.items[0].item.id, file_item.id);

        let by_cjk = history
            .summary_category_page_with_total(
                "预算表",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Content,
                0,
                10,
                None,
            )
            .expect("content cjk file path search");
        assert_eq!(by_cjk.total, 1);
        assert_eq!(by_cjk.items[0].item.id, file_item.id);

        let by_source_in_content = history
            .summary_category_page_with_total(
                "ExplorerUnique",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Content,
                0,
                10,
                None,
            )
            .expect("content scope must not match process metadata");
        assert_eq!(by_source_in_content.total, 0);

        let by_source_in_extended = history
            .summary_category_page_with_total(
                "ExplorerUnique",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Extended,
                0,
                10,
                None,
            )
            .expect("extended scope matches process metadata");
        assert_eq!(by_source_in_extended.total, 1);
        assert_eq!(by_source_in_extended.items[0].item.id, file_item.id);
        assert!(by_source_in_extended.items[0].search_match.is_none());
    }

    #[test]
    fn summary_search_projects_tail_snippet_and_highlight_ranges() {
        let directory = tempfile::tempdir().expect("history directory");
        let mut history =
            ClipboardHistory::open(directory.path().join("history.db")).expect("history");
        let long_body = format!(
            "{}\n日志片段: 查找TargetToken关键词位于末尾 {}",
            "填充内容".repeat(300),
            "后缀".repeat(200)
        );
        let item = match history
            .capture(super::super::TextCapture {
                text: long_body,
                native_formats: Vec::new(),
                source: CaptureSource {
                    window_handle: 1,
                    process_id: 2,
                    process_name: "EditorApp.exe".into(),
                    process_icon_path: String::new(),
                    window_title: "Notes".into(),
                },
                captured_at_unix_ms: 200,
            })
            .expect("capture long text")
        {
            CaptureOutcome::Inserted(item) => item,
            other => panic!("expected inserted item: {other:?}"),
        };

        let empty_page = history
            .summary_category_page_with_total(
                "",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Content,
                0,
                10,
                None,
            )
            .expect("unfiltered summary");
        assert!(empty_page.items[0].search_match.is_none());

        let matched_page = history
            .summary_category_page_with_total(
                "targettoken",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Content,
                0,
                10,
                None,
            )
            .expect("search summary");
        assert_eq!(matched_page.total, 1);
        assert_eq!(matched_page.items[0].item.id, item.id);
        let snippet = matched_page.items[0]
            .search_match
            .as_ref()
            .expect("search snippet should be projected for tail hit");
        assert!(snippet.snippet.starts_with('…'));
        assert!(snippet.snippet.chars().count() <= crate::SEARCH_SNIPPET_MAX_CHARS);
        assert_eq!(snippet.highlight_ranges.len(), 1);
        assert_eq!(
            &snippet.snippet[snippet.highlight_ranges[0].clone()],
            "TargetToken"
        );

        let metadata_hit = history
            .summary_category_page_with_total(
                "EditorApp",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Extended,
                0,
                10,
                None,
            )
            .expect("metadata extended search");
        assert_eq!(metadata_hit.total, 1);
        assert!(metadata_hit.items[0].search_match.is_none());
    }

    #[test]
    fn orthogonal_kind_link_pasted_filters_reorder_and_manual_favorite_work() {
        let directory = tempfile::tempdir().expect("tempdir");
        let mut history =
            ClipboardHistory::open(directory.path().join("history.db")).expect("open history");
        let source = CaptureSource {
            window_handle: 1,
            process_id: 2,
            process_name: "Browser.exe".into(),
            process_icon_path: String::new(),
            window_title: "Web".into(),
        };
        let plain = match history
            .capture(TextCapture {
                text: "plain note".into(),
                native_formats: Vec::new(),
                source: source.clone(),
                captured_at_unix_ms: 100,
            })
            .expect("capture plain")
        {
            CaptureOutcome::Inserted(i) => i,
            other => panic!("unexpected {other:?}"),
        };
        let link = match history
            .capture(TextCapture {
                text: "check https://example.com/docs".into(),
                native_formats: Vec::new(),
                source: source.clone(),
                captured_at_unix_ms: 200,
            })
            .expect("capture link")
        {
            CaptureOutcome::Inserted(i) => i,
            other => panic!("unexpected {other:?}"),
        };
        let fav = history
            .create_manual_favorite("saved snippet", "quick ref", 300)
            .expect("manual favorite");
        assert!(fav.is_favorite);

        history.mark_used(link.id, 400).expect("mark used");

        let link_filter = ClipboardHistoryFilter {
            links_only: true,
            ..Default::default()
        };
        let link_page = history
            .filtered_summary_page(
                "",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Content,
                0,
                10,
                None,
                None,
                &link_filter,
            )
            .expect("link page");
        assert_eq!(link_page.total, 1);
        assert_eq!(link_page.items[0].item.id, link.id);
        assert_eq!(link_page.items[0].use_count, 1);

        let pasted_filter = ClipboardHistoryFilter {
            pasted_state: Some(true),
            ..Default::default()
        };
        let pasted_page = history
            .filtered_summary_page(
                "",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Content,
                0,
                10,
                None,
                None,
                &pasted_filter,
            )
            .expect("pasted page");
        assert_eq!(pasted_page.total, 1);
        assert_eq!(pasted_page.items[0].item.id, link.id);

        let unpasted_filter = ClipboardHistoryFilter {
            pasted_state: Some(false),
            ..Default::default()
        };
        let unpasted_page = history
            .filtered_summary_page(
                "",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Content,
                0,
                10,
                None,
                None,
                &unpasted_filter,
            )
            .expect("unpasted page");
        assert_eq!(unpasted_page.total, 2);

        // Reorder plain (bottom) to top (link's position) within unpinned partition.
        assert!(history.reorder_item(plain.id, link.id).expect("reorder up"));
        let after = history
            .summary_category_page_with_total(
                "",
                BUILTIN_ALL_CATEGORY_ID,
                ClipboardSearchScope::Content,
                0,
                10,
                None,
            )
            .expect("after reorder");
        let ids: Vec<i64> = after.items.iter().map(|s| s.item.id).collect();
        assert_eq!(ids, vec![plain.id, link.id, fav.id]);

        // Cross-partition reorder (pinned vs unpinned) is rejected.
        history.set_pinned(plain.id, true).expect("pin plain");
        assert!(
            !history
                .reorder_item(plain.id, fav.id)
                .expect("reject cross partition")
        );
    }
}
