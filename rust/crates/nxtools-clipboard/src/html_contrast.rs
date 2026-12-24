//! Local-only HTML fragment preview parser with WCAG 2.1 adaptive foreground contrast.
//!
//! Adapted from QcClip (`src/ui/html.rs` & `src/ui/theme/background_image.rs::contrast`):
//! adjusts only rendered text colors against the active Light/Dark card surface while
//! leaving stored clipboard HTML payloads completely untouched. Never fetches remote assets.

use std::ops::Range;

use crate::color::parse_color_literal;

pub const MIN_CONTRAST_RATIO: f32 = 4.5;
const MAX_PARSE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RgbaColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl RgbaColor {
    pub const BLACK: Self = Self {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    pub const WHITE: Self = Self {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn opaque(self) -> Self {
        Self { a: 1.0, ..self }
    }

    pub fn blend_over(self, background: Self) -> Self {
        let a = self.a.clamp(0.0, 1.0);
        let bg_a = background.a.clamp(0.0, 1.0);
        let out_a = a + bg_a * (1.0 - a);
        if out_a <= 1e-6 {
            return Self::new(0.0, 0.0, 0.0, 0.0);
        }
        Self {
            r: (self.r * a + background.r * bg_a * (1.0 - a)) / out_a,
            g: (self.g * a + background.g * bg_a * (1.0 - a)) / out_a,
            b: (self.b * a + background.b * bg_a * (1.0 - a)) / out_a,
            a: out_a,
        }
    }

    pub fn relative_luminance(self) -> f32 {
        fn linearize(channel: f32) -> f32 {
            let v = channel.clamp(0.0, 1.0);
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linearize(self.r) + 0.7152 * linearize(self.g) + 0.0722 * linearize(self.b)
    }

    pub fn to_hsla(self) -> HslaColor {
        let r = self.r.clamp(0.0, 1.0);
        let g = self.g.clamp(0.0, 1.0);
        let b = self.b.clamp(0.0, 1.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        let l = (max + min) * 0.5;
        let s = if delta <= 1e-6 {
            0.0
        } else {
            delta / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6)
        };
        let h = if delta <= 1e-6 {
            0.0
        } else if (max - r).abs() <= 1e-6 {
            (((g - b) / delta) % 6.0 + 6.0) % 6.0 / 6.0
        } else if (max - g).abs() <= 1e-6 {
            (((b - r) / delta) + 2.0) / 6.0
        } else {
            (((r - g) / delta) + 4.0) / 6.0
        };
        HslaColor {
            h: h.rem_euclid(1.0),
            s: s.clamp(0.0, 1.0),
            l: l.clamp(0.0, 1.0),
            a: self.a.clamp(0.0, 1.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HslaColor {
    pub h: f32,
    pub s: f32,
    pub l: f32,
    pub a: f32,
}

impl HslaColor {
    pub fn to_rgba(self) -> RgbaColor {
        let h = self.h.rem_euclid(1.0);
        let s = self.s.clamp(0.0, 1.0);
        let l = self.l.clamp(0.0, 1.0);
        let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let hp = h * 6.0;
        let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
        let (r1, g1, b1) = match hp as u8 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = l - c * 0.5;
        RgbaColor {
            r: (r1 + m).clamp(0.0, 1.0),
            g: (g1 + m).clamp(0.0, 1.0),
            b: (b1 + m).clamp(0.0, 1.0),
            a: self.a.clamp(0.0, 1.0),
        }
    }
}

/// WCAG 2.1 contrast ratio in `1.0..=21.0`.
pub fn contrast_ratio(a: RgbaColor, b: RgbaColor) -> f32 {
    let la = a.relative_luminance();
    let lb = b.relative_luminance();
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Adjust `color` so it achieves at least WCAG AA (`4.5:1`) contrast against `background`.
/// Preserves chromatic hue via 8-step HSL lightness binary search (matching QcClip `HtmlColors::readable_color`).
pub fn readable_foreground_color(
    color: RgbaColor,
    background: RgbaColor,
    fallback_foreground: RgbaColor,
) -> RgbaColor {
    let bg = background.opaque();
    let visible = color.blend_over(bg);
    if contrast_ratio(visible, bg) >= MIN_CONTRAST_RATIO {
        return visible;
    }
    let hsla = color.to_hsla();
    let fallback = fallback_foreground.blend_over(bg);
    if hsla.s <= 0.01 && contrast_ratio(fallback, bg) >= MIN_CONTRAST_RATIO {
        return fallback;
    }
    let mut readable = if contrast_ratio(RgbaColor::BLACK, bg) >= MIN_CONTRAST_RATIO {
        RgbaColor::BLACK.to_hsla()
    } else {
        RgbaColor::WHITE.to_hsla()
    };
    if hsla.s > 0.01 {
        let mut low_contrast_l = hsla.l;
        for _ in 0..8 {
            let candidate = HslaColor {
                l: (low_contrast_l + readable.l) * 0.5,
                a: 1.0,
                ..hsla
            };
            if contrast_ratio(candidate.to_rgba(), bg) >= MIN_CONTRAST_RATIO {
                readable = candidate;
            } else {
                low_contrast_l = candidate.l;
            }
        }
    }
    readable.to_rgba()
}

/// Extract the HTML fragment from Windows `CF_HTML` clipboard payload or raw HTML text.
/// Handles payloads truncated before `<!--EndFragment-->` / `EndFragment:` without leaking
/// raw `CF_HTML` metadata headers into preview text.
pub fn extract_cf_html_fragment(raw: &str) -> &str {
    if let Some(start_marker) = raw.find("<!--StartFragment-->") {
        let start = start_marker + "<!--StartFragment-->".len();
        if let Some(end_marker) = raw[start..].find("<!--EndFragment-->") {
            return &raw[start..start + end_marker];
        }
        return &raw[start..];
    }
    let mut start_frag: Option<usize> = None;
    let mut end_frag: Option<usize> = None;
    let mut start_html: Option<usize> = None;
    for line in raw.lines().take(12) {
        if let Some(v) = line.strip_prefix("StartFragment:") {
            start_frag = v.trim().parse::<usize>().ok();
        } else if let Some(v) = line.strip_prefix("EndFragment:") {
            end_frag = v.trim().parse::<usize>().ok();
        } else if let Some(v) = line.strip_prefix("StartHTML:") {
            start_html = v.trim().parse::<usize>().ok();
        }
    }
    if let Some(start) = start_frag
        && start <= raw.len()
        && raw.is_char_boundary(start)
    {
        if let Some(end) = end_frag
            && start <= end
            && end <= raw.len()
            && raw.is_char_boundary(end)
        {
            return &raw[start..end];
        }
        return &raw[start..];
    }
    if let Some(start) = start_html
        && start <= raw.len()
        && raw.is_char_boundary(start)
    {
        return &raw[start..];
    }
    raw
}

#[derive(Debug, Clone, PartialEq)]
pub struct StyledHtmlRun {
    pub range: Range<usize>,
    pub color: Option<RgbaColor>,
    pub background_color: Option<RgbaColor>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub is_link: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedHtmlPreview {
    pub plain_text: String,
    pub runs: Vec<StyledHtmlRun>,
    pub has_rich_formatting: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AdaptedHtmlRun {
    pub range: Range<usize>,
    pub color: RgbaColor,
    pub background_color: Option<RgbaColor>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
}

#[derive(Clone, Copy, Default)]
struct ActiveStyle {
    color: Option<RgbaColor>,
    background_color: Option<RgbaColor>,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    is_link: bool,
    preserve_whitespace: bool,
}

impl ActiveStyle {
    fn has_formatting(self) -> bool {
        self.color.is_some()
            || self.background_color.is_some()
            || self.bold
            || self.italic
            || self.underline
            || self.strikethrough
            || self.is_link
    }
}

/// Parse a local HTML fragment into normalized plain text + inline style runs.
pub fn parse_html_preview(raw_html: &str, max_chars: usize) -> Option<ParsedHtmlPreview> {
    let fragment = extract_cf_html_fragment(raw_html);
    let capped = if fragment.len() > MAX_PARSE_BYTES {
        let mut end = MAX_PARSE_BYTES;
        while end > 0 && !fragment.is_char_boundary(end) {
            end -= 1;
        }
        &fragment[..end]
    } else {
        fragment
    };

    let mut plain_text = String::new();
    let mut runs: Vec<StyledHtmlRun> = Vec::new();
    let mut stack: Vec<(String, ActiveStyle)> = Vec::new();
    let mut current = ActiveStyle::default();
    let mut ignored_depth: usize = 0;
    let mut char_count = 0usize;
    let mut has_rich_formatting = false;

    let bytes = capped.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() && char_count < max_chars {
        if bytes[pos] == b'<' {
            // Skip HTML comments <!-- ... -->
            if capped[pos..].starts_with("<!--") {
                if let Some(end) = capped[pos + 4..].find("-->") {
                    pos = pos + 4 + end + 3;
                    continue;
                }
                break;
            }
            let Some(close_rel) = find_tag_end(&capped[pos + 1..]) else {
                break;
            };
            let tag_inner = &capped[pos + 1..pos + 1 + close_rel];
            pos = pos + 1 + close_rel + 1;
            let trimmed = tag_inner.trim();
            if trimmed.is_empty() || trimmed.starts_with('!') || trimmed.starts_with('?') {
                continue;
            }
            if let Some(closing) = trimmed.strip_prefix('/') {
                let name = closing
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if is_ignored_tag(&name) {
                    ignored_depth = ignored_depth.saturating_sub(1);
                    continue;
                }
                if ignored_depth == 0 && is_block_tag(&name) {
                    push_line_break(&mut plain_text, &mut char_count, &mut runs);
                }
                if let Some(idx) = stack.iter().rposition(|(tag, _)| *tag == name) {
                    stack.truncate(idx);
                    current = stack.last().map(|(_, s)| *s).unwrap_or_default();
                }
                continue;
            }
            let self_closing = trimmed.ends_with('/');
            let body = trimmed.trim_end_matches('/').trim();
            let (raw_name, attrs) = match body.find(|ch: char| ch.is_whitespace()) {
                Some(idx) => (&body[..idx], &body[idx..]),
                None => (body, ""),
            };
            let name = raw_name.to_ascii_lowercase();
            if is_ignored_tag(&name) {
                if !self_closing {
                    ignored_depth += 1;
                }
                continue;
            }
            if ignored_depth > 0 {
                continue;
            }
            if name == "br" {
                push_line_break(&mut plain_text, &mut char_count, &mut runs);
                continue;
            }
            if is_block_tag(&name) {
                push_line_break(&mut plain_text, &mut char_count, &mut runs);
            }
            let next_style = apply_element_style(current, &name, attrs);
            if !self_closing && !is_void_tag(&name) {
                stack.push((name, next_style));
                current = next_style;
            }
        } else {
            let next_tag = capped[pos..]
                .find('<')
                .map(|rel| pos + rel)
                .unwrap_or(capped.len());
            let raw_text = &capped[pos..next_tag];
            pos = next_tag;
            if ignored_depth > 0 {
                continue;
            }
            let decoded = unescape_html_entities(raw_text);
            let run_start = plain_text.len();
            for ch in decoded.chars() {
                if char_count >= max_chars {
                    break;
                }
                if !current.preserve_whitespace && ch.is_whitespace() {
                    if !plain_text.is_empty()
                        && !plain_text.ends_with(' ')
                        && !plain_text.ends_with('\n')
                    {
                        plain_text.push(' ');
                        char_count += 1;
                    }
                } else {
                    plain_text.push(ch);
                    char_count += 1;
                }
            }
            let run_end = plain_text.len();
            if run_end > run_start && current.has_formatting() {
                has_rich_formatting = true;
                runs.push(StyledHtmlRun {
                    range: run_start..run_end,
                    color: current.color,
                    background_color: current.background_color,
                    bold: current.bold,
                    italic: current.italic,
                    underline: current.underline,
                    strikethrough: current.strikethrough,
                    is_link: current.is_link,
                });
            }
        }
    }

    let trimmed_end = plain_text.trim_end().len();
    plain_text.truncate(trimmed_end);
    if plain_text.trim().is_empty() {
        return None;
    }
    let trimmed_start = plain_text.len() - plain_text.trim_start().len();
    if trimmed_start > 0 {
        plain_text = plain_text[trimmed_start..].to_owned();
        for run in &mut runs {
            run.range.start = run.range.start.saturating_sub(trimmed_start);
            run.range.end = run.range.end.saturating_sub(trimmed_start);
        }
    }
    let text_len = plain_text.len();
    runs.retain_mut(|run| {
        run.range.end = run.range.end.min(text_len);
        run.range.start < run.range.end
    });

    Some(ParsedHtmlPreview {
        plain_text,
        runs,
        has_rich_formatting,
    })
}

/// Adapt parsed HTML runs onto a target UI surface while guaranteeing WCAG >= 4.5:1 text readability.
pub fn adapt_runs_for_surface(
    runs: &[StyledHtmlRun],
    surface_bg: RgbaColor,
    surface_fg: RgbaColor,
    link_color: RgbaColor,
) -> Vec<AdaptedHtmlRun> {
    let opaque_surface = surface_bg.opaque();
    runs.iter()
        .map(|run| {
            let effective_bg = run
                .background_color
                .filter(|bg| bg.a > 0.01)
                .map(|bg| bg.blend_over(opaque_surface));
            let contrast_bg = effective_bg.unwrap_or(opaque_surface);
            let desired_fg = run
                .color
                .or_else(|| run.is_link.then_some(link_color))
                .unwrap_or(surface_fg);
            let adapted_fg = readable_foreground_color(desired_fg, contrast_bg, surface_fg);
            AdaptedHtmlRun {
                range: run.range.clone(),
                color: adapted_fg,
                background_color: effective_bg,
                bold: run.bold,
                italic: run.italic,
                underline: run.underline || run.is_link,
                strikethrough: run.strikethrough,
            }
        })
        .collect()
}

fn find_tag_end(slice: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (idx, b) in slice.bytes().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(idx),
            None => {}
        }
    }
    None
}

fn is_ignored_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "style" | "head" | "title" | "meta" | "link" | "noscript"
    )
}

fn is_void_tag(tag: &str) -> bool {
    matches!(tag, "br" | "hr" | "img" | "input" | "meta" | "link" | "wbr")
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "pre"
    )
}

fn push_line_break(plain_text: &mut String, char_count: &mut usize, runs: &mut Vec<StyledHtmlRun>) {
    let mut popped = false;
    while plain_text.ends_with(' ') {
        plain_text.pop();
        *char_count = char_count.saturating_sub(1);
        popped = true;
    }
    if popped {
        let len = plain_text.len();
        while let Some(last) = runs.last_mut() {
            if last.range.end <= len {
                break;
            }
            last.range.end = len;
            if last.range.start >= last.range.end {
                runs.pop();
            } else {
                break;
            }
        }
    }
    if !plain_text.is_empty() && !plain_text.ends_with('\n') {
        plain_text.push('\n');
        *char_count += 1;
    }
}

fn apply_element_style(parent: ActiveStyle, tag: &str, attrs: &str) -> ActiveStyle {
    let mut style = parent;
    match tag {
        "b" | "strong" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => style.bold = true,
        "i" | "em" => style.italic = true,
        "u" => style.underline = true,
        "s" | "del" | "strike" => style.strikethrough = true,
        "a" => style.is_link = true,
        "pre" => style.preserve_whitespace = true,
        "mark" => style.background_color = Some(RgbaColor::new(1.0, 0.92, 0.23, 0.45)),
        "font" => {
            if let Some(color_attr) = extract_attr(attrs, "color")
                && let Some(color) = parse_css_color(&color_attr)
            {
                style.color = Some(color);
            }
        }
        _ => {}
    }
    if let Some(css) = extract_attr(attrs, "style") {
        for decl in css.split(';') {
            let Some((prop, val)) = decl.split_once(':') else {
                continue;
            };
            let prop = prop.trim().to_ascii_lowercase();
            let val = val.trim().trim_end_matches("!important").trim();
            match prop.as_str() {
                "color" => {
                    if let Some(c) = parse_css_color(val) {
                        style.color = Some(c);
                    }
                }
                "background-color" | "background" => {
                    let token = val.split_whitespace().next().unwrap_or(val);
                    if token.eq_ignore_ascii_case("transparent") {
                        style.background_color = None;
                    } else if let Some(bg) = parse_css_color(val).or_else(|| parse_css_color(token))
                    {
                        style.background_color =
                            Some(if let Some(prev) = parent.background_color {
                                bg.blend_over(prev)
                            } else {
                                bg
                            });
                    }
                }
                "font-weight" => {
                    let lower = val.to_ascii_lowercase();
                    if lower == "bold" || lower == "bolder" {
                        style.bold = true;
                    } else if let Ok(weight) = lower.parse::<u16>() {
                        style.bold = weight >= 600;
                    } else if lower == "normal" {
                        style.bold = false;
                    }
                }
                "font-style" => {
                    let lower = val.to_ascii_lowercase();
                    style.italic = lower == "italic" || lower == "oblique";
                }
                "text-decoration" | "text-decoration-line" => {
                    let lower = val.to_ascii_lowercase();
                    if lower.contains("underline") {
                        style.underline = true;
                    }
                    if lower.contains("line-through") {
                        style.strikethrough = true;
                    }
                }
                _ => {}
            }
        }
    }
    style
}

fn parse_css_color(value: &str) -> Option<RgbaColor> {
    let parsed = parse_color_literal(value.trim())?;
    Some(RgbaColor::new(
        f32::from(parsed.r) / 255.0,
        f32::from(parsed.g) / 255.0,
        f32::from(parsed.b) / 255.0,
        f32::from(parsed.a) / 255.0,
    ))
}

fn extract_attr(attrs: &str, name: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let key = &attrs[key_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let val = if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            i += 1;
            let val_start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let slice = &attrs[val_start..i];
            if i < bytes.len() {
                i += 1;
            }
            slice
        } else {
            let val_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            &attrs[val_start..i]
        };
        if key.eq_ignore_ascii_case(name) {
            return Some(unescape_html_entities(val));
        }
    }
    None
}

fn unescape_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp + 1..];
        if let Some(semi) = rest.find(';') {
            let entity = &rest[..semi];
            let replacement = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                "nbsp" => Some(' '),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = replacement {
                out.push(ch);
                rest = &rest[semi + 1..];
                continue;
            }
        }
        out.push('&');
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_text_on_dark_surface_is_lifted_to_wcag_aa_while_light_text_on_light_is_darkened() {
        let dark_bg = RgbaColor::new(0.10, 0.10, 0.12, 1.0);
        let dark_fg = RgbaColor::new(0.95, 0.95, 0.96, 1.0);
        let light_bg = RgbaColor::new(0.98, 0.98, 0.99, 1.0);
        let light_fg = RgbaColor::new(0.10, 0.10, 0.12, 1.0);

        let dark_text = RgbaColor::new(0.08, 0.08, 0.08, 1.0);
        let adapted_on_dark = readable_foreground_color(dark_text, dark_bg, dark_fg);
        assert!(contrast_ratio(adapted_on_dark, dark_bg) >= MIN_CONTRAST_RATIO);

        let white_text = RgbaColor::new(0.97, 0.97, 0.97, 1.0);
        let adapted_on_light = readable_foreground_color(white_text, light_bg, light_fg);
        assert!(contrast_ratio(adapted_on_light, light_bg) >= MIN_CONTRAST_RATIO);
    }

    #[test]
    fn truncated_cf_html_and_trailing_spaces_before_cjk_keep_clean_utf8_runs() {
        let truncated = "Version:0.9\r\nStartHTML:00000097\r\nEndHTML:00999999\r\nStartFragment:00000120\r\nEndFragment:00999999\r\n<html><body><!--StartFragment--><b>Hello truncated</b>";
        let frag = extract_cf_html_fragment(truncated);
        assert!(
            !frag.contains("StartHTML:"),
            "must not leak CF_HTML header: {frag}"
        );
        assert!(frag.contains("Hello truncated"));

        let parsed = parse_html_preview("<pre><b>a   </b></pre><p><i>你好世界</i></p>", 200)
            .expect("parse pre + cjk");
        for run in &parsed.runs {
            assert!(parsed.plain_text.is_char_boundary(run.range.start));
            assert!(parsed.plain_text.is_char_boundary(run.range.end));
            assert!(run.range.start < run.range.end);
        }
        for pair in parsed.runs.windows(2) {
            assert!(
                pair[0].range.end <= pair[1].range.start,
                "runs must not overlap: {:?}",
                parsed.runs
            );
        }
    }

    #[test]
    fn chromatic_link_keeps_hue_when_lifting_contrast() {
        let dark_bg = RgbaColor::new(0.08, 0.08, 0.10, 1.0);
        let dark_blue = RgbaColor::new(0.05, 0.15, 0.55, 1.0);
        let orig_hue = dark_blue.to_hsla().h;
        let adapted = readable_foreground_color(dark_blue, dark_bg, RgbaColor::WHITE);
        assert!(contrast_ratio(adapted, dark_bg) >= MIN_CONTRAST_RATIO);
        let adapted_hue = adapted.to_hsla().h;
        assert!((adapted_hue - orig_hue).abs() < 0.03);
    }

    #[test]
    fn parses_cf_html_fragment_with_dark_bg_and_adapts_without_mutating_source() {
        let cf_html = "Version:0.9\r\nStartHTML:000000\r\n<!--StartFragment--><div style=\"background-color:#111111;color:#eeeeee\"><b>Dark</b> <span style=\"color:#111111\">Hidden</span></div><script>alert(1)</script><!--EndFragment-->";
        let parsed = parse_html_preview(cf_html, 400).expect("parsed html");
        assert_eq!(parsed.plain_text, "Dark Hidden");
        assert!(parsed.has_rich_formatting);
        assert!(!parsed.plain_text.contains("alert"));
        let adapted = adapt_runs_for_surface(
            &parsed.runs,
            RgbaColor::WHITE,
            RgbaColor::BLACK,
            RgbaColor::new(0.15, 0.45, 0.95, 1.0),
        );
        assert!(!adapted.is_empty());
        for run in &adapted {
            let bg = run.background_color.unwrap_or(RgbaColor::WHITE);
            assert!(contrast_ratio(run.color, bg) >= MIN_CONTRAST_RATIO);
        }
    }
}
