//! Standalone HTML/PDF output. Pin advances with SVG textLength so a browser's
//! fallback font cannot push a subscript into the next column.

use std::fmt::Write as _;

use super::{
    layout::{self, Ink},
    parse::Expr,
};

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn advance(c: char) -> f32 {
    match c {
        'i' | 'l' | 'j' | ' ' | ',' | '.' | ':' | ';' | '|' | '′' => 0.29,
        '(' | ')' | '[' | ']' | 'f' | 't' | 'r' | '∫' => 0.4,
        'm' | 'w' | 'W' | 'M' | '∑' | '∏' | '∞' | '→' | '±' | '−' | '+' | '=' | '×' => {
            0.82
        }
        'A'..='Z' | '<' | '>' | '≤' | '≥' | '≠' => 0.68,
        '\u{2e80}'.. => 1.0,
        _ => 0.54,
    }
}

pub(super) fn render(expr: &Expr, display: bool) -> Option<String> {
    let body = layout::typeset(expr, display, |text, size| {
        let width = text.chars().map(advance).sum::<f32>() * size;
        (width, (escape(text), size, width))
    });
    if body.marks.is_empty() {
        return None;
    }
    let style = if display {
        "display:block;margin:0.7em auto;max-width:100%;height:auto;break-inside:avoid".to_owned()
    } else {
        format!("display:inline-block;vertical-align:-{:.3}em", body.below)
    };
    let mut svg = format!(
        r#"<svg role="math" aria-label="{}" style="{}" width="{:.3}em" height="{:.3}em" viewBox="0 0 {:.2} {:.2}" fill="currentColor" font-family="Cambria Math, STIX Two Math, serif">"#,
        escape(&expr.to_string()),
        style,
        body.width,
        body.height(),
        body.width * 100.0,
        body.height() * 100.0,
    );
    for (x, y, ink) in body.marks {
        let y = y + body.above;
        match ink {
            Ink::Run((text, size, width)) => write!(
                svg,
                r#"<text x="{:.2}" y="{:.2}" font-size="{:.2}" textLength="{:.2}" lengthAdjust="spacingAndGlyphs" style="white-space:pre">{text}</text>"#,
                x * 100.0, y * 100.0, size * 100.0, width * 100.0,
            ).ok()?,
            Ink::Stroke(weight, points) => {
                write!(
                    svg,
                    r#"<polyline fill="none" stroke="currentColor" stroke-width="{:.2}" points=""#,
                    weight * 100.0,
                ).ok()?;
                for (dx, dy) in points {
                    write!(svg, "{:.2},{:.2} ", (x + dx) * 100.0, (y + dy) * 100.0).ok()?;
                }
                svg.push_str("\"/>");
            }
        }
    }
    svg.push_str("</svg>");
    Some(svg)
}
