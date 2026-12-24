use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{ClipboardClickModifier, ClipboardHotKey, ClipboardHotKeyModifier};

/// How the passive preview window is triggered from the clipboard history list.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardPreviewTrigger {
    #[default]
    Hover,
    Space,
    Off,
}

impl ClipboardPreviewTrigger {
    pub const ALL: [Self; 3] = [Self::Hover, Self::Space, Self::Off];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hover => "悬停自动预览",
            Self::Space => "按空格开关预览",
            Self::Off => "关闭预览浮窗",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Hover => "鼠标悬停条目片刻后自动弹出预览浮窗",
            Self::Space => "鼠标指向或选中条目后按空格主动开关预览，减少路过误触发",
            Self::Off => "完全禁用悬停/空格预览浮窗（右键或贴到屏幕仍可用）",
        }
    }
}

/// Strategy for automatically converting pasted images into local file paths when the target
/// application cannot accept bitmap image formats.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardImagePasteFallbackMode {
    #[default]
    Auto,
    TerminalsOnly,
    Off,
}

impl ClipboardImagePasteFallbackMode {
    pub const ALL: [Self; 3] = [Self::Auto, Self::TerminalsOnly, Self::Off];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动识别并转路径（推荐）",
            Self::TerminalsOnly => "仅终端与纯文本应用转路径",
            Self::Off => "关闭（始终按原图粘贴）",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::TerminalsOnly => "terminals_only",
            Self::Off => "off",
        }
    }
}

const TEXT_ONLY_TERMINAL_STEMS: &[&str] = &[
    "wt",
    "windowsterminal",
    "powershell",
    "pwsh",
    "cmd",
    "conhost",
    "openconsole",
    "putty",
    "kitty",
    "mintty",
    "xshell",
    "securecrt",
    "mobaxterm",
    "wezterm",
    "wezterm-gui",
    "alacritty",
    "hyper",
    "tabby",
    "bash",
    "git-bash",
    "wsl",
];

pub fn is_text_only_terminal_process(process_name: &str) -> bool {
    let stem = normalize_process_stem(process_name);
    TEXT_ONLY_TERMINAL_STEMS.contains(&stem.as_str())
}

pub fn format_image_path_for_target(image_path: &str, target_process_name: &str) -> String {
    let trimmed = image_path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if is_text_only_terminal_process(target_process_name)
        && trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || matches!(ch, '&' | '(' | ')' | '^' | ';' | '\''))
    {
        format!("\"{trimmed}\"")
    } else {
        trimmed.to_owned()
    }
}

/// Strategy for selecting the native paste shortcut injected into the target window.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardPasteKeyMode {
    #[default]
    Auto,
    CtrlV,
    ShiftInsert,
}

impl ClipboardPasteKeyMode {
    pub const ALL: [Self; 3] = [Self::Auto, Self::CtrlV, Self::ShiftInsert];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动适配（终端切 Shift+Insert）",
            Self::CtrlV => "始终 Ctrl+V",
            Self::ShiftInsert => "始终 Shift+Insert",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::CtrlV => "ctrl_v",
            Self::ShiftInsert => "shift_insert",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardResolvedPasteKey {
    #[default]
    CtrlV,
    ShiftInsert,
}

impl ClipboardResolvedPasteKey {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CtrlV => "ctrl_v",
            Self::ShiftInsert => "shift_insert",
        }
    }
}

const SHIFT_INSERT_TERMINAL_STEMS: &[&str] = &[
    "putty",
    "kitty",
    "mintty",
    "xshell",
    "securecrt",
    "mobaxterm",
];

pub fn normalize_process_stem(process_name: &str) -> String {
    let trimmed = process_name.trim().replace('/', "\\");
    let file_name = Path::new(&trimmed)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&trimmed)
        .to_ascii_lowercase();
    file_name
        .strip_suffix(".exe")
        .unwrap_or(&file_name)
        .to_owned()
}

pub fn terminal_prefers_shift_insert(process_name: &str) -> bool {
    let stem = normalize_process_stem(process_name);
    SHIFT_INSERT_TERMINAL_STEMS.contains(&stem.as_str())
}

pub fn hotkey_is_ctrl_v(hotkey: &ClipboardHotKey) -> bool {
    hotkey.key.eq_ignore_ascii_case("v")
        && hotkey.modifiers.len() == 1
        && hotkey.modifiers.contains(&ClipboardHotKeyModifier::Control)
}

pub fn hotkey_is_shift_insert(hotkey: &ClipboardHotKey) -> bool {
    (hotkey.key.eq_ignore_ascii_case("insert") || hotkey.key.eq_ignore_ascii_case("ins"))
        && hotkey.modifiers.len() == 1
        && hotkey.modifiers.contains(&ClipboardHotKeyModifier::Shift)
}

pub fn resolve_paste_key(
    mode: ClipboardPasteKeyMode,
    target_process_name: &str,
    ctrl_v_hotkey_conflict: bool,
    shift_insert_hotkey_conflict: bool,
) -> ClipboardResolvedPasteKey {
    match mode {
        ClipboardPasteKeyMode::CtrlV => ClipboardResolvedPasteKey::CtrlV,
        ClipboardPasteKeyMode::ShiftInsert => ClipboardResolvedPasteKey::ShiftInsert,
        ClipboardPasteKeyMode::Auto => {
            if ctrl_v_hotkey_conflict && !shift_insert_hotkey_conflict {
                ClipboardResolvedPasteKey::ShiftInsert
            } else if shift_insert_hotkey_conflict && !ctrl_v_hotkey_conflict {
                ClipboardResolvedPasteKey::CtrlV
            } else if terminal_prefers_shift_insert(target_process_name) {
                ClipboardResolvedPasteKey::ShiftInsert
            } else {
                ClipboardResolvedPasteKey::CtrlV
            }
        }
    }
}

/// Single-side or either-side modifier double-tap trigger for summoning the clipboard popup.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardDoubleTapKey {
    #[default]
    Control,
    ControlLeft,
    ControlRight,
    Shift,
    ShiftLeft,
    ShiftRight,
    Alt,
    AltLeft,
    AltRight,
}

impl ClipboardDoubleTapKey {
    pub const ALL: [Self; 9] = [
        Self::Control,
        Self::ControlLeft,
        Self::ControlRight,
        Self::Shift,
        Self::ShiftLeft,
        Self::ShiftRight,
        Self::Alt,
        Self::AltLeft,
        Self::AltRight,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Control => "双击 Ctrl（左右均可）",
            Self::ControlLeft => "双击左 Ctrl",
            Self::ControlRight => "双击右 Ctrl",
            Self::Shift => "双击 Shift（左右均可）",
            Self::ShiftLeft => "双击左 Shift",
            Self::ShiftRight => "双击右 Shift",
            Self::Alt => "双击 Alt（左右均可）",
            Self::AltLeft => "双击左 Alt",
            Self::AltRight => "双击右 Alt",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Control => "control",
            Self::ControlLeft => "control_left",
            Self::ControlRight => "control_right",
            Self::Shift => "shift",
            Self::ShiftLeft => "shift_left",
            Self::ShiftRight => "shift_right",
            Self::Alt => "alt",
            Self::AltLeft => "alt_left",
            Self::AltRight => "alt_right",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ClipboardDoubleTapConfig {
    pub enabled: bool,
    pub key: ClipboardDoubleTapKey,
    pub interval_ms: u32,
}

impl ClipboardDoubleTapConfig {
    pub const MIN_INTERVAL_MS: u32 = 100;
    pub const MAX_INTERVAL_MS: u32 = 1000;
    pub const DEFAULT_INTERVAL_MS: u32 = 300;

    pub fn normalize(&mut self) {
        self.interval_ms = self
            .interval_ms
            .clamp(Self::MIN_INTERVAL_MS, Self::MAX_INTERVAL_MS);
    }
}

impl Default for ClipboardDoubleTapConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            key: ClipboardDoubleTapKey::ControlRight,
            interval_ms: Self::DEFAULT_INTERVAL_MS,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ClipboardMiddleMouseConfig {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modifier: Option<ClipboardClickModifier>,
    pub hold_threshold_ms: u32,
}

impl ClipboardMiddleMouseConfig {
    pub const MIN_HOLD_MS: u32 = 10;
    pub const MAX_HOLD_MS: u32 = 1000;
    pub const DEFAULT_HOLD_MS: u32 = 200;

    pub fn normalize(&mut self) {
        self.hold_threshold_ms = self
            .hold_threshold_ms
            .clamp(Self::MIN_HOLD_MS, Self::MAX_HOLD_MS);
    }
}

impl Default for ClipboardMiddleMouseConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            modifier: None,
            hold_threshold_ms: Self::DEFAULT_HOLD_MS,
        }
    }
}

/// Where `Ctrl+1..9/0` quick number paste shortcuts are active.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardNumberKeyScope {
    Global,
    #[default]
    VisibleOnly,
    PointerInsideOnly,
}

impl ClipboardNumberKeyScope {
    pub const ALL: [Self; 3] = [Self::Global, Self::VisibleOnly, Self::PointerInsideOnly];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Global => "全局生效（无需打开面板）",
            Self::VisibleOnly => "仅主窗可见时生效",
            Self::PointerInsideOnly => "仅鼠标在主窗内时生效",
        }
    }
}

/// Per-foreground-application behavior override for the clipboard subsystem.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ClipboardAppRule {
    pub process: String,
    pub disable_capture: bool,
    pub disable_hotkeys: bool,
    pub disable_edge_hide: bool,
    pub image_paste_as_path: bool,
}

impl ClipboardAppRule {
    pub fn normalize_list(rules: &mut Vec<Self>) {
        let mut merged: Vec<Self> = Vec::new();
        for mut rule in std::mem::take(rules) {
            rule.process = normalize_process_stem(&rule.process);
            if rule.process.is_empty()
                || (!rule.disable_capture
                    && !rule.disable_hotkeys
                    && !rule.disable_edge_hide
                    && !rule.image_paste_as_path)
            {
                continue;
            }
            if let Some(existing) = merged
                .iter_mut()
                .find(|existing| existing.process == rule.process)
            {
                existing.disable_capture |= rule.disable_capture;
                existing.disable_hotkeys |= rule.disable_hotkeys;
                existing.disable_edge_hide |= rule.disable_edge_hide;
                existing.image_paste_as_path |= rule.image_paste_as_path;
            } else {
                merged.push(rule);
            }
        }
        *rules = merged;
    }
}

/// Settings for the hold-to-scroll Quick Paste lightweight floating overlay.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ClipboardQuickPasteSettings {
    pub enabled: bool,
    pub hotkey: ClipboardHotKey,
    pub visible_items: u8,
    pub window_width: u16,
    pub keep_last_position: bool,
}

impl ClipboardQuickPasteSettings {
    pub const MIN_VISIBLE_ITEMS: u8 = 3;
    pub const MAX_VISIBLE_ITEMS: u8 = 12;
    pub const MIN_WINDOW_WIDTH: u16 = 260;
    pub const MAX_WINDOW_WIDTH: u16 = 520;

    pub fn default_hotkey() -> ClipboardHotKey {
        ClipboardHotKey::new(vec![ClipboardHotKeyModifier::Alt], "Q", "Alt+Q")
    }

    pub fn normalize(&mut self) {
        self.visible_items = self
            .visible_items
            .clamp(Self::MIN_VISIBLE_ITEMS, Self::MAX_VISIBLE_ITEMS);
        self.window_width = self
            .window_width
            .clamp(Self::MIN_WINDOW_WIDTH, Self::MAX_WINDOW_WIDTH);
        if self.hotkey.key.trim().is_empty() || self.hotkey.modifiers.is_empty() {
            self.hotkey = Self::default_hotkey();
        }
    }
}

impl Default for ClipboardQuickPasteSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            hotkey: Self::default_hotkey(),
            visible_items: 7,
            window_width: 336,
            keep_last_position: false,
        }
    }
}

/// Condition field for custom cleanup rules.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CleanupField {
    #[default]
    Kind,
    Time,
    Text,
    Note,
    Source,
    Pastes,
    Tag,
}

impl CleanupField {
    pub const ALL: [Self; 7] = [
        Self::Kind,
        Self::Time,
        Self::Text,
        Self::Note,
        Self::Source,
        Self::Pastes,
        Self::Tag,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Kind => "内容类型",
            Self::Time => "捕获时间",
            Self::Text => "正文内容",
            Self::Note => "条目标注",
            Self::Source => "来源应用",
            Self::Pastes => "粘贴次数",
            Self::Tag => "标签",
        }
    }

    pub const fn supported_ops(self) -> &'static [CleanupOp] {
        match self {
            Self::Kind => &[CleanupOp::Is, CleanupOp::IsNot],
            Self::Time => &[CleanupOp::Before, CleanupOp::After],
            Self::Text | Self::Note => &[
                CleanupOp::Contains,
                CleanupOp::NotContains,
                CleanupOp::Regex,
            ],
            Self::Source => &[
                CleanupOp::Is,
                CleanupOp::IsNot,
                CleanupOp::Contains,
                CleanupOp::NotContains,
            ],
            Self::Pastes => &[CleanupOp::Is, CleanupOp::GreaterThan, CleanupOp::LessThan],
            Self::Tag => &[CleanupOp::In, CleanupOp::NotIn],
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CleanupOp {
    #[default]
    Is,
    IsNot,
    Before,
    After,
    Contains,
    NotContains,
    Regex,
    GreaterThan,
    LessThan,
    In,
    NotIn,
}

impl CleanupOp {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Is => "等于",
            Self::IsNot => "不等于",
            Self::Before => "早于",
            Self::After => "晚于",
            Self::Contains => "包含",
            Self::NotContains => "不包含",
            Self::Regex => "匹配正则",
            Self::GreaterThan => "大于",
            Self::LessThan => "小于",
            Self::In => "包含任一标签",
            Self::NotIn => "不包含标签",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CleanupTimeUnit {
    Hours,
    #[default]
    Days,
    Months,
}

impl CleanupTimeUnit {
    pub const ALL: [Self; 3] = [Self::Hours, Self::Days, Self::Months];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours => "小时前",
            Self::Days => "天前",
            Self::Months => "月前",
        }
    }

    pub const fn millis(self) -> i64 {
        match self {
            Self::Hours => 3_600_000,
            Self::Days => 86_400_000,
            Self::Months => 30 * 86_400_000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CleanupCondition {
    pub field: CleanupField,
    pub op: CleanupOp,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<CleanupTimeUnit>,
}

impl Default for CleanupCondition {
    fn default() -> Self {
        Self {
            field: CleanupField::Time,
            op: CleanupOp::Before,
            value: "30".into(),
            unit: Some(CleanupTimeUnit::Days),
        }
    }
}

impl CleanupCondition {
    pub fn is_valid(&self) -> bool {
        if !self.field.supported_ops().contains(&self.op) {
            return false;
        }
        let value = self.value.trim();
        match self.field {
            CleanupField::Kind => matches!(value, "text" | "image" | "files"),
            CleanupField::Time => value.parse::<u64>().is_ok_and(|n| n > 0),
            CleanupField::Pastes => value.parse::<u64>().is_ok(),
            CleanupField::Text | CleanupField::Note | CleanupField::Source => !value.is_empty(),
            CleanupField::Tag => value.split(',').any(|token| !token.trim().is_empty()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ClipboardCleanupRule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub match_all: bool,
    pub conditions: Vec<CleanupCondition>,
    pub keep_pinned: bool,
    pub keep_favorites: bool,
    pub keep_tagged: bool,
    pub keep_noted: bool,
    pub show_in_menu: bool,
}

impl Default for ClipboardCleanupRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            match_all: true,
            conditions: vec![CleanupCondition::default()],
            keep_pinned: true,
            keep_favorites: true,
            keep_tagged: false,
            keep_noted: false,
            show_in_menu: false,
        }
    }
}

impl ClipboardCleanupRule {
    pub fn is_valid(&self) -> bool {
        !self.name.trim().is_empty()
            && !self.conditions.is_empty()
            && self.conditions.iter().all(CleanupCondition::is_valid)
    }

    pub fn normalize_list(rules: &mut Vec<Self>) {
        let mut seen = HashSet::new();
        rules.retain_mut(|rule| {
            rule.id = rule.id.trim().to_owned();
            rule.name = rule.name.trim().to_owned();
            if rule.id.is_empty() {
                rule.id = uuid::Uuid::new_v4().simple().to_string();
            }
            for condition in &mut rule.conditions {
                condition.value = condition.value.trim().to_owned();
                if condition.field == CleanupField::Time && condition.unit.is_none() {
                    condition.unit = Some(CleanupTimeUnit::Days);
                }
            }
            !rule.name.is_empty() && seen.insert(rule.id.clone())
        });
    }

    pub fn presets() -> Vec<Self> {
        vec![
            Self {
                id: "preset-old-unused-30d".into(),
                name: "清理 30 天前未使用记录".into(),
                enabled: true,
                match_all: true,
                conditions: vec![
                    CleanupCondition {
                        field: CleanupField::Time,
                        op: CleanupOp::Before,
                        value: "30".into(),
                        unit: Some(CleanupTimeUnit::Days),
                    },
                    CleanupCondition {
                        field: CleanupField::Pastes,
                        op: CleanupOp::Is,
                        value: "0".into(),
                        unit: None,
                    },
                ],
                keep_pinned: true,
                keep_favorites: true,
                keep_tagged: true,
                keep_noted: true,
                show_in_menu: true,
            },
            Self {
                id: "preset-images-7d".into(),
                name: "清理 7 天前的图片记录".into(),
                enabled: true,
                match_all: true,
                conditions: vec![
                    CleanupCondition {
                        field: CleanupField::Kind,
                        op: CleanupOp::Is,
                        value: "image".into(),
                        unit: None,
                    },
                    CleanupCondition {
                        field: CleanupField::Time,
                        op: CleanupOp::Before,
                        value: "7".into(),
                        unit: Some(CleanupTimeUnit::Days),
                    },
                ],
                keep_pinned: true,
                keep_favorites: true,
                keep_tagged: false,
                keep_noted: false,
                show_in_menu: true,
            },
        ]
    }
}

/// Visibility mode for an individual region on a clipboard history card.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardItemRegionVisibility {
    #[default]
    Always,
    #[serde(alias = "active")]
    Hover,
    Hidden,
}

impl ClipboardItemRegionVisibility {
    pub const ALL: [Self; 3] = [Self::Always, Self::Hover, Self::Hidden];

    pub const fn is_visible(self, hovered: bool) -> bool {
        matches!(self, Self::Always) || (matches!(self, Self::Hover) && hovered)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Always => "常显",
            Self::Hover => "悬停显示",
            Self::Hidden => "隐藏",
        }
    }
}

/// Four built-in card presentation presets matching QcClip's item_display presets.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardItemDisplayPreset {
    #[default]
    Standard,
    Pure,
    Compact,
    Full,
}

impl ClipboardItemDisplayPreset {
    pub const ALL: [Self; 4] = [Self::Standard, Self::Pure, Self::Compact, Self::Full];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Standard => "标准",
            Self::Pure => "纯净",
            Self::Compact => "紧凑",
            Self::Full => "完整",
        }
    }

    pub fn config(self) -> ClipboardItemDisplayConfig {
        use ClipboardItemRegionVisibility::*;
        match self {
            Self::Standard => ClipboardItemDisplayConfig::default(),
            Self::Pure => ClipboardItemDisplayConfig {
                info_visibility: Hidden,
                toolbar_visibility: Hidden,
                actions_visibility: Hidden,
                ..ClipboardItemDisplayConfig::default()
            },
            Self::Compact => ClipboardItemDisplayConfig {
                info_visibility: Hidden,
                toolbar_visibility: Always,
                actions_visibility: Hover,
                show_source: true,
                show_shortcut: true,
                show_time: false,
                show_length: false,
                show_edit: false,
                show_pin_to_screen: false,
                show_plain_paste: false,
                show_favorite: true,
                show_pin: true,
                show_delete: true,
                ..ClipboardItemDisplayConfig::default()
            },
            Self::Full => ClipboardItemDisplayConfig {
                info_visibility: Always,
                toolbar_visibility: Always,
                actions_visibility: Always,
                ..ClipboardItemDisplayConfig::default()
            },
        }
    }
}

/// Configurable per-region visibility, card fields, and lightweight status borders.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ClipboardItemDisplayConfig {
    pub info_visibility: ClipboardItemRegionVisibility,
    pub toolbar_visibility: ClipboardItemRegionVisibility,
    pub actions_visibility: ClipboardItemRegionVisibility,
    pub pinned_border: bool,
    pub pasted_border: bool,
    pub show_source: bool,
    pub show_shortcut: bool,
    pub show_time: bool,
    pub show_length: bool,
    pub show_edit: bool,
    pub show_pin_to_screen: bool,
    pub show_plain_paste: bool,
    pub show_favorite: bool,
    pub show_pin: bool,
    pub show_delete: bool,
}

impl Default for ClipboardItemDisplayConfig {
    fn default() -> Self {
        Self {
            info_visibility: ClipboardItemRegionVisibility::Always,
            toolbar_visibility: ClipboardItemRegionVisibility::Always,
            actions_visibility: ClipboardItemRegionVisibility::Hover,
            pinned_border: true,
            pasted_border: true,
            show_source: true,
            show_shortcut: true,
            show_time: true,
            show_length: true,
            show_edit: true,
            show_pin_to_screen: true,
            show_plain_paste: true,
            show_favorite: true,
            show_pin: true,
            show_delete: true,
        }
    }
}

impl ClipboardItemDisplayConfig {
    pub const fn shows_info_row(self) -> bool {
        !matches!(self.info_visibility, ClipboardItemRegionVisibility::Hidden)
            && (self.show_time || self.show_length)
    }

    pub fn preset(self) -> Option<ClipboardItemDisplayPreset> {
        ClipboardItemDisplayPreset::ALL.into_iter().find(|preset| {
            let target = preset.config();
            self.info_visibility == target.info_visibility
                && self.toolbar_visibility == target.toolbar_visibility
                && self.actions_visibility == target.actions_visibility
                && self.show_source == target.show_source
                && self.show_shortcut == target.show_shortcut
                && self.show_time == target.show_time
                && self.show_length == target.show_length
                && self.show_edit == target.show_edit
                && self.show_pin_to_screen == target.show_pin_to_screen
                && self.show_plain_paste == target.show_plain_paste
                && self.show_favorite == target.show_favorite
                && self.show_pin == target.show_pin
                && self.show_delete == target.show_delete
        })
    }

    pub fn apply_preset(&mut self, preset: ClipboardItemDisplayPreset) {
        let pinned_border = self.pinned_border;
        let pasted_border = self.pasted_border;
        *self = preset.config();
        self.pinned_border = pinned_border;
        self.pasted_border = pasted_border;
    }
}

/// Single-pane or History | Favorites dual-pane layout mode.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardListLayout {
    #[default]
    Single,
    SideBySide,
    Stacked,
}

impl ClipboardListLayout {
    pub const ALL: [Self; 3] = [Self::Single, Self::SideBySide, Self::Stacked];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Single => "单栏",
            Self::SideBySide => "左右分栏",
            Self::Stacked => "上下分栏",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Single => Self::SideBySide,
            Self::SideBySide => Self::Stacked,
            Self::Stacked => Self::Single,
        }
    }
}

/// Group 3 UI presentation, layout, interaction, and material preferences.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ClipboardUiPreferences {
    pub item_display: ClipboardItemDisplayConfig,
    pub list_layout: ClipboardListLayout,
    /// Split ratio in basis points (2500..=7500 -> 0.25..=0.75, default 5000 = 0.50).
    pub split_ratio_bp: u16,
    pub heat_scrollbar_enabled: bool,
    pub smooth_scroll_enabled: bool,
    pub materials_tab_enabled: bool,
    pub horizontal_edge_auto_layout: bool,
    pub floating_toolbar_bottom_px: u16,
    pub recent_emojis: Vec<String>,
    pub recent_symbols: Vec<String>,
    pub view_tab_order: Vec<String>,
    pub quick_filter_order: Vec<String>,
}

impl Default for ClipboardUiPreferences {
    fn default() -> Self {
        Self {
            item_display: ClipboardItemDisplayConfig::default(),
            list_layout: ClipboardListLayout::Single,
            split_ratio_bp: Self::DEFAULT_SPLIT_RATIO_BP,
            heat_scrollbar_enabled: true,
            smooth_scroll_enabled: true,
            materials_tab_enabled: true,
            horizontal_edge_auto_layout: true,
            floating_toolbar_bottom_px: Self::DEFAULT_FLOATING_TOOLBAR_BOTTOM_PX,
            recent_emojis: Vec::new(),
            recent_symbols: Vec::new(),
            view_tab_order: Self::DEFAULT_VIEW_TAB_ORDER
                .iter()
                .map(|id| (*id).to_owned())
                .collect(),
            quick_filter_order: Self::DEFAULT_QUICK_FILTER_ORDER
                .iter()
                .map(|id| (*id).to_owned())
                .collect(),
        }
    }
}

impl ClipboardUiPreferences {
    pub const MIN_SPLIT_RATIO_BP: u16 = 2500;
    pub const MAX_SPLIT_RATIO_BP: u16 = 7500;
    pub const DEFAULT_SPLIT_RATIO_BP: u16 = 5000;
    pub const MIN_FLOATING_TOOLBAR_BOTTOM_PX: u16 = 12;
    pub const MAX_FLOATING_TOOLBAR_BOTTOM_PX: u16 = 600;
    pub const DEFAULT_FLOATING_TOOLBAR_BOTTOM_PX: u16 = 16;
    pub const MAX_RECENT_GLYPHS: usize = 32;
    pub const DEFAULT_VIEW_TAB_ORDER: [&'static str; 3] = ["history", "favorites", "materials"];
    pub const DEFAULT_QUICK_FILTER_ORDER: [&'static str; 6] =
        ["text", "image", "files", "link", "unpasted", "pasted"];

    pub fn split_ratio(&self) -> f32 {
        (self
            .split_ratio_bp
            .clamp(Self::MIN_SPLIT_RATIO_BP, Self::MAX_SPLIT_RATIO_BP) as f32)
            / 10_000.0
    }

    pub fn set_split_ratio(&mut self, ratio: f32) {
        let bp = (ratio.clamp(0.25, 0.75) * 10_000.0).round() as u16;
        self.split_ratio_bp = bp.clamp(Self::MIN_SPLIT_RATIO_BP, Self::MAX_SPLIT_RATIO_BP);
    }

    pub fn record_recent_emoji(&mut self, glyph: &str) {
        Self::push_recent_glyph(&mut self.recent_emojis, glyph);
    }

    pub fn record_recent_symbol(&mut self, glyph: &str) {
        Self::push_recent_glyph(&mut self.recent_symbols, glyph);
    }

    fn push_recent_glyph(list: &mut Vec<String>, glyph: &str) {
        let trimmed = glyph.trim();
        if trimmed.is_empty() {
            return;
        }
        list.retain(|entry| entry != trimmed);
        list.insert(0, trimmed.to_owned());
        list.truncate(Self::MAX_RECENT_GLYPHS);
    }

    pub fn move_view_tab(&mut self, source: &str, target: &str) -> bool {
        Self::normalize_id_order(&mut self.view_tab_order, &Self::DEFAULT_VIEW_TAB_ORDER);
        Self::move_id_in_order(&mut self.view_tab_order, source, target)
    }

    pub fn move_quick_filter(&mut self, source: &str, target: &str) -> bool {
        Self::normalize_id_order(
            &mut self.quick_filter_order,
            &Self::DEFAULT_QUICK_FILTER_ORDER,
        );
        Self::move_id_in_order(&mut self.quick_filter_order, source, target)
    }

    fn move_id_in_order(order: &mut Vec<String>, source: &str, target: &str) -> bool {
        if source == target {
            return false;
        }
        let Some(src_idx) = order.iter().position(|id| id == source) else {
            return false;
        };
        let Some(dst_idx) = order.iter().position(|id| id == target) else {
            return false;
        };
        let moved = order.remove(src_idx);
        order.insert(dst_idx, moved);
        true
    }

    fn normalize_id_order(order: &mut Vec<String>, defaults: &[&str]) {
        let mut normalized = Vec::with_capacity(defaults.len());
        for id in order.drain(..) {
            if defaults.contains(&id.as_str()) && !normalized.contains(&id) {
                normalized.push(id);
            }
        }
        for &default_id in defaults {
            if !normalized.iter().any(|id| id == default_id) {
                normalized.push(default_id.to_owned());
            }
        }
        *order = normalized;
    }

    pub fn normalize(&mut self) {
        self.split_ratio_bp = self
            .split_ratio_bp
            .clamp(Self::MIN_SPLIT_RATIO_BP, Self::MAX_SPLIT_RATIO_BP);
        self.floating_toolbar_bottom_px = self.floating_toolbar_bottom_px.clamp(
            Self::MIN_FLOATING_TOOLBAR_BOTTOM_PX,
            Self::MAX_FLOATING_TOOLBAR_BOTTOM_PX,
        );
        Self::normalize_recent_glyphs(&mut self.recent_emojis);
        Self::normalize_recent_glyphs(&mut self.recent_symbols);
        Self::normalize_id_order(&mut self.view_tab_order, &Self::DEFAULT_VIEW_TAB_ORDER);
        Self::normalize_id_order(
            &mut self.quick_filter_order,
            &Self::DEFAULT_QUICK_FILTER_ORDER,
        );
    }

    fn normalize_recent_glyphs(list: &mut Vec<String>) {
        let mut seen = std::collections::HashSet::new();
        list.retain(|entry| {
            let trimmed = entry.trim();
            !trimmed.is_empty() && seen.insert(trimmed.to_owned())
        });
        list.truncate(Self::MAX_RECENT_GLYPHS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_display_presets_and_ui_prefs_round_trip_and_normalize() {
        for preset in ClipboardItemDisplayPreset::ALL {
            let cfg = preset.config();
            assert_eq!(cfg.preset(), Some(preset));
        }
        let mut custom = ClipboardItemDisplayPreset::Standard.config();
        custom.show_time = false;
        assert_eq!(custom.preset(), None);
        assert!(custom.shows_info_row());
        custom.show_length = false;
        assert!(!custom.shows_info_row());

        let mut prefs = ClipboardUiPreferences {
            split_ratio_bp: 100,
            floating_toolbar_bottom_px: 2,
            ..Default::default()
        };
        prefs.record_recent_emoji("😀");
        prefs.record_recent_emoji("🎉");
        prefs.record_recent_emoji("😀");
        prefs.normalize();
        assert_eq!(
            prefs.split_ratio_bp,
            ClipboardUiPreferences::MIN_SPLIT_RATIO_BP
        );
        assert!(prefs.move_view_tab("materials", "history"));
        assert_eq!(
            prefs.view_tab_order,
            vec!["materials", "history", "favorites"]
        );
        assert!(prefs.move_quick_filter("pasted", "text"));
        assert_eq!(
            prefs.quick_filter_order,
            vec!["pasted", "text", "image", "files", "link", "unpasted"]
        );
        assert!(!prefs.move_quick_filter("text", "text"));
        assert_eq!(
            prefs.floating_toolbar_bottom_px,
            ClipboardUiPreferences::MIN_FLOATING_TOOLBAR_BOTTOM_PX
        );
        assert_eq!(prefs.recent_emojis, vec!["😀".to_owned(), "🎉".to_owned()]);
        assert_eq!(
            ClipboardListLayout::Single.next(),
            ClipboardListLayout::SideBySide
        );
        assert_eq!(
            ClipboardListLayout::SideBySide.next(),
            ClipboardListLayout::Stacked
        );
        assert_eq!(
            ClipboardListLayout::Stacked.next(),
            ClipboardListLayout::Single
        );
    }

    #[test]
    fn resolve_paste_key_handles_modes_terminals_and_hotkey_conflicts() {
        assert_eq!(
            resolve_paste_key(ClipboardPasteKeyMode::Auto, "notepad.exe", false, false),
            ClipboardResolvedPasteKey::CtrlV
        );
        for terminal in [
            "putty.exe",
            "C:\\Tools\\KiTTY.EXE",
            "mintty",
            "Xshell.exe",
            "SecureCRT.exe",
            "MobaXterm.exe",
        ] {
            assert_eq!(
                resolve_paste_key(ClipboardPasteKeyMode::Auto, terminal, false, false),
                ClipboardResolvedPasteKey::ShiftInsert,
                "expected Shift+Insert for {terminal}"
            );
        }
        assert_eq!(
            resolve_paste_key(ClipboardPasteKeyMode::Auto, "notepad.exe", true, false),
            ClipboardResolvedPasteKey::ShiftInsert
        );
        assert_eq!(
            resolve_paste_key(ClipboardPasteKeyMode::Auto, "putty.exe", false, true),
            ClipboardResolvedPasteKey::CtrlV
        );
        assert_eq!(
            resolve_paste_key(ClipboardPasteKeyMode::CtrlV, "putty.exe", true, false),
            ClipboardResolvedPasteKey::CtrlV
        );
        assert_eq!(
            resolve_paste_key(
                ClipboardPasteKeyMode::ShiftInsert,
                "notepad.exe",
                false,
                true
            ),
            ClipboardResolvedPasteKey::ShiftInsert
        );
    }

    #[test]
    fn hotkey_conflict_detectors_match_exact_single_modifier_combos() {
        let ctrl_v = ClipboardHotKey::new(vec![ClipboardHotKeyModifier::Control], "V", "Ctrl+V");
        let ctrl_shift_v = ClipboardHotKey::new(
            vec![
                ClipboardHotKeyModifier::Control,
                ClipboardHotKeyModifier::Shift,
            ],
            "V",
            "Ctrl+Shift+V",
        );
        let shift_ins = ClipboardHotKey::new(
            vec![ClipboardHotKeyModifier::Shift],
            "Insert",
            "Shift+Insert",
        );
        assert!(hotkey_is_ctrl_v(&ctrl_v));
        assert!(!hotkey_is_ctrl_v(&ctrl_shift_v));
        assert!(hotkey_is_shift_insert(&shift_ins));
        assert!(!hotkey_is_shift_insert(&ctrl_v));
    }

    #[test]
    fn app_rules_and_cleanup_rules_normalize_and_validate() {
        let mut rules = vec![
            ClipboardAppRule {
                process: "C:\\Apps\\WeChat.EXE".into(),
                disable_capture: true,
                disable_hotkeys: false,
                disable_edge_hide: false,
                image_paste_as_path: false,
            },
            ClipboardAppRule {
                process: "wechat".into(),
                disable_capture: false,
                disable_hotkeys: true,
                disable_edge_hide: true,
                image_paste_as_path: true,
            },
            ClipboardAppRule {
                process: "empty".into(),
                disable_capture: false,
                disable_hotkeys: false,
                disable_edge_hide: false,
                image_paste_as_path: false,
            },
        ];
        ClipboardAppRule::normalize_list(&mut rules);
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].process, "wechat");
        assert!(rules[0].disable_capture);
        assert!(rules[0].disable_hotkeys);
        assert!(rules[0].disable_edge_hide);
        assert!(rules[0].image_paste_as_path);

        assert!(is_text_only_terminal_process("WindowsTerminal.exe"));
        assert!(is_text_only_terminal_process("pwsh.exe"));
        assert!(!is_text_only_terminal_process("WeChat.exe"));
        assert_eq!(
            format_image_path_for_target(r"C:\My Images\shot.png", "wt.exe"),
            r#""C:\My Images\shot.png""#
        );
        assert_eq!(
            format_image_path_for_target(r"C:\My Images\shot.png", "notepad.exe"),
            r"C:\My Images\shot.png"
        );

        let presets = ClipboardCleanupRule::presets();
        assert!(presets.iter().all(ClipboardCleanupRule::is_valid));
    }
}
