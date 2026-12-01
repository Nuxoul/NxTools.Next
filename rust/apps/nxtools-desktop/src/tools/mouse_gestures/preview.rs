//! Vector arrow-polyline preview & live stroke painter modeled after Quicker's GesturePreviewControl.

use gpui_kit::{
    AnyElement, Bounds, Hsla, PathBuilder, Pixels, Point, Window, canvas, hsla, point, prelude::*,
    px,
};
use nxtools_core::{normalize_gesture_pattern, normalize_hex_color};

/// Converts a `#RRGGBB` hex color string into GPUI `Hsla` with the requested alpha.
pub(crate) fn parse_hex_hsla(hex: &str, alpha: f32, fallback: Hsla) -> Hsla {
    let Some(normalized) = normalize_hex_color(hex) else {
        return fallback;
    };
    let bytes = normalized.as_bytes();
    let parse = |slice: &[u8]| -> f32 {
        std::str::from_utf8(slice)
            .ok()
            .and_then(|s| u8::from_str_radix(s, 16).ok())
            .unwrap_or(0) as f32
            / 255.0
    };
    let r = parse(&bytes[1..3]);
    let g = parse(&bytes[3..5]);
    let b = parse(&bytes[5..7]);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let l = (max + min) * 0.5;
    let s = if delta <= f32::EPSILON {
        0.0
    } else {
        delta / (1.0 - (2.0 * l - 1.0).abs()).max(f32::EPSILON)
    };
    let h = if delta <= f32::EPSILON {
        0.0
    } else if (max - r).abs() <= f32::EPSILON {
        (((g - b) / delta) % 6.0) / 6.0
    } else if (max - g).abs() <= f32::EPSILON {
        (((b - r) / delta) + 2.0) / 6.0
    } else {
        (((r - g) / delta) + 4.0) / 6.0
    };
    hsla(
        if h < 0.0 { h + 1.0 } else { h },
        s,
        l,
        alpha.clamp(0.0, 1.0),
    )
}

/// Converts a 4-direction pattern (e.g. "DR", "UD", "DRU") into clean 2D polyline vertices.
/// Reversing segments (e.g. U->D or L->R) are slightly offset orthogonally so both legs remain legible.
pub(crate) fn pattern_polyline_points(pattern: &str) -> Vec<(f32, f32)> {
    let normalized = normalize_gesture_pattern(pattern);
    if normalized.is_empty() {
        return Vec::new();
    }
    let mut pts = Vec::with_capacity(normalized.len() + 2);
    let mut x = 0.0f32;
    let mut y = 0.0f32;
    pts.push((x, y));

    let mut prev: Option<char> = None;
    for ch in normalized.chars() {
        let is_reversal = matches!(
            (prev, ch),
            (Some('U'), 'D') | (Some('D'), 'U') | (Some('L'), 'R') | (Some('R'), 'L')
        );
        if is_reversal {
            match ch {
                'U' | 'D' => x += 0.34,
                'L' | 'R' => y += 0.34,
                _ => {}
            }
            pts.push((x, y));
        }
        match ch {
            'U' => y -= 1.0,
            'D' => y += 1.0,
            'L' => x -= 1.0,
            'R' => x += 1.0,
            _ => continue,
        }
        pts.push((x, y));
        prev = Some(ch);
    }
    pts
}

/// Normalizes arbitrary 2D coordinates into the center of `bounds` with uniform aspect-preserving scaling.
pub(crate) fn fit_points_to_bounds(
    points: &[(f32, f32)],
    bounds: Bounds<Pixels>,
    padding: f32,
) -> Vec<Point<Pixels>> {
    if points.is_empty() {
        return Vec::new();
    }
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &(x, y) in points {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }

    let box_w = (f32::from(bounds.size.width) - padding * 2.0).max(4.0);
    let box_h = (f32::from(bounds.size.height) - padding * 2.0).max(4.0);
    let span_x = max_x - min_x;
    let span_y = max_y - min_y;
    let span = span_x.max(span_y);
    let scale = if span > 1e-3 {
        box_w.min(box_h) / span
    } else {
        1.0
    };
    let cx = f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5;
    let cy = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
    let mid_x = (min_x + max_x) * 0.5;
    let mid_y = (min_y + max_y) * 0.5;

    points
        .iter()
        .map(|&(x, y)| point(px(cx + (x - mid_x) * scale), px(cy + (y - mid_y) * scale)))
        .collect()
}

/// Paints a smooth stroke polyline with an optional start dot and crisp end arrowhead.
pub(crate) fn paint_arrow_polyline(
    window: &mut Window,
    points: &[Point<Pixels>],
    color: Hsla,
    stroke_width: f32,
    draw_start_dot: bool,
    draw_arrowhead: bool,
) {
    if points.len() < 2 {
        return;
    }

    let mut stroke = PathBuilder::stroke(px(stroke_width));
    stroke.move_to(points[0]);
    for &pt in &points[1..] {
        stroke.line_to(pt);
    }
    if let Ok(path) = stroke.build() {
        window.paint_path(path, color);
    }

    if draw_start_dot {
        paint_dot(window, points[0], (stroke_width * 0.85).max(2.6), color);
    }

    if draw_arrowhead {
        let tip = points[points.len() - 1];
        // Find the last non-degenerate direction vector for the arrowhead.
        let mut dir = None;
        for prev in points[..points.len() - 1].iter().rev() {
            let dx = f32::from(tip.x) - f32::from(prev.x);
            let dy = f32::from(tip.y) - f32::from(prev.y);
            let len = (dx * dx + dy * dy).sqrt();
            if len > 1.0 {
                dir = Some((dx / len, dy / len));
                break;
            }
        }
        if let Some((ux, uy)) = dir {
            let head_len = (stroke_width * 3.1).clamp(7.0, 14.0);
            let head_half_w = head_len * 0.52;
            let base_x = f32::from(tip.x) - ux * head_len;
            let base_y = f32::from(tip.y) - uy * head_len;
            let perp_x = -uy * head_half_w;
            let perp_y = ux * head_half_w;

            let mut arrow = PathBuilder::fill();
            arrow.move_to(tip);
            arrow.line_to(point(px(base_x + perp_x), px(base_y + perp_y)));
            arrow.line_to(point(px(base_x - perp_x), px(base_y - perp_y)));
            arrow.close();
            if let Ok(path) = arrow.build() {
                window.paint_path(path, color);
            }
        }
    }
}

pub(crate) fn paint_dot(window: &mut Window, center: Point<Pixels>, radius: f32, color: Hsla) {
    let cx = f32::from(center.x);
    let cy = f32::from(center.y);
    let mut builder = PathBuilder::fill();
    const SEGMENTS: usize = 12;
    for i in 0..SEGMENTS {
        let angle = std::f32::consts::TAU * (i as f32) / (SEGMENTS as f32);
        let pt = point(px(cx + radius * angle.cos()), px(cy + radius * angle.sin()));
        if i == 0 {
            builder.move_to(pt);
        } else {
            builder.line_to(pt);
        }
    }
    builder.close();
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// Renders a normalized arrow-polyline thumbnail for any 4-direction gesture pattern.
pub(crate) fn gesture_preview_canvas(
    pattern: String,
    color: Hsla,
    stroke_width: f32,
) -> AnyElement {
    let raw_points = pattern_polyline_points(&pattern);
    render_fitted_preview_canvas(raw_points, color, stroke_width)
}

/// Renders either a custom freeform stroke template (`custom_points`) or a 4-direction polyline.
pub(crate) fn binding_preview_canvas(
    pattern: String,
    custom_points: Vec<[i16; 2]>,
    color: Hsla,
    stroke_width: f32,
) -> AnyElement {
    let raw_points: Vec<(f32, f32)> = if !custom_points.is_empty() {
        custom_points
            .into_iter()
            .map(|[x, y]| (f32::from(x), f32::from(y)))
            .collect()
    } else {
        pattern_polyline_points(&pattern)
    };
    render_fitted_preview_canvas(raw_points, color, stroke_width)
}

fn render_fitted_preview_canvas(
    raw_points: Vec<(f32, f32)>,
    color: Hsla,
    stroke_width: f32,
) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            if raw_points.len() < 2 {
                return;
            }
            let pad = (f32::from(bounds.size.width).min(f32::from(bounds.size.height)) * 0.18)
                .clamp(6.0, 14.0);
            let fitted = fit_points_to_bounds(&raw_points, bounds, pad);
            paint_arrow_polyline(window, &fitted, color, stroke_width, true, true);
        },
    )
    .size_full()
    .into_any_element()
}

/// Renders raw mouse stroke coordinates directly inside the interactive left-drag drawing pad.
pub(crate) fn live_pad_stroke_canvas(
    points: Vec<(f32, f32)>,
    color: Hsla,
    stroke_width: f32,
) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            if points.len() < 2 {
                return;
            }
            let mapped: Vec<Point<Pixels>> = points
                .iter()
                .map(|&(x, y)| point(bounds.origin.x + px(x), bounds.origin.y + px(y)))
                .collect();
            paint_arrow_polyline(window, &mapped, color, stroke_width, true, true);
        },
    )
    .size_full()
    .into_any_element()
}
