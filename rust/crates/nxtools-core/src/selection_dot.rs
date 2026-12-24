//! Durable configuration, presets, normalization, and validation for the
//! standalone Selection Dot (`滑动小点`) floating toolbar under Other Tools.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

pub const MIN_AUTO_HIDE_SECONDS: u8 = 2;
pub const MAX_AUTO_HIDE_SECONDS: u8 = 120;
pub const DEFAULT_AUTO_HIDE_SECONDS: u8 = 64;
pub const MIN_DOT_SIZE_PX: u8 = 16;
pub const MAX_DOT_SIZE_PX: u8 = 36;
pub const DEFAULT_DOT_SIZE_PX: u8 = 22;
pub const MAX_SEARCH_ENGINES: usize = 32;
pub const MAX_CUSTOM_ACTIONS: usize = 16;
pub const MAX_EXCLUDED_PROCESSES: usize = 256;
pub const MAX_ENGINE_NAME_CHARS: usize = 32;
pub const MAX_CUSTOM_ACTION_NAME_CHARS: usize = 16;
pub const MAX_URL_TEMPLATE_LEN: usize = 2048;

fn default_true() -> bool {
    true
}

fn default_dot_size_px() -> u8 {
    DEFAULT_DOT_SIZE_PX
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionDotDirection {
    #[default]
    AutoHorizontal,
    AutoVertical,
    HorizontalOnly,
    VerticalOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionDotButtonStyle {
    #[default]
    IconAndLabel,
    IconOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionDotClickAction {
    #[default]
    Expand,
    SmartOpenOrExpand,
    Search,
    Translate,
    Copy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionDotTriggerModifier {
    #[default]
    None,
    Alt,
    Ctrl,
    Shift,
}

impl SelectionDotTriggerModifier {
    pub const fn wire_value(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Alt => "alt",
            Self::Ctrl => "ctrl",
            Self::Shift => "shift",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionDotProcessFilterMode {
    #[default]
    Blacklist,
    Whitelist,
}

impl SelectionDotProcessFilterMode {
    pub const fn wire_value(self) -> &'static str {
        match self {
            Self::Blacklist => "blacklist",
            Self::Whitelist => "whitelist",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionDotTranslateEngine {
    #[default]
    Auto,
    Edge,
    Google,
    MyMemory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionDotTranslateTarget {
    #[default]
    AutoZhEn,
    ZhHans,
    En,
    Ja,
    Ko,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionDotActionKind {
    Search,
    Translate,
    Copy,
    QuickLaunch,
}

impl SelectionDotActionKind {
    pub const ALL: [Self; 4] = [Self::Search, Self::Translate, Self::Copy, Self::QuickLaunch];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Search => "浏览器搜索",
            Self::Translate => "划词翻译",
            Self::Copy => "复制文本",
            Self::QuickLaunch => "快找搜索",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomQuickActionEntry {
    pub id: String,
    pub name: String,
    pub url_template: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl CustomQuickActionEntry {
    pub fn build_url(&self, query: &str) -> String {
        let encoded = percent_encode_query(query);
        self.url_template.replace("%s", &encoded)
    }
}

pub fn default_custom_action_presets() -> Vec<CustomQuickActionEntry> {
    vec![
        CustomQuickActionEntry {
            id: "preset-deepl".into(),
            name: "DeepL".into(),
            url_template: "https://www.deepl.com/translator#auto/zh/%s".into(),
            enabled: true,
        },
        CustomQuickActionEntry {
            id: "preset-baidu-fanyi".into(),
            name: "百度翻译".into(),
            url_template: "https://fanyi.baidu.com/#auto/zh/%s".into(),
            enabled: true,
        },
        CustomQuickActionEntry {
            id: "preset-wikipedia".into(),
            name: "维基百科".into(),
            url_template: "https://zh.wikipedia.org/w/index.php?search=%s".into(),
            enabled: true,
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectionDotActionItem {
    pub kind: SelectionDotActionKind,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

pub fn default_persistent_actions() -> Vec<SelectionDotActionItem> {
    SelectionDotActionKind::ALL
        .into_iter()
        .map(|kind| SelectionDotActionItem {
            kind,
            enabled: true,
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum SelectionDotBrowserMode {
    #[default]
    SystemDefault,
    CustomExecutable {
        path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchEngineEntry {
    pub id: String,
    pub name: String,
    pub url_template: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl SearchEngineEntry {
    /// Builds a final search URL by percent-encoding UTF-8 bytes of `query`
    /// (preserving RFC 3986 unreserved ASCII characters) and substituting `%s`.
    pub fn build_search_url(&self, query: &str) -> String {
        let encoded = percent_encode_query(query);
        self.url_template.replace("%s", &encoded)
    }
}

pub fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for byte in input.as_bytes() {
        let unreserved = matches!(
            *byte,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~'
        );
        if unreserved {
            out.push(*byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub fn default_search_engines() -> Vec<SearchEngineEntry> {
    vec![
        SearchEngineEntry {
            id: "bing".into(),
            name: "必应".into(),
            url_template: "https://cn.bing.com/search?q=%s".into(),
            enabled: true,
        },
        SearchEngineEntry {
            id: "baidu".into(),
            name: "百度".into(),
            url_template: "https://www.baidu.com/s?wd=%s".into(),
            enabled: true,
        },
        SearchEngineEntry {
            id: "google".into(),
            name: "Google".into(),
            url_template: "https://www.google.com/search?q=%s".into(),
            enabled: true,
        },
        SearchEngineEntry {
            id: "github".into(),
            name: "GitHub".into(),
            url_template: "https://github.com/search?q=%s".into(),
            enabled: true,
        },
        SearchEngineEntry {
            id: "zhihu".into(),
            name: "知乎".into(),
            url_template: "https://www.zhihu.com/search?type=content&q=%s".into(),
            enabled: true,
        },
        SearchEngineEntry {
            id: "bilibili".into(),
            name: "B站".into(),
            url_template: "https://search.bilibili.com/all?keyword=%s".into(),
            enabled: true,
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SmartRecognitionToggles {
    #[serde(default = "default_true")]
    pub cloud_drive: bool,
    #[serde(default = "default_true")]
    pub web_url: bool,
    #[serde(default = "default_true")]
    pub local_path: bool,
    #[serde(default = "default_true")]
    pub download_uri: bool,
    #[serde(default = "default_true")]
    pub ipv4: bool,
    #[serde(default = "default_true")]
    pub bilibili_id: bool,
    #[serde(default = "default_true")]
    pub doi: bool,
    #[serde(default = "default_true")]
    pub registry_path: bool,
    #[serde(default = "default_true")]
    pub email: bool,
    #[serde(default = "default_true")]
    pub arithmetic: bool,
    #[serde(default = "default_true")]
    pub currency: bool,
    #[serde(default = "default_true")]
    pub color: bool,
    #[serde(default = "default_true")]
    pub timestamp: bool,
    #[serde(default = "default_true")]
    pub encoding_decode: bool,
    #[serde(default)]
    pub courier: bool,
    #[serde(default)]
    pub qq_number: bool,
    #[serde(default)]
    pub safe_commands: bool,
}

impl Default for SmartRecognitionToggles {
    fn default() -> Self {
        Self {
            cloud_drive: true,
            web_url: true,
            local_path: true,
            download_uri: true,
            ipv4: true,
            bilibili_id: true,
            doi: true,
            registry_path: true,
            email: true,
            arithmetic: true,
            currency: true,
            color: true,
            timestamp: true,
            encoding_decode: true,
            courier: false,
            qq_number: false,
            safe_commands: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SelectionDotSettings {
    pub enabled: bool,
    pub trigger_on_drag: bool,
    pub trigger_on_double_click: bool,
    #[serde(default)]
    pub trigger_modifier: SelectionDotTriggerModifier,
    #[serde(default)]
    pub dot_click_action: SelectionDotClickAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summon_hotkey: Option<crate::ClipboardHotKey>,
    pub clipboard_fallback_enabled: bool,
    pub suppress_in_fullscreen: bool,
    pub dot_auto_hide_seconds: u8,
    #[serde(default = "default_dot_size_px")]
    pub dot_size_px: u8,
    pub direction: SelectionDotDirection,
    pub button_style: SelectionDotButtonStyle,
    pub show_smart_actions: bool,
    pub show_download_action: bool,
    pub show_inline_results: bool,
    pub persistent_actions: Vec<SelectionDotActionItem>,
    #[serde(default)]
    pub custom_actions: Vec<CustomQuickActionEntry>,
    #[serde(default)]
    pub translate_engine: SelectionDotTranslateEngine,
    #[serde(default)]
    pub translate_target: SelectionDotTranslateTarget,
    pub default_search_engine_id: String,
    pub search_engines: Vec<SearchEngineEntry>,
    pub browser_mode: SelectionDotBrowserMode,
    pub recognition: SmartRecognitionToggles,
    #[serde(default)]
    pub process_filter_mode: SelectionDotProcessFilterMode,
    pub excluded_processes: Vec<String>,
}

impl Default for SelectionDotSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            trigger_on_drag: true,
            trigger_on_double_click: true,
            trigger_modifier: SelectionDotTriggerModifier::None,
            dot_click_action: SelectionDotClickAction::Expand,
            summon_hotkey: None,
            clipboard_fallback_enabled: true,
            suppress_in_fullscreen: true,
            dot_auto_hide_seconds: DEFAULT_AUTO_HIDE_SECONDS,
            dot_size_px: DEFAULT_DOT_SIZE_PX,
            direction: SelectionDotDirection::AutoHorizontal,
            button_style: SelectionDotButtonStyle::IconAndLabel,
            show_smart_actions: true,
            show_download_action: true,
            show_inline_results: true,
            persistent_actions: default_persistent_actions(),
            custom_actions: Vec::new(),
            translate_engine: SelectionDotTranslateEngine::Auto,
            translate_target: SelectionDotTranslateTarget::AutoZhEn,
            default_search_engine_id: "bing".into(),
            search_engines: default_search_engines(),
            browser_mode: SelectionDotBrowserMode::SystemDefault,
            recognition: SmartRecognitionToggles::default(),
            process_filter_mode: SelectionDotProcessFilterMode::Blacklist,
            excluded_processes: Vec::new(),
        }
    }
}

impl SelectionDotSettings {
    pub fn normalize(&mut self) {
        // Normalize persistent actions: deduplicate and ensure all known kinds exist.
        let mut seen_actions = HashSet::new();
        self.persistent_actions
            .retain(|item| seen_actions.insert(item.kind));
        for kind in SelectionDotActionKind::ALL {
            if seen_actions.insert(kind) {
                self.persistent_actions.push(SelectionDotActionItem {
                    kind,
                    enabled: true,
                });
            }
        }

        // Normalize custom quick actions: trim fields.
        for action in &mut self.custom_actions {
            action.id = action.id.trim().to_owned();
            action.name = action.name.trim().to_owned();
            action.url_template = action.url_template.trim().to_owned();
        }

        // Normalize search engines: trim fields.
        for engine in &mut self.search_engines {
            engine.id = engine.id.trim().to_owned();
            engine.name = engine.name.trim().to_owned();
            engine.url_template = engine.url_template.trim().to_owned();
        }
        self.default_search_engine_id = self.default_search_engine_id.trim().to_owned();
        if !self
            .search_engines
            .iter()
            .any(|engine| engine.enabled && engine.id == self.default_search_engine_id)
            && let Some(first_enabled) = self.search_engines.iter().find(|engine| engine.enabled)
        {
            self.default_search_engine_id = first_enabled.id.clone();
        }

        if let SelectionDotBrowserMode::CustomExecutable { path } = &mut self.browser_mode {
            *path = path.trim().to_owned();
        }

        // Normalize excluded process names (lowercase, filename only, strip .exe, deduplicate).
        let mut seen_processes = HashSet::new();
        let mut normalized = Vec::with_capacity(self.excluded_processes.len());
        for raw in &self.excluded_processes {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let entry =
                crate::normalize_excluded_process(trimmed).unwrap_or_else(|_| trimmed.to_owned());
            if !entry.is_empty() && seen_processes.insert(entry.clone()) {
                normalized.push(entry);
            }
        }
        self.excluded_processes = normalized;
    }

    pub fn validate(&self) -> Result<(), String> {
        if !(MIN_AUTO_HIDE_SECONDS..=MAX_AUTO_HIDE_SECONDS).contains(&self.dot_auto_hide_seconds) {
            return Err(format!(
                "小点自动隐藏时间必须在 {MIN_AUTO_HIDE_SECONDS} 到 {MAX_AUTO_HIDE_SECONDS} 秒之间"
            ));
        }
        if !(MIN_DOT_SIZE_PX..=MAX_DOT_SIZE_PX).contains(&self.dot_size_px) {
            return Err(format!(
                "小圆点大小必须在 {MIN_DOT_SIZE_PX} 到 {MAX_DOT_SIZE_PX} px 之间"
            ));
        }

        if self.search_engines.is_empty() {
            return Err("至少需要保留一个搜索引擎".into());
        }
        if self.search_engines.len() > MAX_SEARCH_ENGINES {
            return Err(format!("搜索引擎数量不能超过 {MAX_SEARCH_ENGINES} 个"));
        }

        let mut seen_ids = HashSet::new();
        let mut enabled_count = 0usize;
        for engine in &self.search_engines {
            let id = engine.id.trim();
            if id.is_empty() || id.chars().any(char::is_control) {
                return Err("搜索引擎标识不能为空或包含控制字符".into());
            }
            if !seen_ids.insert(id.to_owned()) {
                return Err(format!("存在重复的搜索引擎标识：{id}"));
            }
            let name = engine.name.trim();
            if name.is_empty()
                || name.chars().count() > MAX_ENGINE_NAME_CHARS
                || name.chars().any(char::is_control)
            {
                return Err(format!(
                    "搜索引擎名称不能为空且不能超过 {MAX_ENGINE_NAME_CHARS} 个字符"
                ));
            }
            validate_search_url_template(&engine.url_template)?;
            if engine.enabled {
                enabled_count += 1;
            }
        }
        if enabled_count == 0 {
            return Err("至少需要启用一个搜索引擎".into());
        }

        if self.custom_actions.len() > MAX_CUSTOM_ACTIONS {
            return Err(format!(
                "自定义快捷动作数量不能超过 {MAX_CUSTOM_ACTIONS} 个"
            ));
        }
        let mut seen_custom_ids = HashSet::new();
        for action in &self.custom_actions {
            let id = action.id.trim();
            if id.is_empty() || id.chars().any(char::is_control) {
                return Err("自定义快捷动作标识不能为空或包含控制字符".into());
            }
            if !seen_custom_ids.insert(id.to_owned()) {
                return Err(format!("存在重复的自定义快捷动作标识：{id}"));
            }
            let name = action.name.trim();
            if name.is_empty()
                || name.chars().count() > MAX_CUSTOM_ACTION_NAME_CHARS
                || name.chars().any(char::is_control)
            {
                return Err(format!(
                    "自定义快捷动作名称不能为空且不能超过 {MAX_CUSTOM_ACTION_NAME_CHARS} 个字符"
                ));
            }
            validate_search_url_template(&action.url_template)?;
        }

        if let Some(hotkey) = &self.summon_hotkey
            && (hotkey.modifiers.is_empty()
                || hotkey.key.trim().is_empty()
                || hotkey.display.trim().is_empty())
        {
            return Err("键盘选词呼出快捷键必须包含至少一个修饰键和主键".into());
        }

        if let SelectionDotBrowserMode::CustomExecutable { path } = &self.browser_mode {
            validate_custom_browser_path(path)?;
        }

        if self.excluded_processes.len() > MAX_EXCLUDED_PROCESSES {
            return Err(format!(
                "黑名单应用数量不能超过 {MAX_EXCLUDED_PROCESSES} 个"
            ));
        }
        for process in &self.excluded_processes {
            let trimmed = process.trim();
            if trimmed.is_empty()
                || trimmed
                    .chars()
                    .any(|c| c.is_control() || "<>:\"|?*;,".contains(c))
            {
                return Err("请输入有效的应用进程名，例如 notepad.exe".into());
            }
        }

        Ok(())
    }

    pub fn effective_default_engine(&self) -> Option<&SearchEngineEntry> {
        self.search_engines
            .iter()
            .find(|engine| engine.enabled && engine.id == self.default_search_engine_id)
            .or_else(|| self.search_engines.iter().find(|engine| engine.enabled))
    }

    pub fn enabled_search_engines(&self) -> Vec<&SearchEngineEntry> {
        self.search_engines
            .iter()
            .filter(|engine| engine.enabled)
            .collect()
    }

    pub fn enabled_custom_actions(&self) -> Vec<&CustomQuickActionEntry> {
        self.custom_actions
            .iter()
            .filter(|action| action.enabled)
            .collect()
    }
}

pub fn validate_search_url_template(template: &str) -> Result<(), String> {
    let trimmed = template.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_TEMPLATE_LEN {
        return Err("搜索网址模板不能为空且不能过长".into());
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err("搜索网址模板不能包含空白或控制字符".into());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("搜索网址模板必须以 http:// 或 https:// 开头".into());
    }
    if !trimmed.contains("%s") {
        return Err("搜索网址模板必须包含 %s 作为搜索词占位符".into());
    }
    Ok(())
}

pub fn validate_custom_browser_path(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err("请输入有效的自定义浏览器可执行文件路径".into());
    }
    let has_drive = trimmed.len() >= 3
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
        && matches!(trimmed.as_bytes()[2], b'\\' | b'/');
    let has_unc = trimmed.starts_with("\\\\");
    if !(has_drive || has_unc) || !trimmed.to_ascii_lowercase().ends_with(".exe") {
        return Err("自定义浏览器路径必须是绝对 .exe 文件路径".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppConfig;

    #[test]
    fn defaults_match_phase1_contract() {
        let settings = SelectionDotSettings::default();
        assert!(!settings.enabled);
        assert!(settings.trigger_on_drag);
        assert!(settings.trigger_on_double_click);
        assert!(settings.clipboard_fallback_enabled);
        assert!(settings.suppress_in_fullscreen);
        assert_eq!(settings.dot_auto_hide_seconds, DEFAULT_AUTO_HIDE_SECONDS);
        assert_eq!(settings.dot_size_px, DEFAULT_DOT_SIZE_PX);
        assert_eq!(settings.direction, SelectionDotDirection::AutoHorizontal);
        assert_eq!(settings.button_style, SelectionDotButtonStyle::IconAndLabel);
        assert_eq!(settings.default_search_engine_id, "bing");
        assert_eq!(settings.search_engines.len(), 6);
        assert!(settings.recognition.cloud_drive);
        assert!(settings.recognition.arithmetic);
        assert!(!settings.recognition.courier);
        assert!(!settings.recognition.qq_number);
        assert!(!settings.recognition.safe_commands);
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn validation_rejects_invalid_templates_dwell_browser_and_process() {
        let mut bad_dwell = SelectionDotSettings {
            dot_auto_hide_seconds: 1,
            ..Default::default()
        };
        assert!(bad_dwell.validate().is_err());
        bad_dwell.dot_auto_hide_seconds = MAX_AUTO_HIDE_SECONDS + 1;
        assert!(bad_dwell.validate().is_err());

        let mut bad_size = SelectionDotSettings {
            dot_size_px: MIN_DOT_SIZE_PX - 1,
            ..Default::default()
        };
        assert!(bad_size.validate().is_err());
        bad_size.dot_size_px = MAX_DOT_SIZE_PX + 1;
        assert!(bad_size.validate().is_err());
        bad_size.dot_size_px = 28;
        assert!(bad_size.validate().is_ok());

        let mut bad_template = SelectionDotSettings::default();
        bad_template.search_engines[0].url_template = "https://example.com/search".into();
        assert!(bad_template.validate().is_err());

        bad_template.search_engines[0].url_template = "javascript:alert(%s)".into();
        assert!(bad_template.validate().is_err());

        let mut no_enabled = SelectionDotSettings::default();
        for engine in &mut no_enabled.search_engines {
            engine.enabled = false;
        }
        assert!(no_enabled.validate().is_err());

        let bad_browser = SelectionDotSettings {
            browser_mode: SelectionDotBrowserMode::CustomExecutable {
                path: "chrome.exe".into(),
            },
            ..Default::default()
        };
        assert!(bad_browser.validate().is_err());

        let good_browser = SelectionDotSettings {
            browser_mode: SelectionDotBrowserMode::CustomExecutable {
                path: r"C:\Program Files\Google\Chrome\Application\chrome.exe".into(),
            },
            ..Default::default()
        };
        assert!(good_browser.validate().is_ok());

        let mut bad_proc = SelectionDotSettings {
            excluded_processes: vec!["bad*name".into()],
            ..Default::default()
        };
        bad_proc.normalize();
        assert!(bad_proc.validate().is_err());
    }

    #[test]
    fn normalize_deduplicates_processes_actions_and_fixes_default_engine() {
        let mut settings = SelectionDotSettings {
            persistent_actions: vec![SelectionDotActionItem {
                kind: SelectionDotActionKind::Copy,
                enabled: false,
            }],
            default_search_engine_id: "missing".into(),
            excluded_processes: vec![
                r"C:\Windows\Notepad.EXE".into(),
                "notepad".into(),
                "Code.exe".into(),
            ],
            ..Default::default()
        };
        settings.normalize();
        assert!(settings.validate().is_ok());
        assert_eq!(settings.default_search_engine_id, "bing");
        assert_eq!(settings.excluded_processes, vec!["notepad", "code"]);
        assert_eq!(settings.persistent_actions.len(), 4);
        assert_eq!(
            settings.persistent_actions[0].kind,
            SelectionDotActionKind::Copy
        );
        assert!(!settings.persistent_actions[0].enabled);
        assert!(
            settings
                .persistent_actions
                .iter()
                .any(|a| a.kind == SelectionDotActionKind::Translate && a.enabled)
        );
    }

    #[test]
    fn search_url_builder_percent_encodes_utf8_and_reserved_chars() {
        let engine = &default_search_engines()[0];
        let url = engine.build_search_url("Rust C++ 中文 & a=b");
        assert_eq!(
            url,
            "https://cn.bing.com/search?q=Rust%20C%2B%2B%20%E4%B8%AD%E6%96%87%20%26%20a%3Db"
        );
    }

    #[test]
    fn backward_compatible_deserialization_uses_defaults() {
        let parsed: SelectionDotSettings = serde_json::from_str("{}").expect("empty object");
        assert_eq!(parsed, SelectionDotSettings::default());
    }

    #[test]
    fn locked_section_update_preserves_unrelated_config_sections() {
        let dir = std::env::temp_dir().join(format!(
            "nxtools-selection-dot-core-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock after unix epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("config.json");

        let mut initial = AppConfig::default();
        initial.blue_light_filter.enabled = true;
        initial.blue_light_filter.manual_kelvin = 4200;
        initial.save_to(&path).expect("save initial config");

        let mut updated_dot = SelectionDotSettings {
            enabled: true,
            button_style: SelectionDotButtonStyle::IconOnly,
            direction: SelectionDotDirection::AutoVertical,
            dot_auto_hide_seconds: 6,
            ..Default::default()
        };
        updated_dot.excluded_processes.push("WeChat.exe".into());

        let merged =
            AppConfig::update_selection_dot_settings(&path, updated_dot).expect("update config");
        assert!(merged.selection_dot.enabled);
        assert_eq!(
            merged.selection_dot.button_style,
            SelectionDotButtonStyle::IconOnly
        );
        assert_eq!(merged.selection_dot.excluded_processes, vec!["wechat"]);
        assert!(merged.blue_light_filter.enabled);
        assert_eq!(merged.blue_light_filter.manual_kelvin, 4200);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
