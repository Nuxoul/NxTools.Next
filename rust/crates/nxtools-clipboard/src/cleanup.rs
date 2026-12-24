use std::collections::{HashMap, HashSet};
use std::path::Path;

use regex::RegexBuilder;
use rusqlite::{Connection, params};

use super::{ClipboardHistory, ClipboardHistoryError, ClipboardKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupRuleField {
    Kind,
    Time,
    Text,
    Note,
    Source,
    Pastes,
    Tag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupRuleOp {
    Is,
    IsNot,
    Before,
    After,
    Contains,
    NotContains,
    Regex,
    GreaterThan,
    LessThan,
    In,
    NotIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupRuleTimeUnit {
    Hours,
    Days,
    Months,
}

impl CleanupRuleTimeUnit {
    pub const fn millis(self) -> i64 {
        match self {
            Self::Hours => 3_600_000,
            Self::Days => 86_400_000,
            Self::Months => 30 * 86_400_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupRuleCondition {
    pub field: CleanupRuleField,
    pub op: CleanupRuleOp,
    pub value: String,
    pub unit: Option<CleanupRuleTimeUnit>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupRuleSpec {
    pub id: String,
    pub name: String,
    pub match_all: bool,
    pub conditions: Vec<CleanupRuleCondition>,
    pub keep_pinned: bool,
    pub keep_favorites: bool,
    pub keep_tagged: bool,
    pub keep_noted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupPreviewReport {
    pub rule_id: String,
    pub rule_name: String,
    pub total_matched: usize,
    pub eligible_ids: Vec<i64>,
    pub protected_pinned: usize,
    pub protected_favorites: usize,
    pub protected_tagged: usize,
    pub protected_noted: usize,
    pub previewed_at_unix_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidFileItemsPreview {
    pub total_file_items: usize,
    pub invalid_ids: Vec<i64>,
    pub protected_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomCleanupApplyReport {
    pub soft_deleted: usize,
    pub skipped_changed: usize,
    pub deleted_ids: Vec<i64>,
}

struct CandidateRow {
    id: i64,
    kind: String,
    text: String,
    note: String,
    source_process: String,
    captured_at_unix_ms: i64,
    use_count: u64,
    is_pinned: bool,
    is_favorite: bool,
    tag_ids: HashSet<String>,
}

enum CompiledCondition {
    Kind {
        is: bool,
        expected: String,
    },
    Time {
        before: bool,
        cutoff_unix_ms: i64,
    },
    TextContains {
        negate: bool,
        needle_lower: String,
    },
    TextRegex(regex::Regex),
    NoteContains {
        negate: bool,
        needle_lower: String,
    },
    NoteRegex(regex::Regex),
    SourceExact {
        negate: bool,
        stem_lower: String,
    },
    SourceContains {
        negate: bool,
        needle_lower: String,
    },
    Pastes {
        op: CleanupRuleOp,
        threshold: u64,
    },
    Tag {
        negate: bool,
        resolved_tag_ids: HashSet<String>,
    },
}

impl CompiledCondition {
    fn matches(&self, row: &CandidateRow) -> bool {
        match self {
            Self::Kind { is, expected } => {
                let matched = row.kind.eq_ignore_ascii_case(expected);
                if *is { matched } else { !matched }
            }
            Self::Time {
                before,
                cutoff_unix_ms,
            } => {
                if *before {
                    row.captured_at_unix_ms < *cutoff_unix_ms
                } else {
                    row.captured_at_unix_ms >= *cutoff_unix_ms
                }
            }
            Self::TextContains {
                negate,
                needle_lower,
            } => {
                let matched = row.text.to_lowercase().contains(needle_lower);
                if *negate { !matched } else { matched }
            }
            Self::TextRegex(regex) => regex.is_match(&row.text),
            Self::NoteContains {
                negate,
                needle_lower,
            } => {
                let matched = row.note.to_lowercase().contains(needle_lower);
                if *negate { !matched } else { matched }
            }
            Self::NoteRegex(regex) => regex.is_match(&row.note),
            Self::SourceExact { negate, stem_lower } => {
                let matched = normalize_process_stem(&row.source_process) == *stem_lower;
                if *negate { !matched } else { matched }
            }
            Self::SourceContains {
                negate,
                needle_lower,
            } => {
                let matched = row.source_process.to_lowercase().contains(needle_lower);
                if *negate { !matched } else { matched }
            }
            Self::Pastes { op, threshold } => match op {
                CleanupRuleOp::Is => row.use_count == *threshold,
                CleanupRuleOp::GreaterThan => row.use_count > *threshold,
                CleanupRuleOp::LessThan => row.use_count < *threshold,
                _ => false,
            },
            Self::Tag {
                negate,
                resolved_tag_ids,
            } => {
                let has_any = row
                    .tag_ids
                    .iter()
                    .any(|tag_id| resolved_tag_ids.contains(tag_id));
                if *negate { !has_any } else { has_any }
            }
        }
    }
}

fn normalize_process_stem(process_name: &str) -> String {
    let trimmed = process_name.trim().replace('/', "\\");
    let file_name = Path::new(&trimmed)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&trimmed)
        .to_ascii_lowercase();
    file_name
        .strip_suffix(".exe")
        .unwrap_or(&file_name)
        .to_owned()
}

fn compile_conditions(
    connection: &Connection,
    spec: &CleanupRuleSpec,
    now_unix_ms: i64,
) -> Result<Vec<CompiledCondition>, ClipboardHistoryError> {
    if spec.conditions.is_empty() {
        return Err(ClipboardHistoryError::InvalidCleanupRule(
            "清理规则至少需要一条条件".into(),
        ));
    }

    // Preload tag lookup (id + lowercase name) once for strict missing-tag validation.
    let mut tag_by_id: HashMap<String, String> = HashMap::new();
    let mut tag_by_name: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = connection.prepare("SELECT id, name FROM clipboard_tags")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, name) = row?;
            tag_by_name.insert(name.trim().to_lowercase(), id.clone());
            tag_by_id.insert(id.clone(), id);
        }
    }

    let mut compiled = Vec::with_capacity(spec.conditions.len());
    for cond in &spec.conditions {
        let value = cond.value.trim();
        match cond.field {
            CleanupRuleField::Kind => {
                let expected = match value.to_ascii_lowercase().as_str() {
                    "text" => "text",
                    "image" => "image",
                    "files" | "file" => "files",
                    _ => {
                        return Err(ClipboardHistoryError::InvalidCleanupRule(format!(
                            "不支持的内容类型：{value}"
                        )));
                    }
                };
                let is = match cond.op {
                    CleanupRuleOp::Is => true,
                    CleanupRuleOp::IsNot => false,
                    _ => {
                        return Err(ClipboardHistoryError::InvalidCleanupRule(
                            "内容类型条件仅支持「等于 / 不等于」".into(),
                        ));
                    }
                };
                compiled.push(CompiledCondition::Kind {
                    is,
                    expected: expected.to_owned(),
                });
            }
            CleanupRuleField::Time => {
                let amount = value
                    .parse::<u64>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or_else(|| {
                        ClipboardHistoryError::InvalidCleanupRule("时间条件数值必须为正整数".into())
                    })?;
                let unit = cond.unit.unwrap_or(CleanupRuleTimeUnit::Days);
                let span_ms = (amount as i64).saturating_mul(unit.millis());
                let cutoff_unix_ms = now_unix_ms.saturating_sub(span_ms);
                let before = match cond.op {
                    CleanupRuleOp::Before => true,
                    CleanupRuleOp::After => false,
                    _ => {
                        return Err(ClipboardHistoryError::InvalidCleanupRule(
                            "时间条件仅支持「早于 / 晚于」".into(),
                        ));
                    }
                };
                compiled.push(CompiledCondition::Time {
                    before,
                    cutoff_unix_ms,
                });
            }
            CleanupRuleField::Text => {
                if value.is_empty() {
                    return Err(ClipboardHistoryError::InvalidCleanupRule(
                        "正文条件值不能为空".into(),
                    ));
                }
                match cond.op {
                    CleanupRuleOp::Contains => compiled.push(CompiledCondition::TextContains {
                        negate: false,
                        needle_lower: value.to_lowercase(),
                    }),
                    CleanupRuleOp::NotContains => compiled.push(CompiledCondition::TextContains {
                        negate: true,
                        needle_lower: value.to_lowercase(),
                    }),
                    CleanupRuleOp::Regex => {
                        let regex = RegexBuilder::new(value)
                            .case_insensitive(true)
                            .size_limit(1 << 20)
                            .build()
                            .map_err(|err| {
                                ClipboardHistoryError::InvalidCleanupRule(format!(
                                    "正文正则表达式无效：{err}"
                                ))
                            })?;
                        compiled.push(CompiledCondition::TextRegex(regex));
                    }
                    _ => {
                        return Err(ClipboardHistoryError::InvalidCleanupRule(
                            "正文条件仅支持「包含 / 不包含 / 匹配正则」".into(),
                        ));
                    }
                }
            }
            CleanupRuleField::Note => {
                if value.is_empty() {
                    return Err(ClipboardHistoryError::InvalidCleanupRule(
                        "备注条件值不能为空".into(),
                    ));
                }
                match cond.op {
                    CleanupRuleOp::Contains => compiled.push(CompiledCondition::NoteContains {
                        negate: false,
                        needle_lower: value.to_lowercase(),
                    }),
                    CleanupRuleOp::NotContains => compiled.push(CompiledCondition::NoteContains {
                        negate: true,
                        needle_lower: value.to_lowercase(),
                    }),
                    CleanupRuleOp::Regex => {
                        let regex = RegexBuilder::new(value)
                            .case_insensitive(true)
                            .size_limit(1 << 20)
                            .build()
                            .map_err(|err| {
                                ClipboardHistoryError::InvalidCleanupRule(format!(
                                    "备注正则表达式无效：{err}"
                                ))
                            })?;
                        compiled.push(CompiledCondition::NoteRegex(regex));
                    }
                    _ => {
                        return Err(ClipboardHistoryError::InvalidCleanupRule(
                            "备注条件仅支持「包含 / 不包含 / 匹配正则」".into(),
                        ));
                    }
                }
            }
            CleanupRuleField::Source => {
                if value.is_empty() {
                    return Err(ClipboardHistoryError::InvalidCleanupRule(
                        "来源应用条件值不能为空".into(),
                    ));
                }
                match cond.op {
                    CleanupRuleOp::Is => compiled.push(CompiledCondition::SourceExact {
                        negate: false,
                        stem_lower: normalize_process_stem(value),
                    }),
                    CleanupRuleOp::IsNot => compiled.push(CompiledCondition::SourceExact {
                        negate: true,
                        stem_lower: normalize_process_stem(value),
                    }),
                    CleanupRuleOp::Contains => compiled.push(CompiledCondition::SourceContains {
                        negate: false,
                        needle_lower: value.to_lowercase(),
                    }),
                    CleanupRuleOp::NotContains => {
                        compiled.push(CompiledCondition::SourceContains {
                            negate: true,
                            needle_lower: value.to_lowercase(),
                        })
                    }
                    _ => {
                        return Err(ClipboardHistoryError::InvalidCleanupRule(
                            "来源应用条件仅支持「等于 / 不等于 / 包含 / 不包含」".into(),
                        ));
                    }
                }
            }
            CleanupRuleField::Pastes => {
                let threshold = value.parse::<u64>().map_err(|_| {
                    ClipboardHistoryError::InvalidCleanupRule("粘贴次数必须为非负整数".into())
                })?;
                if !matches!(
                    cond.op,
                    CleanupRuleOp::Is | CleanupRuleOp::GreaterThan | CleanupRuleOp::LessThan
                ) {
                    return Err(ClipboardHistoryError::InvalidCleanupRule(
                        "粘贴次数条件仅支持「等于 / 大于 / 小于」".into(),
                    ));
                }
                compiled.push(CompiledCondition::Pastes {
                    op: cond.op,
                    threshold,
                });
            }
            CleanupRuleField::Tag => {
                let negate = match cond.op {
                    CleanupRuleOp::In => false,
                    CleanupRuleOp::NotIn => true,
                    _ => {
                        return Err(ClipboardHistoryError::InvalidCleanupRule(
                            "标签条件仅支持「包含任一标签 / 不包含标签」".into(),
                        ));
                    }
                };
                let mut resolved_tag_ids = HashSet::new();
                for token in value.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                    if let Some(id) = tag_by_id
                        .get(token)
                        .or_else(|| tag_by_name.get(&token.to_lowercase()))
                    {
                        resolved_tag_ids.insert(id.clone());
                    } else {
                        // Strict safety: never let an unresolved tag silently turn NotIn into "match all".
                        return Err(ClipboardHistoryError::InvalidCleanupRule(format!(
                            "标签「{token}」不存在，无法安全执行清理规则"
                        )));
                    }
                }
                if resolved_tag_ids.is_empty() {
                    return Err(ClipboardHistoryError::InvalidCleanupRule(
                        "标签条件至少需要指定一个标签".into(),
                    ));
                }
                compiled.push(CompiledCondition::Tag {
                    negate,
                    resolved_tag_ids,
                });
            }
        }
    }
    Ok(compiled)
}

fn evaluate_cleanup_rule(
    connection: &Connection,
    spec: &CleanupRuleSpec,
    now_unix_ms: i64,
) -> Result<CleanupPreviewReport, ClipboardHistoryError> {
    let compiled = compile_conditions(connection, spec, now_unix_ms)?;

    let mut tags_by_item: HashMap<i64, HashSet<String>> = HashMap::new();
    {
        let mut stmt = connection.prepare("SELECT item_id, tag_id FROM clipboard_item_tags")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (item_id, tag_id) = row?;
            tags_by_item.entry(item_id).or_default().insert(tag_id);
        }
    }

    let mut stmt = connection.prepare(
        "SELECT id, content_type, text, note, source_process_name,
                captured_at_unix_ms, use_count, is_pinned, is_favorite
         FROM clipboard_items
         WHERE deleted_at_unix_ms = 0
         ORDER BY id",
    )?;
    let rows = stmt.query_map([], |row| {
        let id = row.get::<_, i64>(0)?;
        Ok(CandidateRow {
            id,
            kind: row.get(1)?,
            text: row.get(2)?,
            note: row.get(3)?,
            source_process: row.get(4)?,
            captured_at_unix_ms: row.get(5)?,
            use_count: row.get::<_, i64>(6)?.max(0) as u64,
            is_pinned: row.get::<_, i64>(7)? != 0,
            is_favorite: row.get::<_, i64>(8)? != 0,
            tag_ids: tags_by_item.remove(&id).unwrap_or_default(),
        })
    })?;

    let mut total_matched = 0usize;
    let mut eligible_ids = Vec::new();
    let mut protected_pinned = 0usize;
    let mut protected_favorites = 0usize;
    let mut protected_tagged = 0usize;
    let mut protected_noted = 0usize;

    for row in rows {
        let row = row?;
        let matched = if spec.match_all {
            compiled.iter().all(|cond| cond.matches(&row))
        } else {
            compiled.iter().any(|cond| cond.matches(&row))
        };
        if !matched {
            continue;
        }
        total_matched += 1;
        let mut protected = false;
        if spec.keep_pinned && row.is_pinned {
            protected_pinned += 1;
            protected = true;
        }
        if spec.keep_favorites && row.is_favorite {
            protected_favorites += 1;
            protected = true;
        }
        if spec.keep_tagged && !row.tag_ids.is_empty() {
            protected_tagged += 1;
            protected = true;
        }
        if spec.keep_noted && !row.note.trim().is_empty() {
            protected_noted += 1;
            protected = true;
        }
        if !protected {
            eligible_ids.push(row.id);
        }
    }

    Ok(CleanupPreviewReport {
        rule_id: spec.id.clone(),
        rule_name: spec.name.clone(),
        total_matched,
        eligible_ids,
        protected_pinned,
        protected_favorites,
        protected_tagged,
        protected_noted,
        previewed_at_unix_ms: now_unix_ms,
    })
}

fn evaluate_invalid_file_items(
    connection: &Connection,
    keep_pinned: bool,
    keep_favorites: bool,
) -> Result<InvalidFileItemsPreview, ClipboardHistoryError> {
    let mut stmt = connection.prepare(
        "SELECT id, file_paths_json, is_pinned, is_favorite
         FROM clipboard_items
         WHERE deleted_at_unix_ms = 0 AND content_type = ?1
         ORDER BY id",
    )?;
    let rows = stmt.query_map([ClipboardKind::Files.as_str()], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)? != 0,
            row.get::<_, i64>(3)? != 0,
        ))
    })?;

    let mut total_file_items = 0usize;
    let mut invalid_ids = Vec::new();
    let mut protected_count = 0usize;
    for row in rows {
        let (id, file_paths_json, is_pinned, is_favorite) = row?;
        total_file_items += 1;
        let paths: Vec<String> = serde_json::from_str(&file_paths_json).unwrap_or_default();
        let any_exists = paths
            .iter()
            .any(|path| !path.trim().is_empty() && Path::new(path).exists());
        if any_exists {
            continue;
        }
        if (keep_pinned && is_pinned) || (keep_favorites && is_favorite) {
            protected_count += 1;
            continue;
        }
        invalid_ids.push(id);
    }

    Ok(InvalidFileItemsPreview {
        total_file_items,
        invalid_ids,
        protected_count,
    })
}

impl ClipboardHistory {
    pub fn preview_cleanup_rule(
        &self,
        spec: &CleanupRuleSpec,
        now_unix_ms: i64,
    ) -> Result<CleanupPreviewReport, ClipboardHistoryError> {
        evaluate_cleanup_rule(&self.connection, spec, now_unix_ms)
    }

    /// Re-validates the rule and protection flags inside a write transaction against the
    /// previewed candidate IDs so items pinned, favorited, tagged, noted, or edited after
    /// preview are never deleted.
    pub fn apply_cleanup_rule(
        &mut self,
        spec: &CleanupRuleSpec,
        expected_ids: &[i64],
        now_unix_ms: i64,
    ) -> Result<CustomCleanupApplyReport, ClipboardHistoryError> {
        if expected_ids.is_empty() {
            return Ok(CustomCleanupApplyReport {
                soft_deleted: 0,
                skipped_changed: 0,
                deleted_ids: Vec::new(),
            });
        }
        let expected: HashSet<i64> = expected_ids.iter().copied().collect();
        let transaction = self.connection.transaction()?;
        let live_preview = evaluate_cleanup_rule(&transaction, spec, now_unix_ms)?;
        let eligible_live: HashSet<i64> = live_preview.eligible_ids.into_iter().collect();

        let mut soft_deleted = 0usize;
        let mut skipped_changed = 0usize;
        let mut deleted_ids = Vec::new();
        let mut statement = transaction.prepare(
            "UPDATE clipboard_items
             SET deleted_at_unix_ms = ?1
             WHERE id = ?2 AND deleted_at_unix_ms = 0",
        )?;
        for id in expected {
            if !eligible_live.contains(&id) {
                skipped_changed += 1;
                continue;
            }
            if statement.execute(params![now_unix_ms, id])? > 0 {
                soft_deleted += 1;
                deleted_ids.push(id);
            } else {
                skipped_changed += 1;
            }
        }
        drop(statement);
        transaction.commit()?;
        Ok(CustomCleanupApplyReport {
            soft_deleted,
            skipped_changed,
            deleted_ids,
        })
    }

    pub fn preview_invalid_file_items(
        &self,
        keep_pinned: bool,
        keep_favorites: bool,
    ) -> Result<InvalidFileItemsPreview, ClipboardHistoryError> {
        evaluate_invalid_file_items(&self.connection, keep_pinned, keep_favorites)
    }

    pub fn cleanup_invalid_file_items(
        &mut self,
        expected_ids: &[i64],
        keep_pinned: bool,
        keep_favorites: bool,
        now_unix_ms: i64,
    ) -> Result<CustomCleanupApplyReport, ClipboardHistoryError> {
        if expected_ids.is_empty() {
            return Ok(CustomCleanupApplyReport {
                soft_deleted: 0,
                skipped_changed: 0,
                deleted_ids: Vec::new(),
            });
        }
        let expected: HashSet<i64> = expected_ids.iter().copied().collect();
        let transaction = self.connection.transaction()?;
        let live = evaluate_invalid_file_items(&transaction, keep_pinned, keep_favorites)?;
        let live_invalid: HashSet<i64> = live.invalid_ids.into_iter().collect();

        let mut soft_deleted = 0usize;
        let mut skipped_changed = 0usize;
        let mut deleted_ids = Vec::new();
        let mut statement = transaction.prepare(
            "UPDATE clipboard_items
             SET deleted_at_unix_ms = ?1
             WHERE id = ?2 AND deleted_at_unix_ms = 0",
        )?;
        for id in expected {
            if !live_invalid.contains(&id) {
                skipped_changed += 1;
                continue;
            }
            if statement.execute(params![now_unix_ms, id])? > 0 {
                soft_deleted += 1;
                deleted_ids.push(id);
            } else {
                skipped_changed += 1;
            }
        }
        drop(statement);
        transaction.commit()?;
        Ok(CustomCleanupApplyReport {
            soft_deleted,
            skipped_changed,
            deleted_ids,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CaptureOutcome, CaptureSource, FilesCapture, TextCapture};
    use tempfile::tempdir;

    fn test_source(process_name: &str) -> CaptureSource {
        CaptureSource {
            window_handle: 1,
            process_id: 42,
            process_name: process_name.into(),
            process_icon_path: String::new(),
            window_title: "Window".into(),
        }
    }

    #[test]
    fn cleanup_rule_preview_apply_revalidates_protections_and_rejects_missing_tag() {
        let dir = tempdir().expect("tempdir");
        let mut history = ClipboardHistory::open(dir.path().join("clip.db")).expect("open");
        let now = 100 * 86_400_000i64;
        let old = now - 40 * 86_400_000i64;
        let recent = now - 2 * 86_400_000i64;

        let CaptureOutcome::Inserted(old_plain) = history
            .capture(TextCapture {
                text: "secret-token-123".into(),
                native_formats: vec![],
                source: test_source("notepad.exe"),
                captured_at_unix_ms: old,
            })
            .expect("insert old plain")
        else {
            panic!("expected insert");
        };
        let CaptureOutcome::Inserted(old_pinned) = history
            .capture(TextCapture {
                text: "secret-token-456".into(),
                native_formats: vec![],
                source: test_source("notepad.exe"),
                captured_at_unix_ms: old + 1,
            })
            .expect("insert old pinned")
        else {
            panic!("expected insert");
        };
        history.set_pinned(old_pinned.id, true).expect("pin");

        let CaptureOutcome::Inserted(old_noted) = history
            .capture(TextCapture {
                text: "secret-token-789".into(),
                native_formats: vec![],
                source: test_source("notepad.exe"),
                captured_at_unix_ms: old + 2,
            })
            .expect("insert old noted")
        else {
            panic!("expected insert");
        };
        history
            .set_item_note(old_noted.id, "keep this note")
            .expect("note");

        let CaptureOutcome::Inserted(recent_item) = history
            .capture(TextCapture {
                text: "secret-token-recent".into(),
                native_formats: vec![],
                source: test_source("notepad.exe"),
                captured_at_unix_ms: recent,
            })
            .expect("insert recent")
        else {
            panic!("expected insert");
        };

        let rule = CleanupRuleSpec {
            id: "r1".into(),
            name: "old secrets".into(),
            match_all: true,
            conditions: vec![
                CleanupRuleCondition {
                    field: CleanupRuleField::Time,
                    op: CleanupRuleOp::Before,
                    value: "30".into(),
                    unit: Some(CleanupRuleTimeUnit::Days),
                },
                CleanupRuleCondition {
                    field: CleanupRuleField::Text,
                    op: CleanupRuleOp::Regex,
                    value: r"secret-token-\d+".into(),
                    unit: None,
                },
            ],
            keep_pinned: true,
            keep_favorites: true,
            keep_tagged: true,
            keep_noted: true,
        };

        let preview = history.preview_cleanup_rule(&rule, now).expect("preview");
        assert_eq!(preview.total_matched, 3);
        assert_eq!(preview.eligible_ids, vec![old_plain.id]);
        assert_eq!(preview.protected_pinned, 1);
        assert_eq!(preview.protected_noted, 1);

        // Pinning old_plain AFTER preview must prevent deletion on apply.
        history
            .set_pinned(old_plain.id, true)
            .expect("pin after preview");
        let skipped = history
            .apply_cleanup_rule(&rule, &preview.eligible_ids, now)
            .expect("apply");
        assert_eq!(skipped.soft_deleted, 0);
        assert_eq!(skipped.skipped_changed, 1);

        // Unpinning allows apply to soft-delete it cleanly.
        history.set_pinned(old_plain.id, false).expect("unpin");
        let applied = history
            .apply_cleanup_rule(&rule, &preview.eligible_ids, now)
            .expect("apply");
        assert_eq!(applied.soft_deleted, 1);
        assert_eq!(applied.skipped_changed, 0);
        assert!(history.active_item(recent_item.id).is_ok());

        // Missing tag must fail closed rather than matching all history on NotIn.
        let bad_tag_rule = CleanupRuleSpec {
            id: "bad-tag".into(),
            name: "bad".into(),
            match_all: true,
            conditions: vec![CleanupRuleCondition {
                field: CleanupRuleField::Tag,
                op: CleanupRuleOp::NotIn,
                value: "NonExistentTag".into(),
                unit: None,
            }],
            keep_pinned: true,
            keep_favorites: true,
            keep_tagged: false,
            keep_noted: false,
        };
        assert!(history.preview_cleanup_rule(&bad_tag_rule, now).is_err());
    }

    #[test]
    fn invalid_file_item_cleanup_detects_missing_paths_and_respects_protections() {
        let dir = tempdir().expect("tempdir");
        let existing_file = dir.path().join("present.txt");
        std::fs::write(&existing_file, "ok").expect("write existing");
        let missing_file = dir.path().join("gone.txt");

        let mut history = ClipboardHistory::open(dir.path().join("clip.db")).expect("open");
        let CaptureOutcome::Inserted(valid_item) = history
            .capture_files(FilesCapture {
                paths: vec![existing_file.to_string_lossy().into_owned()],
                native_formats: vec![],
                source: test_source("explorer.exe"),
                captured_at_unix_ms: 1000,
            })
            .expect("insert valid")
        else {
            panic!("expected insert");
        };
        let CaptureOutcome::Inserted(invalid_item) = history
            .capture_files(FilesCapture {
                paths: vec![missing_file.to_string_lossy().into_owned()],
                native_formats: vec![],
                source: test_source("explorer.exe"),
                captured_at_unix_ms: 2000,
            })
            .expect("insert invalid")
        else {
            panic!("expected insert");
        };
        let CaptureOutcome::Inserted(invalid_fav) = history
            .capture_files(FilesCapture {
                paths: vec![
                    dir.path()
                        .join("gone-fav.txt")
                        .to_string_lossy()
                        .into_owned(),
                ],
                native_formats: vec![],
                source: test_source("explorer.exe"),
                captured_at_unix_ms: 3000,
            })
            .expect("insert invalid fav")
        else {
            panic!("expected insert");
        };
        history.set_favorite(invalid_fav.id, true).expect("fav");

        let preview = history
            .preview_invalid_file_items(true, true)
            .expect("preview invalid files");
        assert_eq!(preview.total_file_items, 3);
        assert_eq!(preview.invalid_ids, vec![invalid_item.id]);
        assert_eq!(preview.protected_count, 1);

        let report = history
            .cleanup_invalid_file_items(&preview.invalid_ids, true, true, 9000)
            .expect("cleanup invalid files");
        assert_eq!(report.soft_deleted, 1);
        assert!(history.active_item(valid_item.id).is_ok());
        assert!(history.active_item(invalid_fav.id).is_ok());
        assert!(history.active_item(invalid_item.id).is_err());
    }
}
