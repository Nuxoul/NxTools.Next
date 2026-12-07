use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardQuickAction {
    JsonPretty,
    JsonMinify,
    TimestampToDateTime,
    DateTimeToTimestamp,
    ColorHexToRgb,
    ColorRgbToHex,
}

impl ClipboardQuickAction {
    pub const fn id(self) -> &'static str {
        match self {
            Self::JsonPretty => "json_pretty",
            Self::JsonMinify => "json_minify",
            Self::TimestampToDateTime => "timestamp_to_datetime",
            Self::DateTimeToTimestamp => "datetime_to_timestamp",
            Self::ColorHexToRgb => "color_hex_to_rgb",
            Self::ColorRgbToHex => "color_rgb_to_hex",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::JsonPretty => "格式化 JSON",
            Self::JsonMinify => "压缩 JSON",
            Self::TimestampToDateTime => "时间戳转时间",
            Self::DateTimeToTimestamp => "时间转时间戳",
            Self::ColorHexToRgb => "Hex 转 RGB",
            Self::ColorRgbToHex => "RGB 转 Hex",
        }
    }
}

pub const MAX_QUICK_ACTION_TEXT_BYTES: usize = 2 * 1024 * 1024;
const INLINE_MENU_JSON_MAX_BYTES: usize = 4_096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardQuickActionMenuItem {
    pub action: ClipboardQuickAction,
    pub label: &'static str,
    pub preview: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedClipboardQuickAction {
    pub action: ClipboardQuickAction,
    pub label: &'static str,
    pub preview: String,
    pub transformed_text: String,
}

/// Lightweight menu detector for clipboard history rows.
///
/// For truncated summary entries (`full_char_count.is_some()`), avoids running full JSON
/// deserialization on truncated slices and still exposes JSON quick actions for payloads
/// longer than the 400-character list summary up to `MAX_QUICK_ACTION_TEXT_BYTES`.
pub fn detect_text_quick_action_menu_items(
    text: &str,
    full_char_count: Option<usize>,
) -> Vec<ClipboardQuickActionMenuItem> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_QUICK_ACTION_TEXT_BYTES {
        return Vec::new();
    }
    if let Some(total_chars) = full_char_count {
        if total_chars > MAX_QUICK_ACTION_TEXT_BYTES {
            return Vec::new();
        }
        if looks_like_truncated_json_container(trimmed) {
            return vec![
                ClipboardQuickActionMenuItem {
                    action: ClipboardQuickAction::JsonPretty,
                    label: ClipboardQuickAction::JsonPretty.label(),
                    preview: None,
                },
                ClipboardQuickActionMenuItem {
                    action: ClipboardQuickAction::JsonMinify,
                    label: ClipboardQuickAction::JsonMinify.label(),
                    preview: None,
                },
            ];
        }
        return Vec::new();
    }

    let mut actions = Vec::new();
    if trimmed.len() <= INLINE_MENU_JSON_MAX_BYTES {
        if let Some(json_value) = parse_json_container(trimmed) {
            if let Ok(pretty) = serde_json::to_string_pretty(&json_value)
                && pretty != trimmed
            {
                actions.push(ClipboardQuickActionMenuItem {
                    action: ClipboardQuickAction::JsonPretty,
                    label: ClipboardQuickAction::JsonPretty.label(),
                    preview: Some(compact_preview(&pretty)),
                });
            }
            if let Ok(minified) = serde_json::to_string(&json_value)
                && minified != trimmed
                && trimmed.chars().any(char::is_whitespace)
            {
                actions.push(ClipboardQuickActionMenuItem {
                    action: ClipboardQuickAction::JsonMinify,
                    label: ClipboardQuickAction::JsonMinify.label(),
                    preview: Some(compact_preview(&minified)),
                });
            }
        }
    } else if looks_like_truncated_json_container(trimmed) {
        actions.push(ClipboardQuickActionMenuItem {
            action: ClipboardQuickAction::JsonPretty,
            label: ClipboardQuickAction::JsonPretty.label(),
            preview: None,
        });
        actions.push(ClipboardQuickActionMenuItem {
            action: ClipboardQuickAction::JsonMinify,
            label: ClipboardQuickAction::JsonMinify.label(),
            preview: None,
        });
    }

    if let Some(formatted) = unix_timestamp_to_local_datetime(trimmed) {
        actions.push(ClipboardQuickActionMenuItem {
            action: ClipboardQuickAction::TimestampToDateTime,
            label: ClipboardQuickAction::TimestampToDateTime.label(),
            preview: Some(compact_preview(&formatted)),
        });
    } else if let Some(timestamp) = local_datetime_to_unix_timestamp(trimmed) {
        actions.push(ClipboardQuickActionMenuItem {
            action: ClipboardQuickAction::DateTimeToTimestamp,
            label: ClipboardQuickAction::DateTimeToTimestamp.label(),
            preview: Some(timestamp),
        });
    }

    if let Some(rgb) = color_hex_to_rgb(trimmed) {
        actions.push(ClipboardQuickActionMenuItem {
            action: ClipboardQuickAction::ColorHexToRgb,
            label: ClipboardQuickAction::ColorHexToRgb.label(),
            preview: Some(rgb),
        });
    } else if let Some(hex) = color_rgb_to_hex(trimmed) {
        actions.push(ClipboardQuickActionMenuItem {
            action: ClipboardQuickAction::ColorRgbToHex,
            label: ClipboardQuickAction::ColorRgbToHex.label(),
            preview: Some(hex),
        });
    }

    actions
}

fn looks_like_truncated_json_container(trimmed: &str) -> bool {
    let mut bytes = trimmed.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    let next = bytes.find(|b| !b.is_ascii_whitespace());
    match (first, next) {
        (b'{', Some(b'"' | b'}')) => true,
        (b'[', Some(b'"' | b'{' | b'[' | b']' | b'-' | b't' | b'f' | b'n' | b'0'..=b'9')) => true,
        _ => false,
    }
}

pub fn detect_text_quick_actions(text: &str) -> Vec<DetectedClipboardQuickAction> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_QUICK_ACTION_TEXT_BYTES {
        return Vec::new();
    }
    let mut actions = Vec::new();

    if let Some(json_value) = parse_json_container(trimmed) {
        if let Ok(pretty) = serde_json::to_string_pretty(&json_value)
            && pretty != trimmed
        {
            actions.push(DetectedClipboardQuickAction {
                action: ClipboardQuickAction::JsonPretty,
                label: ClipboardQuickAction::JsonPretty.label(),
                preview: compact_preview(&pretty),
                transformed_text: pretty,
            });
        }
        if let Ok(minified) = serde_json::to_string(&json_value)
            && minified != trimmed
            && trimmed.chars().any(char::is_whitespace)
        {
            actions.push(DetectedClipboardQuickAction {
                action: ClipboardQuickAction::JsonMinify,
                label: ClipboardQuickAction::JsonMinify.label(),
                preview: compact_preview(&minified),
                transformed_text: minified,
            });
        }
    }

    if let Some(formatted) = unix_timestamp_to_local_datetime(trimmed) {
        actions.push(DetectedClipboardQuickAction {
            action: ClipboardQuickAction::TimestampToDateTime,
            label: ClipboardQuickAction::TimestampToDateTime.label(),
            preview: compact_preview(&formatted),
            transformed_text: formatted,
        });
    } else if let Some(timestamp) = local_datetime_to_unix_timestamp(trimmed) {
        actions.push(DetectedClipboardQuickAction {
            action: ClipboardQuickAction::DateTimeToTimestamp,
            label: ClipboardQuickAction::DateTimeToTimestamp.label(),
            preview: timestamp.clone(),
            transformed_text: timestamp,
        });
    }

    if let Some(rgb) = color_hex_to_rgb(trimmed) {
        actions.push(DetectedClipboardQuickAction {
            action: ClipboardQuickAction::ColorHexToRgb,
            label: ClipboardQuickAction::ColorHexToRgb.label(),
            preview: rgb.clone(),
            transformed_text: rgb,
        });
    } else if let Some(hex) = color_rgb_to_hex(trimmed) {
        actions.push(DetectedClipboardQuickAction {
            action: ClipboardQuickAction::ColorRgbToHex,
            label: ClipboardQuickAction::ColorRgbToHex.label(),
            preview: hex.clone(),
            transformed_text: hex,
        });
    }

    actions
}

pub fn apply_text_quick_action(text: &str, action: ClipboardQuickAction) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_QUICK_ACTION_TEXT_BYTES {
        return None;
    }
    match action {
        ClipboardQuickAction::JsonPretty => {
            let value = parse_json_container(trimmed)?;
            serde_json::to_string_pretty(&value).ok()
        }
        ClipboardQuickAction::JsonMinify => {
            let value = parse_json_container(trimmed)?;
            serde_json::to_string(&value).ok()
        }
        ClipboardQuickAction::TimestampToDateTime => unix_timestamp_to_local_datetime(trimmed),
        ClipboardQuickAction::DateTimeToTimestamp => local_datetime_to_unix_timestamp(trimmed),
        ClipboardQuickAction::ColorHexToRgb => color_hex_to_rgb(trimmed),
        ClipboardQuickAction::ColorRgbToHex => color_rgb_to_hex(trimmed),
    }
}

fn compact_preview(text: &str) -> String {
    let single_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single_line.chars();
    let preview: String = chars.by_ref().take(48).collect();
    if chars.next().is_some() {
        format!("{preview}…")
    } else {
        preview
    }
}

fn parse_json_container(trimmed: &str) -> Option<Value> {
    if !(trimmed.starts_with('{') && trimmed.ends_with('}')
        || trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        return None;
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    matches!(value, Value::Object(_) | Value::Array(_)).then_some(value)
}

fn unix_timestamp_to_local_datetime(trimmed: &str) -> Option<String> {
    if trimmed.len() < 9 || trimmed.len() > 14 {
        return None;
    }
    let digits = trimmed.strip_prefix('-').unwrap_or(trimmed);
    if digits.len() < 9 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let raw = trimmed.parse::<i64>().ok()?;
    let dt_utc = if raw.abs() >= 100_000_000_000 {
        DateTime::from_timestamp_millis(raw)?
    } else {
        DateTime::from_timestamp(raw, 0)?
    };
    let local: DateTime<Local> = dt_utc.with_timezone(&Local);
    Some(local.format("%Y-%m-%d %H:%M:%S").to_string())
}

fn local_datetime_to_unix_timestamp(trimmed: &str) -> Option<String> {
    if trimmed.len() < 10 || trimmed.len() > 40 {
        return None;
    }
    if let Ok(fixed) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(fixed.timestamp().to_string());
    }
    const FORMATS: [&str; 6] = [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y/%m/%d %H:%M:%S",
        "%Y/%m/%d %H:%M",
        "%Y-%m-%d %H:%M:%S%.f",
    ];
    for fmt in FORMATS {
        if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, fmt)
            && let Some(local) = Local
                .from_local_datetime(&naive)
                .earliest()
                .or_else(|| Local.from_local_datetime(&naive).latest())
        {
            return Some(local.timestamp().to_string());
        }
    }
    None
}

fn color_hex_to_rgb(trimmed: &str) -> Option<String> {
    let hex = trimmed.strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        3 => {
            let r = expand_hex_nibble(hex.as_bytes()[0])?;
            let g = expand_hex_nibble(hex.as_bytes()[1])?;
            let b = expand_hex_nibble(hex.as_bytes()[2])?;
            Some(format!("rgb({r}, {g}, {b})"))
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(format!("rgb({r}, {g}, {b})"))
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            if a == 255 {
                Some(format!("rgb({r}, {g}, {b})"))
            } else {
                Some(format!(
                    "rgba({r}, {g}, {b}, {})",
                    format_alpha(a as f32 / 255.0)
                ))
            }
        }
        _ => None,
    }
}

fn expand_hex_nibble(byte: u8) -> Option<u8> {
    let nibble = match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => return None,
    };
    Some((nibble << 4) | nibble)
}

fn format_alpha(alpha: f32) -> String {
    let rounded = (alpha * 100.0).round() / 100.0;
    let formatted = format!("{rounded:.2}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn color_rgb_to_hex(trimmed: &str) -> Option<String> {
    let lower = trimmed.to_ascii_lowercase();
    let (has_alpha, body) = if let Some(rest) = lower
        .strip_prefix("rgba(")
        .and_then(|s| s.strip_suffix(')'))
    {
        (true, rest)
    } else if let Some(rest) = lower.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        (false, rest)
    } else {
        return None;
    };
    let parts: Vec<&str> = body.split(',').map(str::trim).collect();
    if (!has_alpha && parts.len() != 3) || (has_alpha && parts.len() != 4) {
        return None;
    }
    let r = parse_u8_channel(parts[0])?;
    let g = parse_u8_channel(parts[1])?;
    let b = parse_u8_channel(parts[2])?;
    if !has_alpha {
        return Some(format!("#{r:02X}{g:02X}{b:02X}"));
    }
    let alpha = parse_alpha_channel(parts[3])?;
    if alpha == u8::MAX {
        Some(format!("#{r:02X}{g:02X}{b:02X}"))
    } else {
        Some(format!("#{r:02X}{g:02X}{b:02X}{alpha:02X}"))
    }
}

fn parse_u8_channel(raw: &str) -> Option<u8> {
    raw.parse::<u16>().ok().and_then(|v| u8::try_from(v).ok())
}

fn parse_alpha_channel(raw: &str) -> Option<u8> {
    let val = if let Some(pct) = raw.strip_suffix('%') {
        pct.trim().parse::<f32>().ok()? / 100.0
    } else {
        raw.parse::<f32>().ok()?
    };
    if !val.is_finite() || !(0.0..=1.0).contains(&val) {
        return None;
    }
    Some((val * 255.0).round() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_detection_and_round_trip_pretty_minify() {
        let minified = r#"{"a":[1,true],"b":2}"#;
        let detected = detect_text_quick_actions(minified);
        assert_eq!(detected.len(), 1);
        assert_eq!(detected[0].action, ClipboardQuickAction::JsonPretty);
        let pretty = apply_text_quick_action(minified, ClipboardQuickAction::JsonPretty)
            .expect("pretty-format JSON");
        assert!(pretty.contains('\n'));

        let pretty_detected = detect_text_quick_actions(&pretty);
        assert_eq!(pretty_detected.len(), 1);
        assert_eq!(pretty_detected[0].action, ClipboardQuickAction::JsonMinify);
        assert_eq!(
            apply_text_quick_action(&pretty, ClipboardQuickAction::JsonMinify)
                .expect("minify JSON"),
            minified
        );

        assert!(detect_text_quick_actions("hello world").is_empty());
        assert!(detect_text_quick_actions("{not json}").is_empty());
    }

    #[test]
    fn unix_timestamp_and_local_datetime_round_trip() {
        let secs = 1_735_689_600_i64;
        let formatted =
            apply_text_quick_action(&secs.to_string(), ClipboardQuickAction::TimestampToDateTime)
                .expect("seconds timestamp");
        assert_eq!(formatted.len(), 19);
        let back = apply_text_quick_action(&formatted, ClipboardQuickAction::DateTimeToTimestamp)
            .expect("datetime back to timestamp");
        assert_eq!(back, secs.to_string());

        let millis = secs * 1000 + 250;
        let formatted_ms = apply_text_quick_action(
            &millis.to_string(),
            ClipboardQuickAction::TimestampToDateTime,
        )
        .expect("millis timestamp");
        assert_eq!(formatted_ms, formatted);

        let rfc3339 = "2026-01-15T08:30:00Z";
        let ts = apply_text_quick_action(rfc3339, ClipboardQuickAction::DateTimeToTimestamp)
            .expect("rfc3339 timestamp");
        assert!(ts.parse::<i64>().is_ok());

        // Short integers should not trigger timestamp conversion.
        assert!(detect_text_quick_actions("12345").is_empty());
    }

    #[test]
    fn color_hex_and_rgb_conversions_are_deterministic() {
        assert_eq!(
            apply_text_quick_action("#f0a", ClipboardQuickAction::ColorHexToRgb).as_deref(),
            Some("rgb(255, 0, 170)")
        );
        assert_eq!(
            apply_text_quick_action("#1E90FF", ClipboardQuickAction::ColorHexToRgb).as_deref(),
            Some("rgb(30, 144, 255)")
        );
        assert_eq!(
            apply_text_quick_action("#1E90FF80", ClipboardQuickAction::ColorHexToRgb).as_deref(),
            Some("rgba(30, 144, 255, 0.5)")
        );
        assert_eq!(
            apply_text_quick_action("rgb(30, 144, 255)", ClipboardQuickAction::ColorRgbToHex)
                .as_deref(),
            Some("#1E90FF")
        );
        assert_eq!(
            apply_text_quick_action(
                "rgba(30, 144, 255, 0.5)",
                ClipboardQuickAction::ColorRgbToHex
            )
            .as_deref(),
            Some("#1E90FF80")
        );
        assert!(color_rgb_to_hex("rgb(300, 0, 0)").is_none());
        assert!(color_hex_to_rgb("#12345").is_none());
    }

    #[test]
    fn menu_detector_supports_truncated_long_json_and_enforces_size_cap() {
        let truncated_object = format!("{{\"items\":[{}", "\"abc\",".repeat(90));
        let hints = detect_text_quick_action_menu_items(&truncated_object, Some(2_400));
        let kinds: Vec<_> = hints.iter().map(|h| h.action).collect();
        assert_eq!(
            kinds,
            vec![
                ClipboardQuickAction::JsonPretty,
                ClipboardQuickAction::JsonMinify,
            ]
        );
        assert!(hints.iter().all(|h| h.preview.is_none()));

        assert!(
            detect_text_quick_action_menu_items(&truncated_object, Some(MAX_QUICK_ACTION_TEXT_BYTES + 1))
                .is_empty(),
            "oversized truncated text must not advertise quick actions"
        );
        let huge = format!("{{{}}}", " ".repeat(MAX_QUICK_ACTION_TEXT_BYTES + 16));
        assert!(detect_text_quick_actions(&huge).is_empty());
        assert!(apply_text_quick_action(&huge, ClipboardQuickAction::JsonPretty).is_none());
    }
}
