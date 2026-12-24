use std::ops::Range;

/// Maximum Unicode scalar values returned for a search-hit list snippet (including ellipses).
pub const SEARCH_SNIPPET_MAX_CHARS: usize = 300;
/// Maximum same-line characters retained before the first match.
pub const SEARCH_SNIPPET_LEAD_CHARS: usize = 12;
/// Maximum highlight spans computed per snippet row.
pub const SEARCH_SNIPPET_MAX_HIGHLIGHTS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchSnippetSource {
    Body,
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchSnippet {
    pub snippet: String,
    pub highlight_ranges: Vec<Range<usize>>,
    pub source: SearchSnippetSource,
}

/// Extract a bounded context snippet centered around the first case-insensitive match of `query`
/// in `text`, together with non-overlapping UTF-8 byte highlight ranges within `snippet`.
pub fn extract_search_snippet(
    text: &str,
    query: &str,
    source: SearchSnippetSource,
) -> Option<SearchSnippet> {
    let needle = query.trim();
    if needle.is_empty() || text.is_empty() {
        return None;
    }

    let first_match = find_first_match(text, needle)?;
    let snippet = build_snippet_window(text, first_match);
    let highlight_ranges = find_highlight_ranges(&snippet, needle, SEARCH_SNIPPET_MAX_HIGHLIGHTS);
    Some(SearchSnippet {
        snippet,
        highlight_ranges,
        source,
    })
}

/// Extract only the bounded context snippet string (suitable for SQLite scalar projection so
/// multi-megabyte full payloads stay inside the database boundary).
pub(crate) fn extract_search_snippet_text(text: &str, query: &str) -> Option<String> {
    let needle = query.trim();
    if needle.is_empty() || text.is_empty() {
        return None;
    }
    let first_match = find_first_match(text, needle)?;
    Some(build_snippet_window(text, first_match))
}

/// Find non-overlapping case-insensitive UTF-8 byte ranges of `query` inside `text`.
pub fn find_highlight_ranges(text: &str, query: &str, max_matches: usize) -> Vec<Range<usize>> {
    let needle = query.trim();
    if needle.is_empty() || text.is_empty() || max_matches == 0 {
        return Vec::new();
    }
    if text.is_ascii() && needle.is_ascii() {
        return find_ascii_matches(text.as_bytes(), needle.as_bytes(), max_matches);
    }
    find_unicode_matches(text, needle, max_matches)
}

fn build_snippet_window(text: &str, first_match: Range<usize>) -> String {
    let line_start = text[..first_match.start]
        .rfind('\n')
        .map_or(0, |pos| pos + 1);
    let window_start = text[line_start..first_match.start]
        .char_indices()
        .rev()
        .nth(SEARCH_SNIPPET_LEAD_CHARS.saturating_sub(1))
        .map_or(line_start, |(offset, _)| line_start + offset);

    let prefix_trimmed = window_start > 0;
    let remaining = &text[window_start..];
    let char_budget = SEARCH_SNIPPET_MAX_CHARS.saturating_sub(usize::from(prefix_trimmed));

    let mut end_at_budget = remaining.len();
    let mut end_before_ellipsis = remaining.len();
    let mut overflowed = false;

    for (chars_seen, (byte_idx, _)) in remaining.char_indices().enumerate() {
        if chars_seen == char_budget.saturating_sub(1) {
            end_before_ellipsis = byte_idx;
        }
        if chars_seen == char_budget {
            end_at_budget = byte_idx;
            overflowed = true;
            break;
        }
    }

    let (slice_end, suffix_trimmed) = if overflowed {
        (end_before_ellipsis.min(end_at_budget), true)
    } else {
        (remaining.len(), false)
    };

    let mut out = String::with_capacity(slice_end + 6);
    if prefix_trimmed {
        out.push('…');
    }
    out.push_str(&remaining[..slice_end]);
    if suffix_trimmed {
        out.push('…');
    }
    out
}

fn find_first_match(text: &str, needle: &str) -> Option<Range<usize>> {
    if text.is_ascii() && needle.is_ascii() {
        return find_ascii_matches(text.as_bytes(), needle.as_bytes(), 1)
            .into_iter()
            .next();
    }

    // For single-line queries, scan line-by-line so long multi-MB bodies avoid a full lowercase copy.
    if !needle.contains('\n') {
        let mut offset = 0usize;
        for segment in text.split('\n') {
            if let Some(found) = find_unicode_matches(segment, needle, 1).into_iter().next() {
                return Some((offset + found.start)..(offset + found.end));
            }
            offset = offset.saturating_add(segment.len()).saturating_add(1);
        }
        return None;
    }

    find_unicode_matches(text, needle, 1).into_iter().next()
}

fn find_ascii_matches(haystack: &[u8], needle: &[u8], max_matches: usize) -> Vec<Range<usize>> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    let mut pos = 0usize;
    let limit = haystack.len() - needle.len();
    while pos <= limit && matches.len() < max_matches {
        if haystack[pos..pos + needle.len()].eq_ignore_ascii_case(needle) {
            matches.push(pos..pos + needle.len());
            pos += needle.len();
        } else {
            pos += 1;
        }
    }
    matches
}

fn find_unicode_matches(text: &str, needle: &str, max_matches: usize) -> Vec<Range<usize>> {
    let needle_folded = needle.to_lowercase();
    if needle_folded.is_empty() {
        return Vec::new();
    }

    let mut folded = String::with_capacity(text.len());
    // Map every byte position in `folded` to its source `(orig_start, orig_end)` in `text`.
    let mut byte_map: Vec<(usize, usize)> = Vec::with_capacity(text.len());
    for (orig_start, ch) in text.char_indices() {
        let orig_end = orig_start + ch.len_utf8();
        for lower_ch in ch.to_lowercase() {
            let len = lower_ch.len_utf8();
            folded.push(lower_ch);
            for _ in 0..len {
                byte_map.push((orig_start, orig_end));
            }
        }
    }

    let mut matches = Vec::new();
    let mut cursor = 0usize;
    while cursor < folded.len() && matches.len() < max_matches {
        let Some(rel) = folded[cursor..].find(&needle_folded) else {
            break;
        };
        let f_start = cursor + rel;
        let f_end = f_start + needle_folded.len();
        if let (Some(&(orig_start, _)), Some(&(_, orig_end))) =
            (byte_map.get(f_start), byte_map.get(f_end.saturating_sub(1)))
            && orig_start < orig_end
            && text.is_char_boundary(orig_start)
            && text.is_char_boundary(orig_end)
            && matches
                .last()
                .is_none_or(|prev: &Range<usize>| prev.end <= orig_start)
        {
            matches.push(orig_start..orig_end);
        }
        cursor = f_end;
    }
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_tail_match_with_lead_cap_and_ellipsis() {
        let prefix = "前置说明文字".repeat(250);
        let tail = "这里是目标关键词Keyword出现在末尾之后还有很多补充说明内容";
        let full = format!("{prefix}\n前面一二三四五六七八九十甲乙丙丁{tail}");
        let result = extract_search_snippet(&full, "keyword", SearchSnippetSource::Body)
            .expect("should match deep tail");

        assert!(result.snippet.starts_with('…'));
        assert!(result.snippet.chars().count() <= SEARCH_SNIPPET_MAX_CHARS);
        assert_eq!(result.highlight_ranges.len(), 1);
        let span = &result.highlight_ranges[0];
        assert_eq!(&result.snippet[span.clone()], "Keyword");
        // Leading text on the matched line before match is capped to SEARCH_SNIPPET_LEAD_CHARS.
        let before_match = result.snippet[..span.start].trim_start_matches('…');
        assert_eq!(before_match.chars().count(), SEARCH_SNIPPET_LEAD_CHARS);
    }

    #[test]
    fn enforces_max_char_budget_and_trailing_ellipsis() {
        let long_line = format!("命中词 {}", "文".repeat(600));
        let result = extract_search_snippet(&long_line, "命中词", SearchSnippetSource::Body)
            .expect("should match start");

        assert!(!result.snippet.starts_with('…'));
        assert!(result.snippet.ends_with('…'));
        assert_eq!(result.snippet.chars().count(), SEARCH_SNIPPET_MAX_CHARS);
        assert_eq!(
            &result.snippet[result.highlight_ranges[0].clone()],
            "命中词"
        );
    }

    #[test]
    fn handles_unicode_emoji_and_multiple_highlights_safely() {
        let text = "🎉 Hello 世界 hello 🦀 HELLO";
        let result = extract_search_snippet(text, "hello", SearchSnippetSource::Body)
            .expect("should match case-insensitively");

        assert_eq!(result.highlight_ranges.len(), 3);
        let matched: Vec<&str> = result
            .highlight_ranges
            .iter()
            .map(|r| &result.snippet[r.clone()])
            .collect();
        assert_eq!(matched, vec!["Hello", "hello", "HELLO"]);
    }

    #[test]
    fn returns_none_for_empty_or_unmatched_query() {
        assert!(extract_search_snippet("some text", "", SearchSnippetSource::Body).is_none());
        assert!(extract_search_snippet("some text", "   ", SearchSnippetSource::Body).is_none());
        assert!(
            extract_search_snippet("some text", "missing", SearchSnippetSource::Body).is_none()
        );
    }
}
