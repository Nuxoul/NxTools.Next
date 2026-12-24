//! Restrict local SVG to passive drawing primitives before GPUI parses it or export embeds it.
use super::{Arc, INVALID, TOO_LARGE, UNSUPPORTED, decode};

const REJECTED: &str = "不支持此 SVG 图片内容";

pub(super) fn validate(bytes: &[u8]) -> Result<(u32, u32), &'static str> {
    if bytes.len() > 512 * 1024 {
        return Err(TOO_LARGE);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| UNSUPPORTED)?;
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    if let Some(declaration) = rest.strip_prefix("<?xml ") {
        rest = declaration.split_once("?>").ok_or(INVALID)?.1;
    }
    let mut size = None;
    let mut depth = 0usize;
    let mut nodes = 0;
    while let Some((_, tag)) = rest.split_once('<') {
        if let Some(comment) = tag.strip_prefix("!--") {
            rest = comment.split_once("-->").ok_or(INVALID)?.1;
            continue;
        }
        let (tag, tail) = tag.split_once('>').ok_or(INVALID)?;
        rest = tail;
        if tag.starts_with('/') {
            depth = depth.checked_sub(1).ok_or(INVALID)?;
            continue;
        }
        nodes += 1;
        if nodes > 4096 || depth >= 32 {
            return Err(TOO_LARGE);
        }
        let open = tag.strip_suffix('/').unwrap_or(tag);
        let (name, attributes) = open.split_once(char::is_whitespace).unwrap_or((open, ""));
        if nodes == 1 {
            if name != "svg" {
                return Err(UNSUPPORTED);
            }
            size = Some(attributes_size(attributes, true)?);
        } else {
            if !matches!(
                name,
                "g" | "path"
                    | "circle"
                    | "ellipse"
                    | "rect"
                    | "line"
                    | "polyline"
                    | "polygon"
                    | "title"
                    | "desc"
                    | "text"
                    | "tspan"
                    | "defs"
                    | "linearGradient"
                    | "radialGradient"
                    | "stop"
            ) {
                return Err(REJECTED);
            }
            attributes_size(attributes, false)?;
        }
        if !tag.ends_with('/') {
            depth += 1;
        }
    }
    let (width, height) = size.ok_or(UNSUPPORTED)?;
    // gpui-pre 0.3.15 rasterizes ImageFormat::Svg at twice the logical dimensions.
    decode::canvas(width.saturating_mul(2), height.saturating_mul(2))?;
    gpui_kit::SvgRenderer::new(Arc::new(()))
        .parse_svg(bytes)
        .map_err(|_| INVALID)?;
    Ok((width, height))
}

fn attributes_size(mut attrs: &str, root: bool) -> Result<(u32, u32), &'static str> {
    let (mut width, mut height, mut view_box) = (None, None, None);
    while !attrs.trim_start().is_empty() {
        let (name, tail) = attrs.split_once('=').ok_or(INVALID)?;
        let name = name.trim();
        let tail = tail.trim_start();
        let Some(quote @ ('\'' | '"')) = tail.chars().next() else {
            return Err(INVALID);
        };
        let (value, tail) = tail[1..].split_once(quote).ok_or(INVALID)?;
        attrs = tail;
        let value = value.trim();
        if value.contains(['&', '\\', '<']) || !passive_attribute(name, value) {
            return Err(REJECTED);
        }
        if root {
            match name {
                "width" => width = Some(length(value)?),
                "height" => height = Some(length(value)?),
                "viewBox" => {
                    let mut parts = value
                        .split(|c: char| c == ',' || c.is_ascii_whitespace())
                        .filter(|part| !part.is_empty());
                    let w = parts.nth(2).ok_or(INVALID)?;
                    let h = parts.next().ok_or(INVALID)?;
                    if parts.next().is_some() {
                        return Err(INVALID);
                    }
                    view_box = Some((length(w)?, length(h)?));
                }
                _ => {}
            }
        }
    }
    if !root {
        return Ok((0, 0));
    }
    let (w, h) = view_box.unwrap_or_default();
    Ok((width.unwrap_or(w), height.unwrap_or(h)))
}

fn length(value: &str) -> Result<u32, &'static str> {
    let value = value.strip_suffix("px").unwrap_or(value);
    let length = value.parse::<f32>().map_err(|_| INVALID)?;
    if !length.is_finite() || length < 1.0 {
        return Err(INVALID);
    }
    Ok(length.ceil() as u32)
}

fn passive_attribute(name: &str, value: &str) -> bool {
    match name {
        "xmlns" => value == "http://www.w3.org/2000/svg",
        "xmlns:xlink" => value == "http://www.w3.org/1999/xlink",
        "fill" | "stroke" if value.to_ascii_lowercase().contains("url") => value
            .strip_prefix("url(#")
            .and_then(|id| id.strip_suffix(')'))
            .is_some_and(|id| {
                id.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            }),
        "id"
        | "class"
        | "role"
        | "aria-label"
        | "aria-hidden"
        | "version"
        | "viewBox"
        | "preserveAspectRatio"
        | "width"
        | "height"
        | "x"
        | "y"
        | "x1"
        | "x2"
        | "y1"
        | "y2"
        | "cx"
        | "cy"
        | "r"
        | "rx"
        | "ry"
        | "d"
        | "points"
        | "transform"
        | "opacity"
        | "color"
        | "fill"
        | "fill-opacity"
        | "fill-rule"
        | "stroke"
        | "stroke-width"
        | "stroke-linecap"
        | "stroke-linejoin"
        | "stroke-opacity"
        | "stroke-dasharray"
        | "stroke-dashoffset"
        | "stroke-miterlimit"
        | "gradientUnits"
        | "gradientTransform"
        | "stop-color"
        | "offset"
        | "stop-opacity"
        | "font-size"
        | "font-family"
        | "font-weight"
        | "text-anchor" => true,
        _ => false,
    }
}
