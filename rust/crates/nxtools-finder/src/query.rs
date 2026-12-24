use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone};

use crate::pinyin::PinyinTerm;

#[derive(Debug, Clone, PartialEq, Eq)]
enum SizeConstraint {
    Range {
        min_inclusive: Option<u64>,
        max_inclusive: Option<u64>,
    },
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DateModifiedConstraint {
    Today,
    Yesterday,
    LastDays(u32),
    Range {
        min_inclusive: Option<NaiveDate>,
        max_inclusive: Option<NaiveDate>,
    },
    After(NaiveDate),
    Before(NaiveDate),
    Invalid,
}

/// Inclusive UTC milliseconds admitted by every date filter of one query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ModifiedBounds {
    min: i64,
    max: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MatchKind {
    Fuzzy,
    Exact,
    ExactWord,
    Prefix,
    Suffix,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct QueryTerm {
    text: String,
    kind: MatchKind,
    excluded: bool,
    case_sensitive: bool,
    pinyin: Option<PinyinTerm>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileQuery {
    alternatives: Vec<Vec<QueryTerm>>,
    required_name_masks: Vec<u64>,
    drive: Option<char>,
    path_pattern: Option<String>,
    directory_scope: Option<String>,
    parent_terms: Vec<QueryTerm>,
    extension_groups: Vec<Vec<String>>,
    size_constraints: Vec<SizeConstraint>,
    modified_bounds: Option<ModifiedBounds>,
    bypass_exclusions: bool,
}

impl FileQuery {
    pub fn parse(query: &str) -> Self {
        Self::parse_with_clock(query, Local::now)
    }

    /// Date filters resolve to instants once per query: rows compare integers against the same
    /// local day, and a query without date filters never reads the clock.
    fn parse_with_clock(query: &str, now: impl FnOnce() -> DateTime<Local>) -> Self {
        let trimmed = query.trim();
        let (bypass_exclusions, trimmed) = trimmed
            .strip_prefix('*')
            .map_or((false, trimmed), |query| (true, query.trim_start()));
        if trimmed.contains(['\\', '/']) && !trimmed.contains("::") {
            let normalized_path = normalize_path(trimmed);
            let drive = normalized_path.get(..2).and_then(parse_drive_selector);
            let directory_scope = normalized_path
                .ends_with('\\')
                .then(|| normalized_path.trim_end_matches('\\').to_owned());
            return Self {
                alternatives: Vec::new(),
                required_name_masks: Vec::new(),
                drive,
                path_pattern: directory_scope.is_none().then_some(normalized_path),
                directory_scope,
                parent_terms: Vec::new(),
                extension_groups: Vec::new(),
                size_constraints: Vec::new(),
                modified_bounds: None,
                bypass_exclusions,
            };
        }
        let mut parts = tokenize_query(trimmed).into_iter().peekable();
        let drive = parts
            .peek()
            .and_then(|part| parse_drive_selector(&part.text))
            .inspect(|_| {
                parts.next();
            });
        let mut alternatives = vec![Vec::new()];
        let mut parent_terms = Vec::new();
        let mut extension_groups = Vec::new();
        let mut size_constraints = Vec::new();
        let mut date_constraints = Vec::new();
        for token in parts {
            let raw = token.text.as_str();
            if raw == "|" && !token.double_quoted && !token.word_boundary_exact {
                if alternatives.last().is_some_and(|terms| !terms.is_empty()) {
                    alternatives.push(Vec::new());
                }
            } else if let Some(filters) = raw.strip_prefix("::") {
                parent_terms.extend(
                    filters
                        .split(',')
                        .map(|filter| filter.trim_start_matches(':'))
                        .filter_map(|filter| {
                            parse_term(filter, token.double_quoted, token.word_boundary_exact)
                        }),
                );
            } else if !token.double_quoted
                && !token.word_boundary_exact
                && let Some(ext_spec) = strip_prefix_ascii_ci(raw, "ext:")
            {
                extension_groups.push(parse_extension_group(ext_spec));
            } else if !token.double_quoted
                && !token.word_boundary_exact
                && let Some(size_spec) = strip_prefix_ascii_ci(raw, "size:")
            {
                size_constraints.push(parse_size_constraint(size_spec));
            } else if !token.double_quoted
                && !token.word_boundary_exact
                && let Some(dm_spec) = strip_prefix_ascii_ci(raw, "dm:")
            {
                date_constraints.push(parse_date_constraint(dm_spec));
            } else if let Some(term) =
                parse_term(raw, token.double_quoted, token.word_boundary_exact)
            {
                alternatives
                    .last_mut()
                    .expect("initial query branch")
                    .push(term);
            }
        }
        alternatives.retain(|terms| !terms.is_empty());
        let required_name_masks = alternatives
            .iter()
            .map(|terms| {
                terms
                    .iter()
                    .filter(|term| !term.excluded)
                    .fold(0, |mask, term| mask | search_char_mask(&term.text))
            })
            .collect();
        let modified_bounds = (!date_constraints.is_empty())
            .then(|| ModifiedBounds::resolve(&date_constraints, now()));
        Self {
            alternatives,
            required_name_masks,
            drive,
            path_pattern: None,
            directory_scope: None,
            parent_terms,
            extension_groups,
            size_constraints,
            modified_bounds,
            bypass_exclusions,
        }
    }

    /// Bounded no-result fallback; callers must finish ordinary matching first.
    /// Parsed drive/path/parent/excluded and explicit matching terms are never rewritten.
    pub fn homophone_variants(&self) -> Vec<Self> {
        if self.path_pattern.is_some() || self.directory_scope.is_some() {
            return Vec::new();
        }
        let mut variants = vec![self.clone()];
        let mut changed = false;
        for (branch, terms) in self.alternatives.iter().enumerate() {
            for (index, term) in terms.iter().enumerate() {
                if term.excluded || term.kind != MatchKind::Fuzzy || term.case_sensitive {
                    continue;
                }
                let spellings = crate::pinyin::homophone_spellings(&term.text);
                if spellings.is_empty() {
                    continue;
                }
                changed = true;
                let mut next = Vec::new();
                for variant in &variants {
                    for spelling in &spellings {
                        let mut variant = variant.clone();
                        let replacement = &mut variant.alternatives[branch][index];
                        replacement.text = spelling.clone();
                        replacement.pinyin = PinyinTerm::new(spelling);
                        next.push(variant);
                        if next.len() == 8 {
                            break;
                        }
                    }
                    if next.len() == 8 {
                        break;
                    }
                }
                variants = next;
            }
        }
        if !changed {
            return Vec::new();
        }
        for variant in &mut variants {
            variant.required_name_masks = variant
                .alternatives
                .iter()
                .map(|terms| {
                    terms
                        .iter()
                        .filter(|term| !term.excluded)
                        .fold(0, |mask, term| mask | search_char_mask(&term.text))
                })
                .collect();
        }
        variants
    }

    pub fn homophone_match_ranges(&self, name: &str) -> Vec<std::ops::Range<usize>> {
        self.homophone_variants()
            .into_iter()
            .find(|variant| variant.score_name(name).is_some())
            .map_or_else(Vec::new, |variant| variant.match_ranges(name))
    }

    pub fn bypasses_exclusions(&self) -> bool {
        self.bypass_exclusions
    }

    pub fn has_structured_filters(&self) -> bool {
        !self.extension_groups.is_empty()
            || !self.size_constraints.is_empty()
            || self.modified_bounds.is_some()
    }

    pub fn requires_file_metadata(&self) -> bool {
        !self.size_constraints.is_empty() || self.modified_bounds.is_some()
    }

    pub fn can_match_application_target(&self, target: &str) -> bool {
        !self.requires_file_metadata() && self.matches_extension(target)
    }

    fn matches_extension(&self, name: &str) -> bool {
        self.extension_groups.is_empty()
            || file_extension(name).is_some_and(|candidate| {
                self.extension_groups.iter().all(|group| {
                    group
                        .iter()
                        .any(|allowed| allowed.eq_ignore_ascii_case(candidate))
                })
            })
    }

    pub fn matches_metadata(
        &self,
        name: &str,
        is_directory: bool,
        size_bytes: Option<u64>,
        modified_at_unix_ms: Option<i64>,
    ) -> bool {
        if let Some(bounds) = self.modified_bounds
            && modified_at_unix_ms.is_none_or(|unix_ms| !bounds.contains(unix_ms))
        {
            return false;
        }
        if !self.size_constraints.is_empty() {
            if is_directory {
                return false;
            }
            let Some(bytes) = size_bytes else {
                return false;
            };
            if !self
                .size_constraints
                .iter()
                .all(|constraint| constraint.matches(bytes))
            {
                return false;
            }
        }
        self.extension_groups.is_empty() || (!is_directory && self.matches_extension(name))
    }

    pub fn is_name_only(&self) -> bool {
        self.drive.is_none()
            && self.path_pattern.is_none()
            && self.directory_scope.is_none()
            && self.parent_terms.is_empty()
            && !self.has_structured_filters()
    }

    pub fn name_mask_may_match(&self, candidate_mask: u64) -> bool {
        self.required_name_masks.is_empty()
            || self
                .alternatives
                .iter()
                .zip(&self.required_name_masks)
                .any(|(terms, required)| {
                    candidate_mask & required == *required
                        || (candidate_mask & (1_u64 << 63) != 0
                            && terms.iter().any(|term| term.pinyin.is_some()))
                })
    }

    /// A necessary contiguous ASCII requirement, never a fuzzy/compound shortcut.
    pub fn required_ascii_substring(&self) -> Option<&str> {
        if !self.is_name_only() || self.alternatives.len() != 1 {
            return None;
        }
        let terms = &self.alternatives[0];
        if terms.len() != 1 {
            return None;
        }
        let term = &terms[0];
        (!term.excluded
            && term.kind != MatchKind::Fuzzy
            && term.text.is_ascii()
            // An unclosed exact quote can absorb OR/compound syntax as literal
            // text. Keep that grammar, but do not accelerate complex-looking input.
            && !term.text.contains(['|', '!'])
            && !term.text.chars().any(char::is_whitespace)
            && term.text.len() >= 3
            && term.text.len() <= 256)
            .then_some(term.text.as_str())
    }

    /// Same grammar/rank with a catalog-owned lowercase name (no per-query fold).
    pub(crate) fn score_prepared(&self, name: &str, folded: &str, path: &str) -> Option<i64> {
        if !self.is_name_only() {
            return self.score_literal(name, path);
        }
        self.alternatives
            .iter()
            .filter_map(|terms| {
                let mut score = 0;
                for term in terms {
                    let matched = if term.case_sensitive {
                        score_term(term.kind, &term.text, name)
                    } else if term.text.is_ascii() && name.is_ascii() {
                        score_ascii_case_insensitive(term.kind, &term.text, name)
                    } else {
                        score_term(term.kind, &term.text, folded)
                    };
                    if term.excluded {
                        if matched.is_some() {
                            return None;
                        }
                    } else {
                        score += matched?;
                    }
                }
                Some(score)
            })
            .max()
    }

    pub fn score_name(&self, name: &str) -> Option<i64> {
        if !self.is_name_only() {
            return None;
        }
        self.alternatives
            .iter()
            .filter_map(|terms| score_terms(terms, name, true))
            .max()
    }

    pub fn score(&self, name: &str, path: &str) -> Option<i64> {
        self.score_internal(name, path, true)
    }

    pub(crate) fn score_literal(&self, name: &str, path: &str) -> Option<i64> {
        self.score_internal(name, path, false)
    }

    fn score_internal(&self, name: &str, path: &str, allow_pinyin: bool) -> Option<i64> {
        if self.drive.is_some_and(|drive| {
            path.as_bytes()
                .first()
                .is_none_or(|candidate| !candidate.eq_ignore_ascii_case(&(drive as u8)))
                || path.as_bytes().get(1) != Some(&b':')
        }) {
            return None;
        }
        if let Some(pattern) = self.path_pattern.as_deref() {
            let path = normalize_path(path);
            return path.find(pattern).map(|offset| 4_000 - offset as i64);
        }
        if let Some(directory) = self.directory_scope.as_deref() {
            let path = normalize_path(path);
            return path
                .rsplit_once('\\')
                .is_some_and(|(parent, _)| parent == directory)
                .then_some(4_000);
        }
        if !self.parent_terms.is_empty() {
            score_terms(&self.parent_terms, path, false)?;
        }
        if self.alternatives.is_empty() {
            return self.has_structured_filters().then_some(4_000);
        }
        self.alternatives
            .iter()
            .filter_map(|terms| score_terms(terms, name, allow_pinyin))
            .max()
    }

    /// UTF-8 ranges use the same positive terms and pinyin admission as scoring.
    /// Literal highlighting retains the existing contiguous-before-subsequence policy.
    pub fn match_ranges(&self, name: &str) -> Vec<std::ops::Range<usize>> {
        let mut ranges = self
            .alternatives
            .iter()
            .flatten()
            .filter(|term| !term.excluded)
            .flat_map(|term| {
                let literal = literal_match_ranges(name, &term.text);
                if literal.is_empty() {
                    term.pinyin
                        .as_ref()
                        .and_then(|term| term.find(name))
                        .into_iter()
                        .collect()
                } else {
                    literal
                }
            })
            .collect::<Vec<_>>();
        ranges.sort_by_key(|range| (range.start, range.end));
        let mut merged: Vec<std::ops::Range<usize>> = Vec::with_capacity(ranges.len());
        for range in ranges {
            if let Some(previous) = merged.last_mut()
                && range.start <= previous.end
            {
                previous.end = previous.end.max(range.end);
            } else {
                merged.push(range);
            }
        }
        merged
    }
}

pub fn search_char_mask(text: &str) -> u64 {
    text.chars().fold(0_u64, |mut mask, character| {
        for character in character.to_lowercase() {
            let bit = if character.is_ascii_lowercase() {
                character as u32 - 'a' as u32
            } else if character.is_ascii_digit() {
                26 + character as u32 - '0' as u32
            } else if character.is_ascii() {
                36 + (character as u32 % 27)
            } else {
                63
            };
            mask |= 1_u64 << bit;
        }
        mask
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct QueryToken {
    text: String,
    double_quoted: bool,
    word_boundary_exact: bool,
}

fn tokenize_query(query: &str) -> Vec<QueryToken> {
    let mut tokens = Vec::new();
    let mut text = String::new();
    let mut double_quoted = false;
    let mut single_quoted = false;
    let mut token_was_double_quoted = false;
    let mut token_was_word_boundary_exact = false;
    for character in query.chars() {
        match character {
            '"' if !single_quoted => {
                double_quoted = !double_quoted;
                token_was_double_quoted = true;
            }
            '\'' if !double_quoted && text.is_empty() && !single_quoted => {
                single_quoted = true;
                text.push('\'');
            }
            '\'' if single_quoted => {
                single_quoted = false;
                text.remove(0);
                token_was_word_boundary_exact = true;
            }
            character if character.is_whitespace() && !double_quoted && !single_quoted => {
                if !text.is_empty() {
                    tokens.push(QueryToken {
                        text: std::mem::take(&mut text),
                        double_quoted: token_was_double_quoted,
                        word_boundary_exact: token_was_word_boundary_exact,
                    });
                    token_was_double_quoted = false;
                    token_was_word_boundary_exact = false;
                }
            }
            _ => text.push(character),
        }
    }
    if !text.is_empty() {
        tokens.push(QueryToken {
            text,
            double_quoted: token_was_double_quoted,
            word_boundary_exact: token_was_word_boundary_exact,
        });
    }
    tokens
}

fn normalize_path(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

fn parse_drive_selector(part: &str) -> Option<char> {
    let mut characters = part.chars();
    let drive = characters.next()?;
    (drive.is_ascii_alphabetic() && characters.next() == Some(':') && characters.next().is_none())
        .then_some(drive)
}

fn score_terms(terms: &[QueryTerm], name: &str, allow_pinyin: bool) -> Option<i64> {
    let mut score = 0_i64;
    let mut folded_name = None;
    for term in terms {
        let term_score = if term.case_sensitive {
            score_term(term.kind, &term.text, name)
        } else if term.text.is_ascii() && name.is_ascii() {
            score_ascii_case_insensitive(term.kind, &term.text, name)
        } else {
            let candidate = folded_name.get_or_insert_with(|| name.to_lowercase());
            score_term(term.kind, &term.text, candidate)
        };
        if term.excluded {
            if term_score.is_some() {
                return None;
            }
        } else {
            score += term_score.or_else(|| {
                if !allow_pinyin || name.is_ascii() {
                    return None;
                }
                let span = term.pinyin.as_ref()?.find(name)?;
                // New pinyin is below the ordinary fuzzy tier; direct scores do
                // not change. Start/span favor a whole name over a late fragment.
                Some(1_000 - span.start.min(255) as i64 - span.len().min(255) as i64)
            })?;
        }
    }
    Some(score)
}

fn score_term(kind: MatchKind, pattern: &str, candidate: &str) -> Option<i64> {
    match kind {
        MatchKind::Fuzzy => fuzzy_subsequence_score(pattern, candidate),
        MatchKind::Exact => candidate.find(pattern).map(|offset| 5_000 - offset as i64),
        MatchKind::ExactWord => exact_word_score(pattern, candidate),
        MatchKind::Prefix => candidate.starts_with(pattern).then_some(6_500),
        MatchKind::Suffix => candidate.ends_with(pattern).then_some(6_500),
    }
}

fn score_ascii_case_insensitive(kind: MatchKind, pattern: &str, candidate: &str) -> Option<i64> {
    match kind {
        MatchKind::Fuzzy => fuzzy_subsequence_score_ascii(pattern, candidate),
        MatchKind::Exact => {
            find_ascii_case_insensitive(candidate, pattern).map(|offset| 5_000 - offset as i64)
        }
        MatchKind::ExactWord => exact_word_score_ascii(pattern, candidate),
        MatchKind::Prefix => candidate
            .as_bytes()
            .get(..pattern.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(pattern.as_bytes()))
            .then_some(6_500),
        MatchKind::Suffix => candidate
            .as_bytes()
            .get(candidate.len().saturating_sub(pattern.len())..)
            .is_some_and(|suffix| suffix.eq_ignore_ascii_case(pattern.as_bytes()))
            .then_some(6_500),
    }
}

fn find_ascii_case_insensitive(candidate: &str, pattern: &str) -> Option<usize> {
    let pattern = pattern.as_bytes();
    candidate
        .as_bytes()
        .windows(pattern.len())
        .position(|window| window.eq_ignore_ascii_case(pattern))
}

fn exact_word_score_ascii(pattern: &str, candidate: &str) -> Option<i64> {
    let bytes = candidate.as_bytes();
    let mut offset = 0;
    while let Some(relative) = find_ascii_case_insensitive(&candidate[offset..], pattern) {
        let match_offset = offset + relative;
        let before = match_offset
            .checked_sub(1)
            .and_then(|index| bytes.get(index));
        let after = bytes.get(match_offset + pattern.len());
        if before.is_none_or(|byte| !byte.is_ascii_alphanumeric())
            && after.is_none_or(|byte| !byte.is_ascii_alphanumeric())
        {
            return Some(5_500 - match_offset as i64);
        }
        offset = match_offset + 1;
    }
    None
}

fn fuzzy_subsequence_score_ascii(pattern: &str, candidate: &str) -> Option<i64> {
    if pattern.is_empty() {
        return Some(0);
    }
    if candidate.eq_ignore_ascii_case(pattern) {
        return Some(7_000);
    }
    if candidate
        .as_bytes()
        .get(..pattern.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(pattern.as_bytes()))
    {
        return Some(6_000 - candidate.len().saturating_sub(pattern.len()) as i64);
    }
    if let Some(offset) = find_ascii_case_insensitive(candidate, pattern) {
        return Some(5_000 - offset as i64);
    }
    let mut candidate = candidate.as_bytes().iter().enumerate();
    let mut first = None;
    let mut last = 0;
    for query_byte in pattern.bytes() {
        let (index, _) = candidate
            .by_ref()
            .find(|(_, byte)| byte.eq_ignore_ascii_case(&query_byte))?;
        first.get_or_insert(index);
        last = index;
    }
    Some(2_000 - last.saturating_sub(first.unwrap_or_default()) as i64)
}

fn parse_term(raw: &str, force_exact: bool, force_word_boundary_exact: bool) -> Option<QueryTerm> {
    let (excluded, raw) = raw
        .strip_prefix('!')
        .map_or((false, raw), |term| (true, term));
    if raw.is_empty() {
        return None;
    }
    let (kind, text) = if force_word_boundary_exact {
        (MatchKind::ExactWord, raw)
    } else if force_exact {
        (MatchKind::Exact, raw)
    } else if let Some(term) = raw.strip_prefix('\'') {
        (MatchKind::Exact, term)
    } else if let Some(term) = raw.strip_prefix('^') {
        (MatchKind::Prefix, term)
    } else if let Some(term) = raw.strip_suffix('$') {
        (MatchKind::Suffix, term)
    } else {
        (MatchKind::Fuzzy, raw)
    };
    // Quick launch queries are always case insensitive — an uppercase letter in
    // the query must not switch the matcher into case sensitive mode (user report).
    let case_sensitive = false;
    (!text.is_empty()).then(|| QueryTerm {
        text: text.to_lowercase(),
        kind,
        excluded,
        case_sensitive,
        pinyin: (!excluded && kind == MatchKind::Fuzzy)
            .then(|| PinyinTerm::new(&text.to_lowercase()))
            .flatten(),
    })
}

fn exact_word_score(pattern: &str, candidate: &str) -> Option<i64> {
    candidate.match_indices(pattern).find_map(|(offset, _)| {
        let before = candidate[..offset].chars().next_back();
        let after = candidate[offset + pattern.len()..].chars().next();
        let bounded_before = before.is_none_or(|character| !character.is_alphanumeric());
        let bounded_after = after.is_none_or(|character| !character.is_alphanumeric());
        (bounded_before && bounded_after).then_some(5_500 - offset as i64)
    })
}

fn fuzzy_subsequence_score(pattern: &str, candidate: &str) -> Option<i64> {
    if pattern.is_empty() {
        return Some(0);
    }
    if candidate == pattern {
        return Some(7_000);
    }
    if candidate.starts_with(pattern) {
        return Some(6_000 - candidate.len().saturating_sub(pattern.len()) as i64);
    }
    if let Some(offset) = candidate.find(pattern) {
        return Some(5_000 - offset as i64);
    }
    let mut candidate_indices = candidate.char_indices();
    let mut first = None;
    let mut last = 0;
    for query_character in pattern.chars() {
        let (index, _) = candidate_indices
            .by_ref()
            .find(|(_, character)| *character == query_character)?;
        first.get_or_insert(index);
        last = index;
    }
    let span = last.saturating_sub(first.unwrap_or_default());
    Some(2_000 - span as i64)
}

fn literal_match_ranges(text: &str, pattern: &str) -> Vec<std::ops::Range<usize>> {
    let characters = text.char_indices().collect::<Vec<_>>();
    let pattern = pattern.chars().collect::<Vec<_>>();
    if pattern.is_empty() || pattern.len() > characters.len() {
        return Vec::new();
    }
    let matches = |left: char, right: char| left.to_lowercase().eq(right.to_lowercase());
    for start in 0..=characters.len() - pattern.len() {
        if pattern
            .iter()
            .enumerate()
            .all(|(offset, query)| matches(characters[start + offset].1, *query))
        {
            let end = characters
                .get(start + pattern.len())
                .map_or(text.len(), |(index, _)| *index);
            return std::iter::once(characters[start].0..end).collect();
        }
    }
    let mut ranges = Vec::with_capacity(pattern.len());
    let mut offset = 0;
    for query in pattern {
        let Some((relative, (index, character))) = characters[offset..]
            .iter()
            .enumerate()
            .find(|(_, (_, character))| matches(*character, query))
        else {
            return Vec::new();
        };
        ranges.push(*index..*index + character.len_utf8());
        offset += relative + 1;
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_mask_is_a_safe_prefilter_for_ascii_and_alternatives() {
        let query = FileQuery::parse("gram | zed");

        assert!(query.name_mask_may_match(search_char_mask("AyuGram.exe")));
        assert!(query.name_mask_may_match(search_char_mask("zed.exe")));
        assert!(!query.name_mask_may_match(search_char_mask("notes.txt")));
    }

    #[test]
    fn name_only_scoring_avoids_path_materialization_for_normal_queries() {
        let normal = FileQuery::parse("gram");
        let scoped = FileQuery::parse(r"C:\Apps\gram");

        assert!(normal.is_name_only());
        assert!(normal.score_name("AyuGram.exe").is_some());
        assert!(!scoped.is_name_only());
        assert!(scoped.score_name("AyuGram.exe").is_none());
    }

    #[test]
    fn uppercase_queries_stay_case_insensitive() {
        // The user's report: quick launch must never become case sensitive,
        // including when the query itself contains uppercase letters.
        let query = FileQuery::parse("HUM");

        assert!(query.score_name("hume").is_some());
        assert!(query.score_name("Humanoid").is_some());
        assert!(query.score_name("Helium").is_some());
        assert!(
            FileQuery::parse("HeLiUm")
                .score_name("helium.exe")
                .is_some()
        );
    }
}

#[cfg(test)]
mod prepared_tests {
    use super::*;

    #[test]
    fn r8_substring_eligibility_does_not_reinterpret_quoted_or_compound_input() {
        for raw in [
            "'needle | notes",
            "'needle !old",
            "'needle txt",
            "'needle|notes",
            "'needle!old",
            "'needle' | notes",
            "^needle | notes",
            "\"needle\" | notes",
            "'needle' !old",
            "\"needle txt\"",
        ] {
            assert!(
                FileQuery::parse(raw).required_ascii_substring().is_none(),
                "{raw}"
            );
        }
        // An unclosed leading apostrophe owns the remainder as one exact term.
        // Eligibility must fall back, not change that existing quote grammar.
        let literal = FileQuery::parse("'needle | notes");
        assert!(literal.score_name("needle | notes.txt").is_some());
        assert!(literal.score_name("notes.txt").is_none());
        let alternative = FileQuery::parse("'needle' | notes");
        assert!(alternative.score_name("needle.txt").is_some());
        assert!(alternative.score_name("notes.txt").is_some());
        for raw in ["'needle", "'needle'", "\"needle\"", "^needle", "needle$"] {
            assert_eq!(
                FileQuery::parse(raw).required_ascii_substring(),
                Some("needle")
            );
        }
    }

    #[test]
    fn r8_prepared_name_matches_legacy_byte_offsets_boundaries_and_unicode() {
        for name in [
            "VS Code",
            "Visual Studio Code",
            "aa_fooBAR",
            " foo ",
            "éFoo",
            "Kelvin",
            "İSTANBUL",
            "计算器",
        ] {
            let folded = name.to_lowercase();
            for raw in [
                "vsc",
                "foo",
                "'foo'",
                "^foo",
                "foo$",
                "'foo",
                "é",
                "k",
                "i",
                "计",
                "foo | code",
                "foo !bar",
                "!absent",
                "C: foo",
                "::Work foo",
            ] {
                let query = FileQuery::parse(raw);
                assert_eq!(
                    query.score_prepared(name, &folded, r"C:\Work\foo.lnk"),
                    query.score_literal(name, r"C:\Work\foo.lnk"),
                    "name={name}, query={raw}"
                );
            }
        }
    }

    #[test]
    fn structured_filters_ext_size_dm_parse_match_and_bypass_trigram() {
        let ext_query = FileQuery::parse("report ext:pdf;DOCX");
        assert!(!ext_query.is_name_only());
        assert!(ext_query.required_ascii_substring().is_none());
        assert!(
            ext_query
                .score("Q1 Report.PDF", r"D:\Docs\Q1 Report.PDF")
                .is_some()
        );
        assert!(ext_query.matches_metadata("Q1 Report.PDF", false, None, None));
        assert!(ext_query.matches_metadata("Q1 Report.docx", false, None, None));
        assert!(!ext_query.matches_metadata("Q1 Report.txt", false, None, None));
        assert!(!ext_query.matches_metadata("report.pdf", true, None, None));

        let filter_only = FileQuery::parse("ext:pdf");
        assert_eq!(
            filter_only.score("anything.pdf", r"D:\anything.pdf"),
            Some(4_000)
        );
        assert!(filter_only.matches_metadata("anything.pdf", false, None, None));
        assert!(!filter_only.matches_metadata("anything.png", false, None, None));

        let gt_mb = FileQuery::parse("size:>10mb");
        assert!(!gt_mb.is_name_only());
        assert!(gt_mb.required_ascii_substring().is_none());
        assert!(!gt_mb.matches_metadata("a.bin", false, Some(10_000_000), None));
        assert!(gt_mb.matches_metadata("a.bin", false, Some(10_000_001), None));

        let iec_lt = FileQuery::parse("size:<500kib");
        assert!(iec_lt.matches_metadata("a.bin", false, Some(500 * 1024 - 1), None));
        assert!(!iec_lt.matches_metadata("a.bin", false, Some(500 * 1024), None));

        let range = FileQuery::parse("size:1kb..5mb");
        assert!(range.matches_metadata("a.bin", false, Some(1_000), None));
        assert!(range.matches_metadata("a.bin", false, Some(5_000_000), None));
        assert!(!range.matches_metadata("a.bin", false, Some(999), None));
        assert!(!range.matches_metadata("a.bin", false, Some(5_000_001), None));

        let now = Local
            .with_ymd_and_hms(2026, 6, 15, 14, 30, 0)
            .single()
            .expect("valid local timestamp");
        let same_day = Local
            .with_ymd_and_hms(2026, 6, 15, 0, 5, 0)
            .single()
            .expect("valid same_day timestamp")
            .timestamp_millis();
        let yesterday = Local
            .with_ymd_and_hms(2026, 6, 14, 18, 0, 0)
            .single()
            .expect("valid yesterday timestamp")
            .timestamp_millis();
        let six_days_ago = (now - Duration::days(6)).timestamp_millis();
        let eight_days_ago = (now - Duration::days(8)).timestamp_millis();

        let dm_today = FileQuery::parse_with_clock("dm:today", || now);
        assert!(dm_today.matches_metadata("a.txt", false, None, Some(same_day)));
        assert!(!dm_today.matches_metadata("a.txt", false, None, Some(yesterday)));

        let dm_yesterday = FileQuery::parse_with_clock("dm:yesterday", || now);
        assert!(dm_yesterday.matches_metadata("a.txt", false, None, Some(yesterday)));
        assert!(!dm_yesterday.matches_metadata("a.txt", false, None, Some(same_day)));

        let dm_last7 = FileQuery::parse_with_clock("dm:last7d", || now);
        assert!(dm_last7.matches_metadata("a.txt", false, None, Some(six_days_ago)));
        assert!(!dm_last7.matches_metadata("a.txt", false, None, Some(eight_days_ago)));

        let dm_after = FileQuery::parse_with_clock("dm:>2026-01-01", || now);
        assert!(dm_after.matches_metadata("a.txt", false, None, Some(same_day)));
        let jan1 = Local
            .with_ymd_and_hms(2026, 1, 1, 12, 0, 0)
            .single()
            .expect("valid jan1 timestamp")
            .timestamp_millis();
        assert!(!dm_after.matches_metadata("a.txt", false, None, Some(jan1)));

        let dm_range = FileQuery::parse_with_clock("dm:2026-01-01..2026-12-31", || now);
        assert!(dm_range.matches_metadata("a.txt", false, None, Some(jan1)));
        assert!(dm_range.matches_metadata("a.txt", false, None, Some(same_day)));
        let prev_year = Local
            .with_ymd_and_hms(2025, 12, 31, 23, 59, 0)
            .single()
            .expect("valid prev_year timestamp")
            .timestamp_millis();
        assert!(!dm_range.matches_metadata("a.txt", false, None, Some(prev_year)));
    }
}

fn strip_prefix_ascii_ci<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    value
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        .then(|| &value[prefix.len()..])
}

fn file_extension(path_or_name: &str) -> Option<&str> {
    let file_name = path_or_name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path_or_name);
    let (_, ext) = file_name.rsplit_once('.')?;
    let trimmed = ext.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn parse_extension_group(spec: &str) -> Vec<String> {
    spec.split([';', ','])
        .map(|item| item.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|item| !item.is_empty())
        .collect()
}

fn parse_size_constraint(spec: &str) -> SizeConstraint {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return SizeConstraint::Invalid;
    }
    if let Some((min_raw, max_raw)) = trimmed.split_once("..") {
        let min_inclusive = if min_raw.trim().is_empty() {
            None
        } else {
            let Some(val) = parse_size_bytes(min_raw) else {
                return SizeConstraint::Invalid;
            };
            Some(val)
        };
        let max_inclusive = if max_raw.trim().is_empty() {
            None
        } else {
            let Some(val) = parse_size_bytes(max_raw) else {
                return SizeConstraint::Invalid;
            };
            Some(val)
        };
        if min_inclusive.is_none() && max_inclusive.is_none() {
            return SizeConstraint::Invalid;
        }
        return SizeConstraint::Range {
            min_inclusive,
            max_inclusive,
        };
    }
    if let Some(rest) = trimmed.strip_prefix(">=") {
        return parse_size_bytes(rest).map_or(SizeConstraint::Invalid, |val| {
            SizeConstraint::Range {
                min_inclusive: Some(val),
                max_inclusive: None,
            }
        });
    }
    if let Some(rest) = trimmed.strip_prefix("<=") {
        return parse_size_bytes(rest).map_or(SizeConstraint::Invalid, |val| {
            SizeConstraint::Range {
                min_inclusive: None,
                max_inclusive: Some(val),
            }
        });
    }
    if let Some(rest) = trimmed.strip_prefix('>') {
        return parse_size_bytes(rest).map_or(SizeConstraint::Invalid, |val| {
            if val == u64::MAX {
                SizeConstraint::Invalid
            } else {
                SizeConstraint::Range {
                    min_inclusive: Some(val + 1),
                    max_inclusive: None,
                }
            }
        });
    }
    if let Some(rest) = trimmed.strip_prefix('<') {
        return parse_size_bytes(rest).map_or(SizeConstraint::Invalid, |val| {
            if val == 0 {
                SizeConstraint::Invalid
            } else {
                SizeConstraint::Range {
                    min_inclusive: None,
                    max_inclusive: Some(val - 1),
                }
            }
        });
    }
    let exact_raw = trimmed.strip_prefix('=').unwrap_or(trimmed);
    parse_size_bytes(exact_raw).map_or(SizeConstraint::Invalid, |val| SizeConstraint::Range {
        min_inclusive: Some(val),
        max_inclusive: Some(val),
    })
}

fn parse_size_bytes(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let split = trimmed
        .find(|ch: char| !ch.is_ascii_digit() && ch != '.')
        .unwrap_or(trimmed.len());
    let (num_str, unit_str) = trimmed.split_at(split);
    if num_str.is_empty() || num_str == "." {
        return None;
    }
    let unit = unit_str.trim().to_ascii_lowercase();
    let multiplier: u64 = match unit.as_str() {
        "" | "b" => 1,
        "k" | "kb" => 1_000,
        "m" | "mb" => 1_000_000,
        "g" | "gb" => 1_000_000_000,
        "t" | "tb" => 1_000_000_000_000,
        "kib" => 1_024,
        "mib" => 1_024 * 1_024,
        "gib" => 1_024 * 1_024 * 1_024,
        "tib" => 1_024 * 1_024 * 1_024 * 1_024,
        _ => return None,
    };
    if !num_str.contains('.') {
        let value = num_str.parse::<u64>().ok()?;
        return Some(value.saturating_mul(multiplier));
    }
    let value = num_str.parse::<f64>().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let scaled = value * multiplier as f64;
    if !scaled.is_finite() || scaled >= u64::MAX as f64 {
        Some(u64::MAX)
    } else {
        Some(scaled.round() as u64)
    }
}

impl SizeConstraint {
    fn matches(&self, size_bytes: u64) -> bool {
        match *self {
            Self::Invalid => false,
            Self::Range {
                min_inclusive,
                max_inclusive,
            } => {
                min_inclusive.is_none_or(|min| size_bytes >= min)
                    && max_inclusive.is_none_or(|max| size_bytes <= max)
            }
        }
    }
}

fn parse_date_constraint(spec: &str) -> DateModifiedConstraint {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return DateModifiedConstraint::Invalid;
    }
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "today" => return DateModifiedConstraint::Today,
        "yesterday" => return DateModifiedConstraint::Yesterday,
        _ => {}
    }
    if let Some(days_part) = lower
        .strip_prefix("last")
        .and_then(|rest| rest.strip_suffix('d'))
        && let Ok(days) = days_part.parse::<u32>()
    {
        return DateModifiedConstraint::LastDays(days);
    }
    if let Some((min_raw, max_raw)) = trimmed.split_once("..") {
        let min_inclusive = if min_raw.trim().is_empty() {
            None
        } else {
            let Some(date) = parse_iso_date(min_raw) else {
                return DateModifiedConstraint::Invalid;
            };
            Some(date)
        };
        let max_inclusive = if max_raw.trim().is_empty() {
            None
        } else {
            let Some(date) = parse_iso_date(max_raw) else {
                return DateModifiedConstraint::Invalid;
            };
            Some(date)
        };
        if min_inclusive.is_none() && max_inclusive.is_none() {
            return DateModifiedConstraint::Invalid;
        }
        return DateModifiedConstraint::Range {
            min_inclusive,
            max_inclusive,
        };
    }
    if let Some(rest) = trimmed.strip_prefix(">=") {
        return parse_iso_date(rest).map_or(DateModifiedConstraint::Invalid, |date| {
            DateModifiedConstraint::Range {
                min_inclusive: Some(date),
                max_inclusive: None,
            }
        });
    }
    if let Some(rest) = trimmed.strip_prefix("<=") {
        return parse_iso_date(rest).map_or(DateModifiedConstraint::Invalid, |date| {
            DateModifiedConstraint::Range {
                min_inclusive: None,
                max_inclusive: Some(date),
            }
        });
    }
    if let Some(rest) = trimmed.strip_prefix('>') {
        return parse_iso_date(rest).map_or(
            DateModifiedConstraint::Invalid,
            DateModifiedConstraint::After,
        );
    }
    if let Some(rest) = trimmed.strip_prefix('<') {
        return parse_iso_date(rest).map_or(
            DateModifiedConstraint::Invalid,
            DateModifiedConstraint::Before,
        );
    }
    let exact_raw = trimmed.strip_prefix('=').unwrap_or(trimmed);
    parse_iso_date(exact_raw).map_or(DateModifiedConstraint::Invalid, |date| {
        DateModifiedConstraint::Range {
            min_inclusive: Some(date),
            max_inclusive: Some(date),
        }
    })
}

fn parse_iso_date(raw: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").ok()
}

fn local_day_start_ms(date: NaiveDate) -> Option<i64> {
    let dt = date.and_hms_opt(0, 0, 0)?;
    Local
        .from_local_datetime(&dt)
        .earliest()
        .or_else(|| Local.from_local_datetime(&dt).latest())
        .map(|resolved| resolved.timestamp_millis())
}

fn local_day_end_ms(date: NaiveDate) -> Option<i64> {
    if let Some(next_day) = date.succ_opt()
        && let Some(next_start) = local_day_start_ms(next_day)
    {
        return Some(next_start.saturating_sub(1));
    }
    let dt = date.and_hms_milli_opt(23, 59, 59, 999)?;
    Local
        .from_local_datetime(&dt)
        .latest()
        .or_else(|| Local.from_local_datetime(&dt).earliest())
        .map(|resolved| resolved.timestamp_millis())
}

impl DateModifiedConstraint {
    /// `None` admits no row: the filter is invalid or its local day has no instant.
    fn bounds(&self, now: DateTime<Local>) -> Option<ModifiedBounds> {
        let today = now.date_naive();
        let (min, max) = match *self {
            Self::Invalid => return None,
            Self::Today => (local_day_start_ms(today)?, local_day_end_ms(today)?),
            Self::Yesterday => {
                let yesterday = today.pred_opt()?;
                (local_day_start_ms(yesterday)?, local_day_end_ms(yesterday)?)
            }
            Self::LastDays(days) => (
                now.checked_sub_signed(Duration::days(i64::from(days)))
                    .map_or(i64::MIN, |cutoff| cutoff.timestamp_millis()),
                i64::MAX,
            ),
            Self::Range {
                min_inclusive,
                max_inclusive,
            } => (
                match min_inclusive {
                    Some(date) => local_day_start_ms(date)?,
                    None => i64::MIN,
                },
                match max_inclusive {
                    Some(date) => local_day_end_ms(date)?,
                    None => i64::MAX,
                },
            ),
            Self::After(date) => (local_day_end_ms(date)?.saturating_add(1), i64::MAX),
            Self::Before(date) => (i64::MIN, local_day_start_ms(date)?.saturating_sub(1)),
        };
        Some(ModifiedBounds { min, max })
    }
}

impl ModifiedBounds {
    const EVERYTHING: Self = Self {
        min: i64::MIN,
        max: i64::MAX,
    };
    const NOTHING: Self = Self {
        min: i64::MAX,
        max: i64::MIN,
    };

    fn resolve(constraints: &[DateModifiedConstraint], now: DateTime<Local>) -> Self {
        constraints
            .iter()
            .map(|constraint| constraint.bounds(now).unwrap_or(Self::NOTHING))
            .fold(Self::EVERYTHING, |all, next| Self {
                min: all.min.max(next.min),
                max: all.max.min(next.max),
            })
    }

    fn contains(self, unix_ms: i64) -> bool {
        (self.min..=self.max).contains(&unix_ms)
    }
}
