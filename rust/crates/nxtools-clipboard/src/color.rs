//! Read-only recognition of standalone color literals in clipboard text.

/// Parsed 8-bit sRGB color with alpha channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl ParsedColor {
    pub const fn has_alpha(self) -> bool {
        self.a < u8::MAX
    }

    pub fn to_hex(self) -> String {
        if self.a == u8::MAX {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    pub fn to_rgb_string(self) -> String {
        if self.a == u8::MAX {
            format!("rgb({}, {}, {})", self.r, self.g, self.b)
        } else {
            format!(
                "rgba({}, {}, {}, {})",
                self.r,
                self.g,
                self.b,
                format_alpha(f32::from(self.a) / 255.0)
            )
        }
    }
}

/// Recognize a standalone color literal without modifying the original clipboard text.
pub fn parse_color_literal(text: &str) -> Option<ParsedColor> {
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed.len() > 96
        || !trimmed.is_ascii()
        || trimmed.contains(['\n', '\r'])
    {
        return None;
    }

    if let Some(hex) = trimmed.strip_prefix('#') {
        return parse_hex(hex);
    }

    if let Some((name, rest)) = trimmed.split_once('(') {
        let body = rest.strip_suffix(')')?;
        return parse_functional(name.trim_end(), body);
    }

    if let Some(named) = parse_named_color(trimmed) {
        return Some(named);
    }

    parse_bare_rgb_triplet(trimmed)
}

fn parse_hex(hex: &str) -> Option<ParsedColor> {
    let bytes = hex.as_bytes();
    match bytes.len() {
        3 => Some(ParsedColor {
            r: expand_nibble(bytes[0])?,
            g: expand_nibble(bytes[1])?,
            b: expand_nibble(bytes[2])?,
            a: 255,
        }),
        4 => Some(ParsedColor {
            r: expand_nibble(bytes[0])?,
            g: expand_nibble(bytes[1])?,
            b: expand_nibble(bytes[2])?,
            a: expand_nibble(bytes[3])?,
        }),
        6 => Some(ParsedColor {
            r: u8::from_str_radix(&hex[0..2], 16).ok()?,
            g: u8::from_str_radix(&hex[2..4], 16).ok()?,
            b: u8::from_str_radix(&hex[4..6], 16).ok()?,
            a: 255,
        }),
        8 => Some(ParsedColor {
            r: u8::from_str_radix(&hex[0..2], 16).ok()?,
            g: u8::from_str_radix(&hex[2..4], 16).ok()?,
            b: u8::from_str_radix(&hex[4..6], 16).ok()?,
            a: u8::from_str_radix(&hex[6..8], 16).ok()?,
        }),
        _ => None,
    }
}

fn expand_nibble(byte: u8) -> Option<u8> {
    let val = match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => return None,
    };
    Some((val << 4) | val)
}

fn parse_functional(name: &str, body: &str) -> Option<ParsedColor> {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "rgb" | "rgba" => parse_rgb_fn(body),
        "hsl" | "hsla" => parse_hsl_fn(body),
        "hwb" => parse_hwb_fn(body),
        "oklch" => parse_oklch_fn(body),
        _ => None,
    }
}

/// Split CSS functional color arguments supporting either legacy comma-separated
/// syntax (`a, b, c[, alpha]`) or CSS Color 4 space/slash syntax (`a b c [/ alpha]`).
fn split_color_args(body: &str) -> Option<([&str; 3], Option<&str>)> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }

    if trimmed.contains(',') {
        if trimmed.contains('/') {
            return None;
        }
        let parts: Vec<&str> = trimmed.split(',').map(str::trim).collect();
        if parts.iter().any(|p| p.is_empty()) {
            return None;
        }
        return match parts.as_slice() {
            [a, b, c] => Some(([*a, *b, *c], None)),
            [a, b, c, alpha] => Some(([*a, *b, *c], Some(*alpha))),
            _ => None,
        };
    }

    let (channels_part, alpha_part) = if let Some((left, right)) = trimmed.split_once('/') {
        if right.contains('/') {
            return None;
        }
        let alpha = right.trim();
        if alpha.is_empty() || alpha.split_ascii_whitespace().count() != 1 {
            return None;
        }
        (left.trim(), Some(alpha))
    } else {
        (trimmed, None)
    };

    let tokens: Vec<&str> = channels_part.split_ascii_whitespace().collect();
    match (tokens.as_slice(), alpha_part) {
        ([a, b, c], alpha) => Some(([*a, *b, *c], alpha)),
        ([a, b, c, alpha], None) => Some(([*a, *b, *c], Some(*alpha))),
        _ => None,
    }
}

fn parse_rgb_fn(body: &str) -> Option<ParsedColor> {
    let ([rs, gs, bs], alpha_s) = split_color_args(body)?;
    let r = parse_rgb_channel(rs)?;
    let g = parse_rgb_channel(gs)?;
    let b = parse_rgb_channel(bs)?;
    let a = match alpha_s {
        Some(raw) => parse_alpha(raw)?,
        None => 255,
    };
    Some(ParsedColor { r, g, b, a })
}

fn parse_rgb_channel(raw: &str) -> Option<u8> {
    if let Some(pct) = raw.strip_suffix('%') {
        let v = parse_finite_f32(pct)?;
        if !(0.0..=100.0).contains(&v) {
            return None;
        }
        return Some(((v / 100.0) * 255.0).round() as u8);
    }
    let v = parse_finite_f32(raw)?;
    if !(0.0..=255.0).contains(&v) {
        return None;
    }
    Some(v.round() as u8)
}

fn parse_hsl_fn(body: &str) -> Option<ParsedColor> {
    let ([hs, ss, ls], alpha_s) = split_color_args(body)?;
    let h = parse_angle_degrees(hs)?;
    let s = parse_percent_0_100(ss, true)? / 100.0;
    let l = parse_percent_0_100(ls, true)? / 100.0;
    let a = match alpha_s {
        Some(raw) => parse_alpha(raw)?,
        None => 255,
    };
    let (r, g, b) = hsl_to_srgb(h, s, l);
    Some(ParsedColor { r, g, b, a })
}

fn parse_hwb_fn(body: &str) -> Option<ParsedColor> {
    let ([hs, ws, bs], alpha_s) = split_color_args(body)?;
    let h = parse_angle_degrees(hs)?;
    let mut w = parse_percent_0_100(ws, true)? / 100.0;
    let mut bk = parse_percent_0_100(bs, true)? / 100.0;
    if w + bk > 1.0 {
        let sum = w + bk;
        w /= sum;
        bk /= sum;
    }
    let (r0, g0, b0) = hsl_to_srgb_unit(h, 1.0, 0.5);
    let scale = 1.0 - w - bk;
    let r = to_u8(r0 * scale + w);
    let g = to_u8(g0 * scale + w);
    let b = to_u8(b0 * scale + w);
    let a = match alpha_s {
        Some(raw) => parse_alpha(raw)?,
        None => 255,
    };
    Some(ParsedColor { r, g, b, a })
}

fn parse_oklch_fn(body: &str) -> Option<ParsedColor> {
    let ([ls, cs, hs], alpha_s) = split_color_args(body)?;
    let l = if let Some(pct) = ls.strip_suffix('%') {
        let v = parse_finite_f32(pct)?;
        if !(0.0..=100.0).contains(&v) {
            return None;
        }
        v / 100.0
    } else {
        let v = parse_finite_f32(ls)?;
        if !(0.0..=1.0).contains(&v) {
            return None;
        }
        v
    };
    let c = parse_finite_f32(cs)?;
    if !(0.0..=1.0).contains(&c) {
        return None;
    }
    let h_rad = parse_angle_degrees(hs)?.to_radians();
    let a_ok = c * h_rad.cos();
    let b_ok = c * h_rad.sin();

    // Standard OKLab -> linear sRGB matrix transform.
    let l_ = l + 0.396_337_78 * a_ok + 0.215_803_76 * b_ok;
    let m_ = l - 0.105_561_346 * a_ok - 0.063_854_17 * b_ok;
    let s_ = l - 0.089_484_18 * a_ok - 1.291_485_5 * b_ok;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    let lin_r = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3;
    let lin_g = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3;
    let lin_b = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;

    let a = match alpha_s {
        Some(raw) => parse_alpha(raw)?,
        None => 255,
    };
    Some(ParsedColor {
        r: to_u8(linear_to_srgb(lin_r)),
        g: to_u8(linear_to_srgb(lin_g)),
        b: to_u8(linear_to_srgb(lin_b)),
        a,
    })
}

fn linear_to_srgb(c: f32) -> f32 {
    let clamped = c.clamp(0.0, 1.0);
    if clamped <= 0.003_130_8 {
        12.92 * clamped
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    }
}

fn parse_bare_rgb_triplet(text: &str) -> Option<ParsedColor> {
    let parts: Vec<&str> = if text.contains(',') {
        text.split(',').map(str::trim).collect()
    } else {
        text.split_ascii_whitespace().collect()
    };
    let [rs, gs, bs] = parts.as_slice() else {
        return None;
    };
    let parse_strict_u8 = |s: &str| -> Option<u8> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse::<u16>().ok().and_then(|v| u8::try_from(v).ok())
    };
    Some(ParsedColor {
        r: parse_strict_u8(rs)?,
        g: parse_strict_u8(gs)?,
        b: parse_strict_u8(bs)?,
        a: 255,
    })
}

fn parse_angle_degrees(raw: &str) -> Option<f32> {
    let lower = raw.to_ascii_lowercase();
    let deg = if let Some(v) = lower.strip_suffix("deg") {
        parse_finite_f32(v)?
    } else if let Some(v) = lower.strip_suffix("grad") {
        parse_finite_f32(v)? * 0.9
    } else if let Some(v) = lower.strip_suffix("rad") {
        parse_finite_f32(v)?.to_degrees()
    } else if let Some(v) = lower.strip_suffix("turn") {
        parse_finite_f32(v)? * 360.0
    } else {
        parse_finite_f32(&lower)?
    };
    Some(deg.rem_euclid(360.0))
}

fn parse_percent_0_100(raw: &str, allow_unitless: bool) -> Option<f32> {
    let num = if let Some(pct) = raw.strip_suffix('%') {
        parse_finite_f32(pct)?
    } else if allow_unitless {
        parse_finite_f32(raw)?
    } else {
        return None;
    };
    (0.0..=100.0).contains(&num).then_some(num)
}

fn parse_alpha(raw: &str) -> Option<u8> {
    let unit = if let Some(pct) = raw.strip_suffix('%') {
        let v = parse_finite_f32(pct)?;
        if !(0.0..=100.0).contains(&v) {
            return None;
        }
        v / 100.0
    } else {
        let v = parse_finite_f32(raw)?;
        if !(0.0..=1.0).contains(&v) {
            return None;
        }
        v
    };
    Some(to_u8(unit))
}

fn parse_finite_f32(raw: &str) -> Option<f32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let val = trimmed.parse::<f32>().ok()?;
    val.is_finite().then_some(val)
}

fn hsl_to_srgb(h_deg: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let (r, g, b) = hsl_to_srgb_unit(h_deg, s, l);
    (to_u8(r), to_u8(g), to_u8(b))
}

fn hsl_to_srgb_unit(h_deg: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h_prime = h_deg / 60.0;
    let x = c * (1.0 - (h_prime.rem_euclid(2.0) - 1.0).abs());
    let (r1, g1, b1) = if h_prime < 1.0 {
        (c, x, 0.0)
    } else if h_prime < 2.0 {
        (x, c, 0.0)
    } else if h_prime < 3.0 {
        (0.0, c, x)
    } else if h_prime < 4.0 {
        (0.0, x, c)
    } else if h_prime < 5.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    let m = l - c / 2.0;
    (r1 + m, g1 + m, b1 + m)
}

fn to_u8(unit: f32) -> u8 {
    (unit.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn format_alpha(alpha: f32) -> String {
    let rounded = (alpha * 100.0).round() / 100.0;
    let formatted = format!("{rounded:.2}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn parse_named_color(raw: &str) -> Option<ParsedColor> {
    if !raw.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let rgb = match raw.to_ascii_lowercase().as_str() {
        "transparent" => {
            return Some(ParsedColor {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            });
        }
        "black" => (0, 0, 0),
        "white" => (255, 255, 255),
        "red" => (255, 0, 0),
        "green" => (0, 128, 0),
        "lime" => (0, 255, 0),
        "blue" => (0, 0, 255),
        "yellow" => (255, 255, 0),
        "cyan" | "aqua" => (0, 255, 255),
        "magenta" | "fuchsia" => (255, 0, 255),
        "silver" => (192, 192, 192),
        "gray" | "grey" => (128, 128, 128),
        "darkgray" | "darkgrey" => (169, 169, 169),
        "lightgray" | "lightgrey" => (211, 211, 211),
        "maroon" => (128, 0, 0),
        "olive" => (128, 128, 0),
        "purple" => (128, 0, 128),
        "teal" => (0, 128, 128),
        "navy" => (0, 0, 128),
        "orange" => (255, 165, 0),
        "gold" => (255, 215, 0),
        "pink" => (255, 192, 203),
        "hotpink" => (255, 105, 180),
        "coral" => (255, 127, 80),
        "tomato" => (255, 99, 71),
        "crimson" => (220, 20, 60),
        "salmon" => (250, 128, 114),
        "brown" => (165, 42, 42),
        "chocolate" => (210, 105, 30),
        "indigo" => (75, 0, 130),
        "violet" => (238, 130, 238),
        "rebeccapurple" => (102, 51, 153),
        "turquoise" => (64, 224, 208),
        "skyblue" => (135, 206, 235),
        "steelblue" => (70, 130, 180),
        "royalblue" => (65, 105, 225),
        "dodgerblue" => (30, 144, 255),
        "forestgreen" => (34, 139, 34),
        "seagreen" => (46, 139, 87),
        "slategray" | "slategrey" => (112, 128, 144),
        "beige" => (245, 245, 220),
        "ivory" => (255, 255, 240),
        "khaki" => (240, 230, 140),
        "lavender" => (230, 230, 250),
        _ => return None,
    };
    Some(ParsedColor {
        r: rgb.0,
        g: rgb.1,
        b: rgb.2,
        a: 255,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_rgb_hsl_hwb_oklch_named_and_triplets() {
        assert_eq!(
            parse_color_literal("#09f"),
            Some(ParsedColor {
                r: 0,
                g: 153,
                b: 255,
                a: 255
            })
        );
        assert_eq!(
            parse_color_literal("#10203080"),
            Some(ParsedColor {
                r: 16,
                g: 32,
                b: 48,
                a: 128
            })
        );
        assert_eq!(
            parse_color_literal("rgb(12, 34, 56)"),
            Some(ParsedColor {
                r: 12,
                g: 34,
                b: 56,
                a: 255
            })
        );
        assert_eq!(
            parse_color_literal("rgb(12 34 56 / 50%)"),
            Some(ParsedColor {
                r: 12,
                g: 34,
                b: 56,
                a: 128
            })
        );
        assert_eq!(
            parse_color_literal("hsl(120, 100%, 50%)"),
            Some(ParsedColor {
                r: 0,
                g: 255,
                b: 0,
                a: 255
            })
        );
        assert_eq!(
            parse_color_literal("hsl(240 100 50 / 0.5)"),
            Some(ParsedColor {
                r: 0,
                g: 0,
                b: 255,
                a: 128
            })
        );
        assert_eq!(
            parse_color_literal("hwb(0 0% 0%)"),
            Some(ParsedColor {
                r: 255,
                g: 0,
                b: 0,
                a: 255
            })
        );
        let oklch = parse_color_literal("oklch(0.65 0.15 240)").expect("oklch color");
        assert_eq!(oklch.a, 255);
        assert!(oklch.b > oklch.r);
        assert_eq!(
            parse_color_literal("RebeccaPurple"),
            Some(ParsedColor {
                r: 102,
                g: 51,
                b: 153,
                a: 255
            })
        );
        assert_eq!(
            parse_color_literal("transparent"),
            Some(ParsedColor {
                r: 0,
                g: 0,
                b: 0,
                a: 0
            })
        );
        assert_eq!(
            parse_color_literal("255, 128, 0"),
            Some(ParsedColor {
                r: 255,
                g: 128,
                b: 0,
                a: 255
            })
        );
        assert_eq!(
            parse_color_literal("10 20 30"),
            Some(ParsedColor {
                r: 10,
                g: 20,
                b: 30,
                a: 255
            })
        );
    }

    #[test]
    fn rejects_invalid_or_mixed_inputs() {
        for bad in [
            "",
            " ",
            "#12",
            "#12345",
            "#zzzzzz",
            "#ff0000 note",
            "color: #ff0000",
            "rgb(256, 0, 0)",
            "rgb(-1, 0, 0)",
            "rgb(NaN 0 0)",
            "rgb(inf 0 0)",
            "rgb(1,,2,3)",
            "rgb(1 2 3);",
            "hsl(0, NaN, 50)",
            "1, 2",
            "1, 2, 3, 4",
            "1.5 2 3",
            "1, 2 3",
            "hello world",
        ] {
            assert!(parse_color_literal(bad).is_none(), "should reject: {bad}");
        }
    }
}
