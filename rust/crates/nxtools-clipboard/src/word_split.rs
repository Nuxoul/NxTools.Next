//! BigBang-style text tokenization (entity regex preservation + ICU dictionary word segmentation)
//! and smart CJK/Latin token joining.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use icu_segmenter::options::WordBreakInvariantOptions;
use icu_segmenter::{GraphemeClusterSegmenter, WordSegmenter};
use regex::Regex;

pub const MAX_WORD_SPLIT_TOKENS: usize = 50_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Entity,
    Word,
    Number,
    Punctuation,
    Newline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordSplitToken {
    pub text: String,
    pub kind: TokenKind,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SplitGranularity {
    #[default]
    Word,
    Character,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum JoinSeparator {
    #[default]
    Smart,
    None,
    Space,
    Newline,
}

impl JoinSeparator {
    pub const ALL: [Self; 4] = [Self::Smart, Self::None, Self::Space, Self::Newline];

    pub fn label(self) -> &'static str {
        match self {
            Self::Smart => "智能拼接",
            Self::None => "直接拼接",
            Self::Space => "空格分隔",
            Self::Newline => "换行分隔",
        }
    }
}

fn entity_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?P<url>https?://[^\s<>()\[\]{}\x22'\x60\u{3000}\u{3001}\u{3002}\u{ff0c}\u{ff1b}\u{ff1a}\u{ff09}\u{3011}]+|www\.[A-Za-z0-9.-]+\.[A-Za-z]{2,}(?:/[^\s<>()\[\]{}\x22'\x60]*)?)",
            r"|(?P<email>[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,})",
            r"|(?P<winpath>(?:[A-Za-z]:\\|\\\\[A-Za-z0-9_.-]+\\)[^\s\x22'<>|?*\u{3000}\u{3001}\u{3002}\u{ff0c}\u{ff1b}\u{ff1a}\u{ff08}\u{ff09}\u{3010}\u{3011}]+)",
            r"|(?P<datetime>\d{4}[-/.]\d{1,2}[-/.]\d{1,2}(?:[T ]\d{1,2}:\d{2}(?::\d{2})?(?:Z|[+-]\d{2}:?\d{2})?)?)",
            r"|(?P<hexcolor>#[0-9A-Fa-f]{3,8}\b)",
            r"|(?P<compound>v?\d+(?:\.\d+){1,3}|\d{1,3}(?:,\d{3})+(?:\.\d+)?)"
        ))
        .expect("entity regex must compile")
    })
}

/// Tokenize input text into selectable chunks for BigBang-style word splitting.
/// Preserves URLs, emails, Windows paths, ISO dates, hex colors, and version/compound numbers
/// intact before running ICU dictionary word segmentation on remaining text spans.
pub fn split_words(input: &str, granularity: SplitGranularity) -> Vec<WordSplitToken> {
    if input.is_empty() {
        return Vec::new();
    }
    let mut tokens = Vec::new();
    match granularity {
        SplitGranularity::Character => {
            let segmenter = GraphemeClusterSegmenter::new();
            let mut boundaries = segmenter.segment_str(input).peekable();
            while let Some(start) = boundaries.next() {
                let Some(&end) = boundaries.peek() else {
                    break;
                };
                if tokens.len() >= MAX_WORD_SPLIT_TOKENS {
                    break;
                }
                let piece = &input[start..end];
                if piece == "\r\n" || piece == "\n" || piece == "\r" {
                    tokens.push(WordSplitToken {
                        text: "\n".to_owned(),
                        kind: TokenKind::Newline,
                    });
                } else if piece.chars().all(char::is_whitespace) {
                    continue;
                } else {
                    tokens.push(WordSplitToken {
                        text: piece.to_owned(),
                        kind: classify_piece(piece),
                    });
                }
            }
        }
        SplitGranularity::Word => {
            let word_segmenter =
                WordSegmenter::new_dictionary(WordBreakInvariantOptions::default());
            let mut cursor = 0usize;
            for mat in entity_regex().find_iter(input) {
                if tokens.len() >= MAX_WORD_SPLIT_TOKENS {
                    break;
                }
                if mat.start() > cursor {
                    push_segmented_gap(
                        &input[cursor..mat.start()],
                        word_segmenter,
                        &mut tokens,
                    );
                }
                if tokens.len() >= MAX_WORD_SPLIT_TOKENS {
                    break;
                }
                let mut matched = mat.as_str();
                // Trim trailing sentence punctuation accidentally swallowed by URL matches.
                let trimmed = matched.trim_end_matches(['.', ',', ';', ':', '!', '?', ')']);
                if !trimmed.is_empty() {
                    matched = trimmed;
                }
                tokens.push(WordSplitToken {
                    text: matched.to_owned(),
                    kind: TokenKind::Entity,
                });
                let trailing_start = mat.start() + matched.len();
                if trailing_start < mat.end() && tokens.len() < MAX_WORD_SPLIT_TOKENS {
                    push_segmented_gap(
                        &input[trailing_start..mat.end()],
                        word_segmenter,
                        &mut tokens,
                    );
                }
                cursor = mat.end();
            }
            if cursor < input.len() && tokens.len() < MAX_WORD_SPLIT_TOKENS {
                push_segmented_gap(&input[cursor..], word_segmenter, &mut tokens);
            }
        }
    }
    tokens
}

fn push_segmented_gap(
    gap: &str,
    segmenter: icu_segmenter::WordSegmenterBorrowed<'static>,
    out: &mut Vec<WordSplitToken>,
) {
    let mut boundaries = segmenter.segment_str(gap).peekable();
    while let Some(start) = boundaries.next() {
        let Some(&end) = boundaries.peek() else {
            break;
        };
        if out.len() >= MAX_WORD_SPLIT_TOKENS {
            break;
        }
        let piece = &gap[start..end];
        if piece.contains('\n') {
            for _ in piece.chars().filter(|&c| c == '\n') {
                if out.len() >= MAX_WORD_SPLIT_TOKENS {
                    break;
                }
                out.push(WordSplitToken {
                    text: "\n".to_owned(),
                    kind: TokenKind::Newline,
                });
            }
            continue;
        }
        if piece.chars().all(char::is_whitespace) {
            continue;
        }
        out.push(WordSplitToken {
            text: piece.to_owned(),
            kind: classify_piece(piece),
        });
    }
}

fn classify_piece(piece: &str) -> TokenKind {
    if piece.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',')
        && piece.chars().any(|c| c.is_ascii_digit())
    {
        TokenKind::Number
    } else if piece.chars().all(|c| c.is_ascii_punctuation() || is_cjk_punctuation(c)) {
        TokenKind::Punctuation
    } else {
        TokenKind::Word
    }
}

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x30FF // Hiragana & Katakana
        | 0x3400..=0x4DBF // CJK Extension A
        | 0x4E00..=0x9FFF // CJK Unified Ideographs
        | 0xAC00..=0xD7AF // Hangul Syllables
        | 0xF900..=0xFAFF // CJK Compatibility Ideographs
        | 0xFF00..=0xFFEF // Fullwidth forms
    )
}

fn is_cjk_punctuation(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303F | 0xFF01..=0xFF0F | 0xFF1A..=0xFF20 | 0xFF3B..=0xFF40 | 0xFF5B..=0xFF65
    )
}

fn needs_smart_space(prev: &WordSplitToken, next: &WordSplitToken) -> bool {
    if prev.kind == TokenKind::Newline || next.kind == TokenKind::Newline {
        return false;
    }
    if prev.kind == TokenKind::Punctuation || next.kind == TokenKind::Punctuation {
        return false;
    }
    let Some(last_ch) = prev.text.chars().last() else {
        return false;
    };
    let Some(first_ch) = next.text.chars().next() else {
        return false;
    };
    if is_cjk_char(last_ch) || is_cjk_char(first_ch) {
        return false;
    }
    (last_ch.is_ascii_alphanumeric() || prev.kind == TokenKind::Entity)
        && (first_ch.is_ascii_alphanumeric() || next.kind == TokenKind::Entity)
}

/// Join selected tokens (deduplicated and ordered in natural reading order) using `separator`.
pub fn join_selected_tokens(
    tokens: &[WordSplitToken],
    selected_indices: &BTreeSet<usize>,
    separator: JoinSeparator,
) -> String {
    let chosen: Vec<&WordSplitToken> = selected_indices
        .iter()
        .filter_map(|&idx| tokens.get(idx))
        .filter(|tok| tok.kind != TokenKind::Newline)
        .collect();
    if chosen.is_empty() {
        return String::new();
    }
    match separator {
        JoinSeparator::None => chosen.iter().map(|t| t.text.as_str()).collect(),
        JoinSeparator::Space => chosen
            .iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>()
            .join(" "),
        JoinSeparator::Newline => chosen
            .iter()
            .map(|t| t.text.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        JoinSeparator::Smart => {
            let mut out = String::new();
            for (i, token) in chosen.iter().enumerate() {
                if i > 0 && needs_smart_space(chosen[i - 1], token) {
                    out.push(' ');
                }
                out.push_str(&token.text);
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_entities_and_segments_cjk_and_english_words() {
        let input = "请联系 dev@example.com 并访问 https://nxtools.dev/docs 查看 C:\\Users\\Admin\\report.pdf，日期 2026-12-23，版本 v1.2.3，颜色 #3b82f6。";
        let tokens = split_words(input, SplitGranularity::Word);
        let texts: Vec<&str> = tokens.iter().map(|t| t.text.as_str()).collect();
        assert!(texts.contains(&"dev@example.com"));
        assert!(texts.contains(&"https://nxtools.dev/docs"));
        assert!(texts.contains(&r"C:\Users\Admin\report.pdf"));
        assert!(texts.contains(&"2026-12-23"));
        assert!(texts.contains(&"v1.2.3"));
        assert!(texts.contains(&"#3b82f6"));
        // Chinese phrase segmented into dictionary words rather than one giant unsplit blob
        assert!(tokens.len() >= 10);
    }

    #[test]
    fn smart_join_inserts_spaces_for_latin_and_joins_cjk_directly() {
        let tokens = split_words("打开 Rust 编译器 hello world", SplitGranularity::Word);
        let all: BTreeSet<usize> = (0..tokens.len()).collect();
        let smart = join_selected_tokens(&tokens, &all, JoinSeparator::Smart);
        assert!(smart.contains("打开Rust编译器"));
        assert!(smart.contains("hello world"));

        let spaced = join_selected_tokens(&tokens, &all, JoinSeparator::Space);
        assert!(spaced.contains("Rust"));
        let newline = join_selected_tokens(&tokens, &all, JoinSeparator::Newline);
        assert!(newline.contains('\n'));
    }

    #[test]
    fn character_granularity_splits_graphemes_and_respects_newlines() {
        let tokens = split_words("你好\nAB", SplitGranularity::Character);
        let texts: Vec<&str> = tokens.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, vec!["你", "好", "\n", "A", "B"]);
    }
}
