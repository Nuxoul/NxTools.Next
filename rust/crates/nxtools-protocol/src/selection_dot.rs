//! Wire protocol contracts for the standalone Selection Dot (`滑动小点`) floating toolbar.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::CursorMonitorSnapshot;

pub const MAX_SELECTED_TEXT_BYTES: usize = 64 * 1024;
pub const MAX_EXCLUDED_PROCESSES: usize = 256;
pub const MAX_TARGET_URL_BYTES: usize = 8192;
pub const MAX_REGISTRY_PATH_CHARS: usize = 1024;
pub const MAX_PROCESS_NAME_CHARS: usize = 260;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum SelectionDotCommand {
    Configure(SelectionDotConfigureCommand),
    PrepareSurface(SelectionDotSurfaceCommand),
    HideSurface(SelectionDotHideCommand),
    OpenRegistryPath(SelectionDotOpenRegistryCommand),
    OpenBrowserUrl(SelectionDotOpenBrowserCommand),
}

fn default_trigger_modifier() -> String {
    "none".into()
}

fn default_process_filter_mode() -> String {
    "blacklist".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionDotConfigureCommand {
    pub enabled: bool,
    pub trigger_on_drag: bool,
    pub trigger_on_double_click: bool,
    #[serde(default = "default_trigger_modifier")]
    pub trigger_modifier: String,
    pub clipboard_fallback_enabled: bool,
    pub suppress_in_fullscreen: bool,
    #[serde(default = "default_process_filter_mode")]
    pub process_filter_mode: String,
    #[serde(default)]
    pub excluded_processes: Vec<String>,
    #[serde(default)]
    pub summon_hotkey_modifiers: Vec<String>,
    #[serde(default)]
    pub summon_hotkey_key: String,
    #[serde(default)]
    pub summon_hotkey_display: String,
    #[serde(default)]
    pub dot_window_handle: i64,
    #[serde(default)]
    pub surface_active: bool,
}

impl SelectionDotConfigureCommand {
    pub fn is_valid(&self) -> bool {
        let modifier_ok = matches!(
            self.trigger_modifier.as_str(),
            "none" | "alt" | "ctrl" | "shift"
        );
        let filter_ok = matches!(self.process_filter_mode.as_str(), "blacklist" | "whitelist");
        let hotkey_ok = if self.summon_hotkey_key.trim().is_empty() {
            self.summon_hotkey_modifiers.is_empty()
        } else {
            !self.summon_hotkey_modifiers.is_empty()
                && !self.summon_hotkey_display.trim().is_empty()
                && self.summon_hotkey_modifiers.iter().all(|m| {
                    matches!(
                        m.to_ascii_lowercase().as_str(),
                        "control" | "alt" | "shift" | "win"
                    )
                })
        };
        modifier_ok
            && filter_ok
            && hotkey_ok
            && self.excluded_processes.len() <= MAX_EXCLUDED_PROCESSES
            && self.excluded_processes.iter().all(|name| {
                let trimmed = name.trim();
                !trimmed.is_empty()
                    && trimmed.chars().count() <= MAX_PROCESS_NAME_CHARS
                    && !trimmed.chars().any(char::is_control)
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionDotSurfaceCommand {
    pub window_handle: i64,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub visible: bool,
    #[serde(default)]
    pub generation: u64,
}

impl SelectionDotSurfaceCommand {
    pub fn is_valid(&self) -> bool {
        self.window_handle != 0
            && (1..=4096).contains(&self.width)
            && (1..=4096).contains(&self.height)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionDotHideCommand {
    pub window_handle: i64,
    #[serde(default)]
    pub generation: u64,
}

impl SelectionDotHideCommand {
    pub fn is_valid(&self) -> bool {
        self.window_handle != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionDotOpenRegistryCommand {
    pub path: String,
}

impl SelectionDotOpenRegistryCommand {
    pub fn is_valid(&self) -> bool {
        let trimmed = self.path.trim();
        !trimmed.is_empty()
            && trimmed.chars().count() <= MAX_REGISTRY_PATH_CHARS
            && !trimmed.chars().any(char::is_control)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionDotOpenBrowserCommand {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_browser_path: Option<String>,
}

impl SelectionDotOpenBrowserCommand {
    pub fn is_valid(&self) -> bool {
        let trimmed = self.url.trim();
        let lower = trimmed.to_ascii_lowercase();
        let url_ok = !trimmed.is_empty()
            && trimmed.len() <= MAX_TARGET_URL_BYTES
            && (lower.starts_with("http://") || lower.starts_with("https://"))
            && !trimmed.chars().any(char::is_control);
        let browser_ok = self.custom_browser_path.as_deref().is_none_or(|path| {
            let p = path.trim();
            !p.is_empty() && !p.chars().any(char::is_control)
        });
        url_ok && browser_ok
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionCaptureSource {
    Uia,
    ClipboardFallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionAnchorSource {
    UiaSelectionRect,
    CaretRect,
    CursorRelease,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionDismissReason {
    OutsidePointer,
    Wheel,
    KeyPress,
    ForegroundChanged,
    NewSelectionStarted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SelectionDotEvent {
    SelectionCaptured(SelectionCapturedEvent),
    DismissRequested(SelectionDismissEvent),
    HookHealthChanged(SelectionDotHookHealthEvent),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionCapturedEvent {
    pub session_id: Uuid,
    pub correlation_id: Uuid,
    pub captured_at_unix_ms: i64,
    pub text: String,
    pub capture_source: SelectionCaptureSource,
    pub anchor_x: i32,
    pub anchor_y: i32,
    pub anchor_source: SelectionAnchorSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_monitor: Option<CursorMonitorSnapshot>,
    pub source_window_handle: i64,
    pub source_focus_window_handle: i64,
    pub source_process_id: u32,
    #[serde(default)]
    pub source_process_name: String,
}

impl SelectionCapturedEvent {
    pub fn is_valid(&self) -> bool {
        !self.session_id.is_nil()
            && !self.correlation_id.is_nil()
            && !self.text.trim().is_empty()
            && self.text.len() <= MAX_SELECTED_TEXT_BYTES
            && !self.text.contains('\0')
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionDismissEvent {
    pub reason: SelectionDismissReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionDotHookHealthEvent {
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_error_code: Option<i32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Envelope, Message, PlatformCommand, PlatformEvent};

    #[test]
    fn selection_dot_commands_roundtrip_and_reject_unknown_fields() {
        let configure = SelectionDotConfigureCommand {
            enabled: true,
            trigger_on_drag: true,
            trigger_on_double_click: true,
            trigger_modifier: "alt".into(),
            clipboard_fallback_enabled: true,
            suppress_in_fullscreen: true,
            process_filter_mode: "whitelist".into(),
            excluded_processes: vec!["code".into()],
            summon_hotkey_modifiers: vec!["alt".into()],
            summon_hotkey_key: "Q".into(),
            summon_hotkey_display: "Alt+Q".into(),
            dot_window_handle: 42,
            surface_active: true,
        };
        assert!(configure.is_valid());
        let envelope = Envelope::new(Message::PlatformCommand(PlatformCommand::SelectionDot(
            SelectionDotCommand::Configure(configure.clone()),
        )));
        let line = envelope.encode_line().expect("encode envelope");
        let decoded = Envelope::decode_line(&line).expect("decode envelope");
        assert_eq!(decoded, envelope);

        let unknown = r#"{"action":"configure","enabled":true,"trigger_on_drag":true,"trigger_on_double_click":true,"clipboard_fallback_enabled":true,"suppress_in_fullscreen":true,"extra":1}"#;
        assert!(serde_json::from_str::<SelectionDotCommand>(unknown).is_err());

        let bad_surface = SelectionDotSurfaceCommand {
            window_handle: 0,
            x: 10,
            y: 20,
            width: 24,
            height: 24,
            visible: true,
            generation: 1,
        };
        assert!(!bad_surface.is_valid());

        let bad_browser = SelectionDotOpenBrowserCommand {
            url: "file:///C:/Windows/win.ini".into(),
            custom_browser_path: None,
        };
        assert!(!bad_browser.is_valid());

        let ok_browser = SelectionDotOpenBrowserCommand {
            url: "https://example.com".into(),
            custom_browser_path: Some(r"C:\Program Files\Browser\browser.exe".into()),
        };
        assert!(ok_browser.is_valid());
    }

    #[test]
    fn selection_dot_events_roundtrip_and_enforce_text_budget() {
        let captured = SelectionCapturedEvent {
            session_id: Uuid::new_v4(),
            correlation_id: Uuid::new_v4(),
            captured_at_unix_ms: 1_735_000_000_000,
            text: "https://example.com".into(),
            capture_source: SelectionCaptureSource::Uia,
            anchor_x: 640,
            anchor_y: 420,
            anchor_source: SelectionAnchorSource::UiaSelectionRect,
            cursor_monitor: None,
            source_window_handle: 100,
            source_focus_window_handle: 101,
            source_process_id: 2000,
            source_process_name: "chrome".into(),
        };
        assert!(captured.is_valid());

        let envelope = Envelope::new(Message::PlatformEvent(PlatformEvent::SelectionDot(
            SelectionDotEvent::SelectionCaptured(captured),
        )));
        let line = envelope.encode_line().expect("encode envelope");
        let decoded = Envelope::decode_line(&line).expect("decode envelope");
        assert_eq!(decoded, envelope);

        let oversized = SelectionCapturedEvent {
            session_id: Uuid::new_v4(),
            correlation_id: Uuid::new_v4(),
            captured_at_unix_ms: 1,
            text: "a".repeat(MAX_SELECTED_TEXT_BYTES + 1),
            capture_source: SelectionCaptureSource::ClipboardFallback,
            anchor_x: 0,
            anchor_y: 0,
            anchor_source: SelectionAnchorSource::CursorRelease,
            cursor_monitor: None,
            source_window_handle: 1,
            source_focus_window_handle: 1,
            source_process_id: 1,
            source_process_name: String::new(),
        };
        assert!(!oversized.is_valid());
    }
}
