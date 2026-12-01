//! Durable configuration for standalone mouse gestures under Other Tools.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MIN_THRESHOLD_DIP: u32 = 8;
pub const MAX_THRESHOLD_DIP: u32 = 64;
pub const DEFAULT_THRESHOLD_DIP: u32 = 16;

pub const MIN_SEGMENT_DIP: u32 = 14;
pub const MAX_SEGMENT_DIP: u32 = 120;
pub const DEFAULT_SEGMENT_DIP: u32 = 28;

pub const MIN_STROKE_WIDTH: u16 = 2;
pub const MAX_STROKE_WIDTH: u16 = 12;
pub const DEFAULT_STROKE_WIDTH: u16 = 4;

pub const DEFAULT_VALID_STROKE_COLOR: &str = "#2563EB";
pub const DEFAULT_INVALID_STROKE_COLOR: &str = "#9CA3AF";

pub const MAX_PATTERN_LEN: usize = 4;
pub const CUSTOM_STROKE_SAMPLES: usize = 32;
pub const DEFAULT_CUSTOM_MATCH_THRESHOLD: f32 = 0.72;
pub const MAX_EXCLUDED_PROCESSES: usize = 256;
pub const MAX_APP_PROFILES: usize = 256;
pub const MAX_BINDINGS: usize = 64;

const CANONICAL_MODIFIERS: [&str; 4] = ["Ctrl", "Alt", "Shift", "Win"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GestureTriggerButton {
    #[default]
    Right,
    Middle,
    X1,
    X2,
}

impl GestureTriggerButton {
    pub const ALL: [Self; 4] = [Self::Right, Self::Middle, Self::X1, Self::X2];

    pub fn label(self) -> &'static str {
        match self {
            Self::Right => "鼠标右键",
            Self::Middle => "鼠标中键",
            Self::X1 => "侧键后退 (X1)",
            Self::X2 => "侧键前进 (X2)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresetGestureTemplate {
    pub pattern: &'static str,
    pub label: &'static str,
}

pub const PRESET_GESTURE_TEMPLATES: [PresetGestureTemplate; 18] = [
    PresetGestureTemplate {
        pattern: "L",
        label: "向左",
    },
    PresetGestureTemplate {
        pattern: "R",
        label: "向右",
    },
    PresetGestureTemplate {
        pattern: "U",
        label: "向上",
    },
    PresetGestureTemplate {
        pattern: "D",
        label: "向下",
    },
    PresetGestureTemplate {
        pattern: "DR",
        label: "下右",
    },
    PresetGestureTemplate {
        pattern: "DL",
        label: "下左",
    },
    PresetGestureTemplate {
        pattern: "UR",
        label: "上右",
    },
    PresetGestureTemplate {
        pattern: "UL",
        label: "上左",
    },
    PresetGestureTemplate {
        pattern: "LU",
        label: "左上",
    },
    PresetGestureTemplate {
        pattern: "LD",
        label: "左下",
    },
    PresetGestureTemplate {
        pattern: "RU",
        label: "右上",
    },
    PresetGestureTemplate {
        pattern: "RD",
        label: "右下",
    },
    PresetGestureTemplate {
        pattern: "UD",
        label: "上下",
    },
    PresetGestureTemplate {
        pattern: "DU",
        label: "下上",
    },
    PresetGestureTemplate {
        pattern: "LR",
        label: "左右",
    },
    PresetGestureTemplate {
        pattern: "RL",
        label: "右左",
    },
    PresetGestureTemplate {
        pattern: "DRU",
        label: "下右上 (U形)",
    },
    PresetGestureTemplate {
        pattern: "ULD",
        label: "上左下",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GestureWindowOperation {
    ToggleMaximize,
    Minimize,
    Close,
    ToggleTopmost,
}

impl GestureWindowOperation {
    pub const ALL: [Self; 4] = [
        Self::ToggleMaximize,
        Self::Minimize,
        Self::Close,
        Self::ToggleTopmost,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ToggleMaximize => "最大化 / 还原窗口",
            Self::Minimize => "最小化窗口",
            Self::Close => "关闭当前窗口",
            Self::ToggleTopmost => "切换窗口置顶",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GestureBuiltinAction {
    OpenClipboard,
    OpenQuickLaunch,
    OpenMainWindow,
}

impl GestureBuiltinAction {
    pub const ALL: [Self; 3] = [
        Self::OpenClipboard,
        Self::OpenQuickLaunch,
        Self::OpenMainWindow,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::OpenClipboard => "打开剪贴板",
            Self::OpenQuickLaunch => "打开速启",
            Self::OpenMainWindow => "打开主窗口",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GestureAction {
    Shortcut {
        #[serde(default)]
        modifiers: Vec<String>,
        key: String,
        #[serde(default)]
        display: String,
    },
    WindowOperation {
        operation: GestureWindowOperation,
    },
    Builtin {
        action: GestureBuiltinAction,
    },
    OpenTarget {
        target: String,
    },
}

impl GestureAction {
    pub fn shortcut(modifiers: &[&str], key: &str) -> Self {
        let normalized_mods = canonicalize_modifiers(modifiers.iter().copied());
        let normalized_key = normalize_shortcut_key(key).unwrap_or_else(|| key.trim().to_owned());
        let display = format_shortcut_display(&normalized_mods, &normalized_key);
        Self::Shortcut {
            modifiers: normalized_mods,
            key: normalized_key,
            display,
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Shortcut {
                modifiers,
                key,
                display,
            } => {
                if display.trim().is_empty() {
                    format_shortcut_display(modifiers, key)
                } else {
                    display.clone()
                }
            }
            Self::WindowOperation { operation } => operation.label().to_owned(),
            Self::Builtin { action } => action.label().to_owned(),
            Self::OpenTarget { target } => target.clone(),
        }
    }

    pub fn normalize(&mut self) {
        match self {
            Self::Shortcut {
                modifiers,
                key,
                display,
            } => {
                *modifiers = canonicalize_modifiers(modifiers.iter().map(String::as_str));
                if let Some(normalized) = normalize_shortcut_key(key) {
                    *key = normalized;
                } else {
                    *key = key.trim().to_owned();
                }
                *display = format_shortcut_display(modifiers, key);
            }
            Self::OpenTarget { target } => {
                *target = target.trim().to_owned();
            }
            Self::WindowOperation { .. } | Self::Builtin { .. } => {}
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Shortcut { modifiers, key, .. } => {
                for modifier in modifiers {
                    if !CANONICAL_MODIFIERS.contains(&modifier.as_str()) {
                        return Err(format!("不支持的修饰键: {modifier}"));
                    }
                }
                if normalize_shortcut_key(key).is_none() {
                    return Err(format!("不支持的快捷键主键: {key}"));
                }
                Ok(())
            }
            Self::WindowOperation { .. } | Self::Builtin { .. } => Ok(()),
            Self::OpenTarget { target } => {
                let trimmed = target.trim();
                if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
                    return Err("请输入有效的文件路径或网址。".into());
                }
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MouseGestureBinding {
    pub id: Uuid,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub pattern: String,
    pub name: String,
    pub action: GestureAction,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_points: Vec<[i16; 2]>,
}

impl MouseGestureBinding {
    pub fn is_custom_stroke(&self) -> bool {
        !self.custom_points.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreeformPresetTemplate {
    pub key: &'static str,
    pub label: &'static str,
}

pub const FREEFORM_PRESET_TEMPLATES: [FreeformPresetTemplate; 8] = [
    FreeformPresetTemplate {
        key: "diag_ur",
        label: "右上 ↗",
    },
    FreeformPresetTemplate {
        key: "diag_dr",
        label: "右下 ↘",
    },
    FreeformPresetTemplate {
        key: "diag_dl",
        label: "左下 ↙",
    },
    FreeformPresetTemplate {
        key: "diag_ul",
        label: "左上 ↖",
    },
    FreeformPresetTemplate {
        key: "shape_v",
        label: "V 形",
    },
    FreeformPresetTemplate {
        key: "shape_z",
        label: "Z 形",
    },
    FreeformPresetTemplate {
        key: "shape_c",
        label: "C 形",
    },
    FreeformPresetTemplate {
        key: "shape_o",
        label: "O 圆圈",
    },
];

pub fn freeform_preset_points(key: &str) -> Vec<[i16; 2]> {
    let raw: Vec<(f32, f32)> = match key {
        "diag_ur" => vec![(0.0, 100.0), (100.0, 0.0)],
        "diag_dr" => vec![(0.0, 0.0), (100.0, 100.0)],
        "diag_dl" => vec![(100.0, 0.0), (0.0, 100.0)],
        "diag_ul" => vec![(100.0, 100.0), (0.0, 0.0)],
        "shape_v" => vec![(0.0, 0.0), (50.0, 100.0), (100.0, 0.0)],
        "shape_z" => vec![(0.0, 0.0), (100.0, 0.0), (0.0, 100.0), (100.0, 100.0)],
        "shape_c" => (0..=24)
            .map(|i| {
                let angle =
                    -std::f32::consts::FRAC_PI_4 - (i as f32 / 24.0) * (std::f32::consts::PI * 1.5);
                (50.0 + 45.0 * angle.cos(), 50.0 + 45.0 * angle.sin())
            })
            .collect(),
        "shape_o" => (0..=32)
            .map(|i| {
                let angle =
                    -std::f32::consts::FRAC_PI_2 + (i as f32 / 32.0) * std::f32::consts::TAU;
                (50.0 + 45.0 * angle.cos(), 50.0 + 45.0 * angle.sin())
            })
            .collect(),
        _ => return Vec::new(),
    };
    resample_normalize_stroke(&raw).unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppGestureProfile {
    pub process_name: String,
    pub disabled: bool,
    pub bindings: Vec<MouseGestureBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MouseGesturesSettings {
    pub enabled: bool,
    pub trigger_button: GestureTriggerButton,
    pub activate_start_window: bool,
    pub show_track: bool,
    pub stroke_width: u16,
    pub valid_stroke_color: String,
    pub invalid_stroke_color: String,
    pub show_hint: bool,
    pub fixed_hint_position: bool,
    pub threshold_dip: u32,
    pub segment_dip: u32,
    pub suppress_in_fullscreen: bool,
    pub excluded_processes: Vec<String>,
    pub app_profiles: Vec<AppGestureProfile>,
    pub bindings: Vec<MouseGestureBinding>,
}

fn default_true() -> bool {
    true
}

impl Default for MouseGesturesSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            trigger_button: GestureTriggerButton::Right,
            activate_start_window: false,
            show_track: true,
            stroke_width: DEFAULT_STROKE_WIDTH,
            valid_stroke_color: DEFAULT_VALID_STROKE_COLOR.into(),
            invalid_stroke_color: DEFAULT_INVALID_STROKE_COLOR.into(),
            show_hint: true,
            fixed_hint_position: false,
            threshold_dip: DEFAULT_THRESHOLD_DIP,
            segment_dip: DEFAULT_SEGMENT_DIP,
            suppress_in_fullscreen: true,
            excluded_processes: Vec::new(),
            app_profiles: Vec::new(),
            bindings: default_mouse_gesture_bindings(),
        }
    }
}

pub fn default_mouse_gesture_bindings() -> Vec<MouseGestureBinding> {
    vec![
        MouseGestureBinding {
            id: Uuid::from_u128(0x6d6f_7573_6567_6573_7475_7265_0000_0001),
            enabled: true,
            pattern: "L".into(),
            name: "后退".into(),
            action: GestureAction::shortcut(&["Alt"], "Left"),
            custom_points: Vec::new(),
        },
        MouseGestureBinding {
            id: Uuid::from_u128(0x6d6f_7573_6567_6573_7475_7265_0000_0002),
            enabled: true,
            pattern: "R".into(),
            name: "前进".into(),
            action: GestureAction::shortcut(&["Alt"], "Right"),
            custom_points: Vec::new(),
        },
        MouseGestureBinding {
            id: Uuid::from_u128(0x6d6f_7573_6567_6573_7475_7265_0000_0003),
            enabled: true,
            pattern: "DR".into(),
            name: "关闭标签页".into(),
            action: GestureAction::shortcut(&["Ctrl"], "W"),
            custom_points: Vec::new(),
        },
        MouseGestureBinding {
            id: Uuid::from_u128(0x6d6f_7573_6567_6573_7475_7265_0000_0004),
            enabled: true,
            pattern: "DL".into(),
            name: "恢复标签页".into(),
            action: GestureAction::shortcut(&["Ctrl", "Shift"], "T"),
            custom_points: Vec::new(),
        },
        MouseGestureBinding {
            id: Uuid::from_u128(0x6d6f_7573_6567_6573_7475_7265_0000_0005),
            enabled: true,
            pattern: "U".into(),
            name: "最大化 / 还原".into(),
            action: GestureAction::WindowOperation {
                operation: GestureWindowOperation::ToggleMaximize,
            },
            custom_points: Vec::new(),
        },
        MouseGestureBinding {
            id: Uuid::from_u128(0x6d6f_7573_6567_6573_7475_7265_0000_0006),
            enabled: true,
            pattern: "D".into(),
            name: "最小化窗口".into(),
            action: GestureAction::WindowOperation {
                operation: GestureWindowOperation::Minimize,
            },
            custom_points: Vec::new(),
        },
        MouseGestureBinding {
            id: Uuid::from_u128(0x6d6f_7573_6567_6573_7475_7265_0000_0007),
            enabled: true,
            pattern: "UD".into(),
            name: "打开剪贴板".into(),
            action: GestureAction::Builtin {
                action: GestureBuiltinAction::OpenClipboard,
            },
            custom_points: Vec::new(),
        },
        MouseGestureBinding {
            id: Uuid::from_u128(0x6d6f_7573_6567_6573_7475_7265_0000_0008),
            enabled: true,
            pattern: "LR".into(),
            name: "打开速启".into(),
            action: GestureAction::Builtin {
                action: GestureBuiltinAction::OpenQuickLaunch,
            },
            custom_points: Vec::new(),
        },
    ]
}

pub fn is_custom_gesture_pattern(pattern: &str) -> bool {
    normalize_gesture_pattern(pattern).starts_with("CUSTOM:")
}

pub fn custom_gesture_pattern_key(id: Uuid) -> String {
    let hex = id.simple().to_string();
    format!("CUSTOM:{}", hex[..8].to_ascii_uppercase())
}

/// Resamples a raw stroke into `CUSTOM_STROKE_SAMPLES` evenly-spaced points along arc length
/// and normalizes uniformly (preserving aspect ratio) into `0..=1000`.
pub fn resample_normalize_stroke(raw: &[(f32, f32)]) -> Option<Vec<[i16; 2]>> {
    if raw.len() < 2 {
        return None;
    }
    let mut cumulative = Vec::with_capacity(raw.len());
    cumulative.push(0.0f32);
    let mut total_len = 0.0f32;
    for pair in raw.windows(2) {
        let seg = (pair[1].0 - pair[0].0).hypot(pair[1].1 - pair[0].1);
        total_len += seg;
        cumulative.push(total_len);
    }
    if total_len < 20.0 {
        return None;
    }

    let step = total_len / (CUSTOM_STROKE_SAMPLES - 1) as f32;
    let mut resampled = Vec::with_capacity(CUSTOM_STROKE_SAMPLES);
    resampled.push(raw[0]);
    let mut seg_idx = 0usize;
    for i in 1..(CUSTOM_STROKE_SAMPLES - 1) {
        let target = step * i as f32;
        while seg_idx + 1 < cumulative.len() - 1 && cumulative[seg_idx + 1] < target {
            seg_idx += 1;
        }
        let d0 = cumulative[seg_idx];
        let d1 = cumulative[seg_idx + 1];
        let t = if d1 - d0 > 1e-4 {
            ((target - d0) / (d1 - d0)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let p0 = raw[seg_idx];
        let p1 = raw[seg_idx + 1];
        resampled.push((p0.0 + (p1.0 - p0.0) * t, p0.1 + (p1.1 - p0.1) * t));
    }
    resampled.push(*raw.last()?);

    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &(x, y) in &resampled {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let span = (max_x - min_x).max(max_y - min_y);
    if span < 1e-3 {
        return None;
    }
    let scale = 1000.0 / span;
    let pad_x = (1000.0 - (max_x - min_x) * scale) * 0.5;
    let pad_y = (1000.0 - (max_y - min_y) * scale) * 0.5;
    Some(
        resampled
            .into_iter()
            .map(|(x, y)| {
                let qx = (((x - min_x) * scale + pad_x).round() as i32).clamp(0, 1000) as i16;
                let qy = (((y - min_y) * scale + pad_y).round() as i32).clamp(0, 1000) as i16;
                [qx, qy]
            })
            .collect(),
    )
}

/// Orientation-sensitive similarity score in `0.0..=1.0` between two normalized 32-point strokes.
pub fn custom_stroke_similarity(a: &[[i16; 2]], b: &[[i16; 2]]) -> f32 {
    if a.len() != b.len() || a.len() < 2 {
        return 0.0;
    }
    let normalize_rms = |pts: &[[i16; 2]]| -> Option<Vec<(f32, f32)>> {
        let n = pts.len() as f32;
        let (sx, sy) = pts.iter().fold((0.0f32, 0.0f32), |acc, p| {
            (acc.0 + p[0] as f32, acc.1 + p[1] as f32)
        });
        let mx = sx / n;
        let my = sy / n;
        let centered: Vec<(f32, f32)> = pts
            .iter()
            .map(|p| (p[0] as f32 - mx, p[1] as f32 - my))
            .collect();
        let mean_sq = centered.iter().map(|&(x, y)| x * x + y * y).sum::<f32>() / n;
        let rms = mean_sq.sqrt();
        if rms < 1e-3 {
            return None;
        }
        Some(
            centered
                .into_iter()
                .map(|(x, y)| (x / rms, y / rms))
                .collect(),
        )
    };
    let (Some(na), Some(nb)) = (normalize_rms(a), normalize_rms(b)) else {
        return 0.0;
    };
    let mean_dist = na
        .iter()
        .zip(&nb)
        .map(|(&(ax, ay), &(bx, by))| (ax - bx).hypot(ay - by))
        .sum::<f32>()
        / na.len() as f32;
    (1.0 - mean_dist / 1.25).clamp(0.0, 1.0)
}

pub fn normalize_gesture_pattern(pattern: &str) -> String {
    pattern
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .map(|ch| ch.to_ascii_uppercase())
        .collect()
}

pub fn validate_gesture_pattern(pattern: &str) -> Result<String, String> {
    let normalized = normalize_gesture_pattern(pattern);
    if normalized.is_empty() || normalized.len() > MAX_PATTERN_LEN {
        return Err(format!("手势方向长度需在 1 到 {MAX_PATTERN_LEN} 段之间。"));
    }
    let mut previous = None;
    for ch in normalized.chars() {
        if !matches!(ch, 'U' | 'D' | 'L' | 'R') {
            return Err("手势仅支持上(U)、下(D)、左(L)、右(R)四个方向。".into());
        }
        if previous == Some(ch) {
            return Err("相邻两段手势方向不能相同。".into());
        }
        previous = Some(ch);
    }
    Ok(normalized)
}

pub fn format_gesture_pattern_arrows(pattern: &str) -> String {
    let normalized = normalize_gesture_pattern(pattern);
    if normalized.starts_with("CUSTOM:") {
        return "自由手势".into();
    }
    let mut parts = Vec::with_capacity(normalized.len());
    for ch in normalized.chars() {
        parts.push(match ch {
            'U' => "↑",
            'D' => "↓",
            'L' => "←",
            'R' => "→",
            _ => "?",
        });
    }
    parts.join(" ")
}

pub fn normalize_excluded_process(value: &str) -> Result<String, String> {
    let value = value.trim().replace('/', "\\").to_ascii_lowercase();
    let value = value.rsplit('\\').next().unwrap_or(&value);
    let process = value.strip_suffix(".exe").unwrap_or(value).trim();
    if process.is_empty()
        || process
            .chars()
            .any(|ch| ch.is_control() || "<>:\"|?*;,/\\".contains(ch))
    {
        return Err("请输入有效的应用进程名，例如 blender.exe 或 msedge".into());
    }
    Ok(process.to_owned())
}

pub fn canonicalize_modifiers<'a>(modifiers: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = [false; 4];
    for modifier in modifiers {
        match modifier.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => seen[0] = true,
            "alt" | "menu" => seen[1] = true,
            "shift" => seen[2] = true,
            "win" | "meta" | "super" | "lwin" | "rwin" => seen[3] = true,
            _ => {}
        }
    }
    CANONICAL_MODIFIERS
        .into_iter()
        .zip(seen)
        .filter(|&(_, active)| active)
        .map(|(name, _)| name.to_owned())
        .collect()
}

pub fn normalize_hex_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", hex.to_ascii_uppercase()))
}

pub fn normalize_shortcut_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() == 1 {
        let ch = trimmed.chars().next()?;
        if ch.is_ascii_alphanumeric() {
            return Some(ch.to_ascii_uppercase().to_string());
        }
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix('f')
        && let Ok(num) = rest.parse::<u8>()
        && (1..=24).contains(&num)
    {
        return Some(format!("F{num}"));
    }
    let canonical = match lower.as_str() {
        "left" | "arrowleft" => "Left",
        "right" | "arrowright" => "Right",
        "up" | "arrowup" => "Up",
        "down" | "arrowdown" => "Down",
        "home" => "Home",
        "end" => "End",
        "pageup" | "pgup" => "PageUp",
        "pagedown" | "pgdn" => "PageDown",
        "tab" => "Tab",
        "enter" | "return" => "Enter",
        "escape" | "esc" => "Escape",
        "backspace" | "back" => "Backspace",
        "delete" | "del" => "Delete",
        "insert" | "ins" => "Insert",
        "space" | "spacebar" => "Space",
        "printscreen" | "prtsc" | "snapshot" => "PrintScreen",
        "pause" => "Pause",
        "-" | "minus" | "subtract" | "_" => "-",
        "=" | "equal" | "plus" | "+" => "=",
        "[" | "bracketleft" | "{" => "[",
        "]" | "bracketright" | "}" => "]",
        "\\" | "backslash" | "|" => "\\",
        ";" | "semicolon" | ":" => ";",
        "'" | "quote" | "\"" => "'",
        "," | "comma" | "<" => ",",
        "." | "period" | ">" => ".",
        "/" | "slash" | "?" => "/",
        "`" | "backquote" | "~" => "`",
        "browserback" | "browser_back" => "BrowserBack",
        "browserforward" | "browser_forward" | "forward" => "BrowserForward",
        "browserrefresh" | "browser_refresh" => "BrowserRefresh",
        "volumemute" | "volume_mute" => "VolumeMute",
        "volumeup" | "volume_up" => "VolumeUp",
        "volumedown" | "volume_down" => "VolumeDown",
        "mediaplaypause" | "media_play_pause" => "MediaPlayPause",
        "medianexttrack" | "media_next_track" => "MediaNextTrack",
        "mediaprevtrack" | "media_prev_track" => "MediaPrevTrack",
        _ => return None,
    };
    Some(canonical.to_owned())
}

pub fn format_shortcut_display(modifiers: &[String], key: &str) -> String {
    if modifiers.is_empty() {
        key.to_owned()
    } else {
        format!("{}+{}", modifiers.join("+"), key)
    }
}

fn normalize_bindings(bindings: &mut [MouseGestureBinding]) {
    for binding in bindings {
        if !binding.custom_points.is_empty() {
            if !is_custom_gesture_pattern(&binding.pattern) {
                binding.pattern = custom_gesture_pattern_key(binding.id);
            } else {
                binding.pattern = normalize_gesture_pattern(&binding.pattern);
            }
        } else {
            binding.pattern = normalize_gesture_pattern(&binding.pattern);
        }
        binding.name = binding.name.trim().to_owned();
        binding.action.normalize();
    }
}

fn validate_bindings(bindings: &[MouseGestureBinding]) -> Result<(), String> {
    if bindings.len() > MAX_BINDINGS {
        return Err(format!("手势规则数量不能超过 {MAX_BINDINGS} 条。"));
    }
    let mut ids = HashSet::new();
    let mut patterns = HashSet::new();
    for binding in bindings {
        if !ids.insert(binding.id) {
            return Err(format!("存在重复的手势规则 ID: {}", binding.id));
        }
        let pattern_key = if !binding.custom_points.is_empty() {
            if binding.custom_points.len() != CUSTOM_STROKE_SAMPLES
                || binding
                    .custom_points
                    .iter()
                    .any(|&[x, y]| !(0..=1000).contains(&x) || !(0..=1000).contains(&y))
            {
                return Err("自定义自由手势轨迹采样点无效，请重新绘制。".into());
            }
            let normalized = normalize_gesture_pattern(&binding.pattern);
            if !normalized.starts_with("CUSTOM:") {
                return Err("自定义手势标识格式无效。".into());
            }
            normalized
        } else {
            validate_gesture_pattern(&binding.pattern)?
        };
        if !patterns.insert(pattern_key.clone()) {
            return Err(format!(
                "手势 {} 已绑定到其他规则，请更换方向组合。",
                format_gesture_pattern_arrows(&pattern_key)
            ));
        }
        if binding.name.trim().is_empty() || binding.name.chars().any(char::is_control) {
            return Err("请为手势规则填写有效名称。".into());
        }
        binding.action.validate()?;
    }
    Ok(())
}

impl MouseGesturesSettings {
    pub fn normalize(&mut self) {
        self.threshold_dip = self
            .threshold_dip
            .clamp(MIN_THRESHOLD_DIP, MAX_THRESHOLD_DIP);
        self.segment_dip = self.segment_dip.clamp(MIN_SEGMENT_DIP, MAX_SEGMENT_DIP);
        self.stroke_width = self.stroke_width.clamp(MIN_STROKE_WIDTH, MAX_STROKE_WIDTH);
        self.valid_stroke_color = normalize_hex_color(&self.valid_stroke_color)
            .unwrap_or_else(|| DEFAULT_VALID_STROKE_COLOR.into());
        self.invalid_stroke_color = normalize_hex_color(&self.invalid_stroke_color)
            .unwrap_or_else(|| DEFAULT_INVALID_STROKE_COLOR.into());
        normalize_bindings(&mut self.bindings);

        let mut normalized_profiles: Vec<AppGestureProfile> =
            Vec::with_capacity(self.app_profiles.len() + self.excluded_processes.len());
        let mut seen_profiles = HashSet::new();

        for mut profile in std::mem::take(&mut self.app_profiles) {
            if let Ok(name) = normalize_excluded_process(&profile.process_name)
                && seen_profiles.insert(name.clone())
            {
                profile.process_name = name;
                normalize_bindings(&mut profile.bindings);
                normalized_profiles.push(profile);
            }
        }

        // Migrate any legacy excluded_processes not yet represented in app_profiles.
        for process in &self.excluded_processes {
            if let Ok(name) = normalize_excluded_process(process)
                && seen_profiles.insert(name.clone())
            {
                normalized_profiles.push(AppGestureProfile {
                    process_name: name,
                    disabled: true,
                    bindings: Vec::new(),
                });
            }
        }

        self.excluded_processes = normalized_profiles
            .iter()
            .filter(|profile| profile.disabled)
            .map(|profile| profile.process_name.clone())
            .collect();
        self.app_profiles = normalized_profiles;
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(MIN_THRESHOLD_DIP..=MAX_THRESHOLD_DIP).contains(&self.threshold_dip) {
            return Err(format!(
                "触发距离阈值需在 {MIN_THRESHOLD_DIP} 到 {MAX_THRESHOLD_DIP} px 之间。"
            ));
        }
        if !(MIN_SEGMENT_DIP..=MAX_SEGMENT_DIP).contains(&self.segment_dip) {
            return Err(format!(
                "拐弯段长阈值需在 {MIN_SEGMENT_DIP} 到 {MAX_SEGMENT_DIP} px 之间。"
            ));
        }
        if !(MIN_STROKE_WIDTH..=MAX_STROKE_WIDTH).contains(&self.stroke_width) {
            return Err(format!(
                "轨迹线宽需在 {MIN_STROKE_WIDTH} 到 {MAX_STROKE_WIDTH} px 之间。"
            ));
        }
        if normalize_hex_color(&self.valid_stroke_color).is_none()
            || normalize_hex_color(&self.invalid_stroke_color).is_none()
        {
            return Err("轨迹颜色格式无效，请使用 #RRGGBB 十六进制颜色值。".into());
        }
        if self.excluded_processes.len() > MAX_EXCLUDED_PROCESSES {
            return Err(format!(
                "排除应用数量不能超过 {MAX_EXCLUDED_PROCESSES} 个。"
            ));
        }
        for process in &self.excluded_processes {
            normalize_excluded_process(process)?;
        }
        if self.app_profiles.len() > MAX_APP_PROFILES {
            return Err(format!("应用场景数量不能超过 {MAX_APP_PROFILES} 个。"));
        }
        let mut seen_apps = HashSet::new();
        for profile in &self.app_profiles {
            let name = normalize_excluded_process(&profile.process_name)?;
            if !seen_apps.insert(name.clone()) {
                return Err(format!("存在重复的应用场景: {name}"));
            }
            validate_bindings(&profile.bindings)?;
        }
        validate_bindings(&self.bindings)?;
        Ok(())
    }

    pub fn effective_excluded_processes(&self) -> Vec<String> {
        let mut list = Vec::new();
        let mut seen = HashSet::new();
        for profile in &self.app_profiles {
            if profile.disabled
                && let Ok(name) = normalize_excluded_process(&profile.process_name)
                && seen.insert(name.clone())
            {
                list.push(name);
            }
        }
        for process in &self.excluded_processes {
            if let Ok(name) = normalize_excluded_process(process)
                && seen.insert(name.clone())
            {
                list.push(name);
            }
        }
        list
    }

    pub fn find_enabled_binding(&self, pattern: &str) -> Option<&MouseGestureBinding> {
        let normalized = normalize_gesture_pattern(pattern);
        self.bindings
            .iter()
            .find(|binding| binding.enabled && binding.pattern == normalized)
    }

    pub fn find_app_profile(&self, process_name: &str) -> Option<&AppGestureProfile> {
        let normalized = normalize_excluded_process(process_name).ok()?;
        self.app_profiles
            .iter()
            .find(|profile| profile.process_name == normalized)
    }

    /// Resolves the effective gesture binding for a given target process:
    /// 1) If the process has a disabled profile -> None (no action).
    /// 2) If the process overrides this pattern -> Some if override.enabled, else None (explicitly suppressed).
    /// 3) Otherwise inherits the enabled global binding.
    pub fn resolve_binding_for_process(
        &self,
        pattern: &str,
        process_name: &str,
    ) -> Option<&MouseGestureBinding> {
        let normalized = normalize_gesture_pattern(pattern);
        if let Some(profile) = self.find_app_profile(process_name) {
            if profile.disabled {
                return None;
            }
            if let Some(app_binding) = profile
                .bindings
                .iter()
                .find(|binding| binding.pattern == normalized)
            {
                return app_binding.enabled.then_some(app_binding);
            }
        }
        self.find_enabled_binding(&normalized)
    }

    pub fn has_any_custom_stroke_binding(&self) -> bool {
        self.bindings
            .iter()
            .any(|b| b.enabled && b.is_custom_stroke())
            || self.app_profiles.iter().any(|p| {
                !p.disabled && p.bindings.iter().any(|b| b.enabled && b.is_custom_stroke())
            })
    }

    /// Resolves either an exact 4-direction binding OR the best matching enabled freeform custom
    /// stroke template for `process_name` (respecting app disable, override, and suppression).
    pub fn resolve_binding_for_stroke(
        &self,
        pattern: &str,
        trail: &[(i32, i32)],
        process_name: &str,
    ) -> Option<&MouseGestureBinding> {
        let profile = self.find_app_profile(process_name);
        if profile.is_some_and(|p| p.disabled) {
            return None;
        }
        if !pattern.is_empty()
            && !is_custom_gesture_pattern(pattern)
            && let Some(binding) = self.resolve_binding_for_process(pattern, process_name)
        {
            return Some(binding);
        }

        if trail.len() < 2 {
            return None;
        }
        let raw_f32: Vec<(f32, f32)> = trail.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
        let candidate_stroke = resample_normalize_stroke(&raw_f32)?;

        let mut seen: HashSet<&str> = HashSet::new();
        let mut best: Option<(f32, &MouseGestureBinding)> = None;
        let candidates = profile
            .into_iter()
            .flat_map(|p| p.bindings.iter())
            .chain(self.bindings.iter());
        for binding in candidates {
            if !seen.insert(binding.pattern.as_str()) {
                continue;
            }
            if !binding.enabled || !binding.is_custom_stroke() {
                continue;
            }
            let score = custom_stroke_similarity(&candidate_stroke, &binding.custom_points);
            if score >= DEFAULT_CUSTOM_MATCH_THRESHOLD
                && best.is_none_or(|(best_score, _)| score > best_score)
            {
                best = Some((score, binding));
            }
        }

        best.map(|(_, binding)| binding)
    }

    /// Returns up to `limit` enabled bindings for `process_name` whose pattern strictly extends
    /// `prefix`, formatted as `(remaining_suffix_pattern, action_name)`.
    pub fn prefix_candidates_for_process(
        &self,
        prefix: &str,
        process_name: &str,
        limit: usize,
    ) -> Vec<(String, String)> {
        let normalized_prefix = normalize_gesture_pattern(prefix);
        if normalized_prefix.is_empty() || limit == 0 {
            return Vec::new();
        }
        let profile = self.find_app_profile(process_name);
        if profile.is_some_and(|p| p.disabled) {
            return Vec::new();
        }

        let mut seen = HashSet::new();
        let mut results: Vec<(String, String)> = Vec::new();

        if let Some(profile) = profile {
            for binding in &profile.bindings {
                seen.insert(binding.pattern.as_str());
                if binding.enabled
                    && !binding.is_custom_stroke()
                    && binding.pattern.len() > normalized_prefix.len()
                    && let Some(suffix) = binding.pattern.strip_prefix(&normalized_prefix)
                {
                    results.push((suffix.to_owned(), binding.name.clone()));
                }
            }
        }
        for binding in &self.bindings {
            if seen.contains(binding.pattern.as_str()) {
                continue;
            }
            if binding.enabled
                && !binding.is_custom_stroke()
                && binding.pattern.len() > normalized_prefix.len()
                && let Some(suffix) = binding.pattern.strip_prefix(&normalized_prefix)
            {
                results.push((suffix.to_owned(), binding.name.clone()));
            }
        }

        results.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(&b.0)));
        results.truncate(limit);
        results
    }
}
