//! Renders parsed clipboard HTML previews as GPUI `StyledText` with WCAG 2.1 (>= 4.5:1)
//! adaptive text contrast against the current Light/Dark surface.
//!
//! Original captured HTML payloads remain completely untouched.

use gpui_kit::{
    FontStyle, FontWeight, HighlightStyle, Hsla, Rgba, StrikethroughStyle, StyledText,
    UnderlineStyle, px,
};
use nxtools_clipboard::{ParsedHtmlPreview, RgbaColor, adapt_runs_for_surface};

use crate::theme::Theme;

fn hsla_to_rgba_color(color: Hsla) -> RgbaColor {
    let rgba = Rgba::from(color);
    RgbaColor::new(rgba.r, rgba.g, rgba.b, rgba.a)
}

fn rgba_color_to_hsla(color: RgbaColor) -> Hsla {
    Hsla::from(Rgba {
        r: color.r,
        g: color.g,
        b: color.b,
        a: color.a,
    })
}

/// Converts a parsed HTML fragment into a GPUI `StyledText` adapted for `surface_bg` and `theme`.
pub(crate) fn render_adaptive_html_text(
    preview: &ParsedHtmlPreview,
    surface_bg: Hsla,
    theme: Theme,
) -> StyledText {
    let adapted = adapt_runs_for_surface(
        &preview.runs,
        hsla_to_rgba_color(surface_bg),
        hsla_to_rgba_color(theme.text.into()),
        hsla_to_rgba_color(theme.accent_text.into()),
    );
    let highlights = adapted.into_iter().map(|run| {
        let style = HighlightStyle {
            color: Some(rgba_color_to_hsla(run.color)),
            background_color: run.background_color.map(rgba_color_to_hsla),
            font_weight: run.bold.then_some(FontWeight::BOLD),
            font_style: run.italic.then_some(FontStyle::Italic),
            underline: run.underline.then(|| UnderlineStyle {
                thickness: px(1.0),
                ..Default::default()
            }),
            strikethrough: run.strikethrough.then(|| StrikethroughStyle {
                thickness: px(1.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        (run.range, style)
    });
    StyledText::new(preview.plain_text.clone()).with_highlights(highlights)
}
