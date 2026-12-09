//! Wire protocol contracts for standalone mouse gestures.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::CursorMonitorSnapshot;

pub const MAX_EXCLUDED_PROCESSES: usize = 256;
pub const MAX_PATTERN_LEN: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseGestureTriggerButton {
    #[default]
    Right,
    Middle,
    X1,
    X2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MouseGesturePoint {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum MouseGestureCommand {
    Configure(MouseGestureConfigureCommand),
    ExecuteAction(MouseGestureExecuteCommand),
    PrepareOverlay(MouseGestureOverlayCommand),
    HideOverlay(MouseGestureHideOverlayCommand),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MouseGestureConfigureCommand {
    pub enabled: bool,
    pub paused: bool,
    #[serde(default)]
    pub trigger_button: MouseGestureTriggerButton,
    #[serde(default = "default_true")]
    pub track_trail: bool,
    pub threshold_dip: u32,
    pub segment_dip: u32,
    pub suppress_in_fullscreen: bool,
    #[serde(default)]
    pub excluded_processes: Vec<String>,
    #[serde(default)]
    pub recording: bool,
}

fn default_true() -> bool {
    true
}

impl MouseGestureConfigureCommand {
    pub fn is_valid(&self) -> bool {
        (8..=64).contains(&self.threshold_dip)
            && (14..=120).contains(&self.segment_dip)
            && self.excluded_processes.len() <= MAX_EXCLUDED_PROCESSES
            && self
                .excluded_processes
                .iter()
                .all(|name| !name.trim().is_empty() && !name.chars().any(char::is_control))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MouseGestureOverlayCommand {
    pub window_handle: i64,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub visible: bool,
    #[serde(default)]
    pub generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<Uuid>,
}

impl MouseGestureOverlayCommand {
    pub fn is_valid(&self) -> bool {
        self.window_handle != 0 && self.width > 0 && self.height > 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MouseGestureHideOverlayCommand {
    pub window_handle: i64,
    #[serde(default)]
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseGestureWindowOp {
    ToggleMaximize,
    Minimize,
    Close,
    ToggleTopmost,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MouseGestureNativeAction {
    Shortcut {
        #[serde(default)]
        modifiers: Vec<String>,
        key: String,
    },
    WindowOperation {
        operation: MouseGestureWindowOp,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MouseGestureExecuteCommand {
    pub session_id: Uuid,
    pub target_window_handle: i64,
    pub target_focus_window_handle: i64,
    #[serde(default)]
    pub activate_start_window: bool,
    pub native_action: MouseGestureNativeAction,
}

impl MouseGestureExecuteCommand {
    pub fn is_valid(&self) -> bool {
        if self.session_id.is_nil() {
            return false;
        }
        match &self.native_action {
            MouseGestureNativeAction::Shortcut { modifiers, key } => {
                !key.trim().is_empty()
                    && modifiers.len() <= 4
                    && modifiers
                        .iter()
                        .all(|m| matches!(m.as_str(), "Ctrl" | "Alt" | "Shift" | "Win"))
            }
            MouseGestureNativeAction::WindowOperation { .. } => self.target_window_handle != 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseGesturePhase {
    Started,
    Trail,
    Updated,
    Committed,
    Cancelled,
    HookHealth,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MouseGestureEvent {
    pub phase: MouseGesturePhase,
    pub session_id: Uuid,
    #[serde(default)]
    pub pattern: String,
    #[serde(default)]
    pub target_window_handle: i64,
    #[serde(default)]
    pub target_focus_window_handle: i64,
    #[serde(default)]
    pub target_process_id: u32,
    #[serde(default)]
    pub target_process_name: String,
    #[serde(default)]
    pub cursor_x: i32,
    #[serde(default)]
    pub cursor_y: i32,
    #[serde(default)]
    pub cursor_monitor_dpi: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_monitor: Option<CursorMonitorSnapshot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<MouseGesturePoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub native_error_code: i32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Envelope, Message, PlatformCommand, PlatformEvent};

    #[test]
    fn mouse_gesture_commands_and_events_roundtrip_strictly() {
        let configure = MouseGestureConfigureCommand {
            enabled: true,
            paused: false,
            trigger_button: MouseGestureTriggerButton::X1,
            track_trail: true,
            threshold_dip: 16,
            segment_dip: 28,
            suppress_in_fullscreen: true,
            excluded_processes: vec!["blender".into(), "msedge".into()],
            recording: false,
        };
        assert!(configure.is_valid());
        let env = Envelope::new(Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::Configure(configure.clone()),
        )));
        let line = env.encode_line().expect("encode configure");
        let decoded = Envelope::decode_line(&line).expect("decode configure");
        assert_eq!(decoded, env);

        let execute = MouseGestureExecuteCommand {
            session_id: Uuid::new_v4(),
            target_window_handle: 0x1234,
            target_focus_window_handle: 0x5678,
            activate_start_window: true,
            native_action: MouseGestureNativeAction::Shortcut {
                modifiers: vec!["Ctrl".into()],
                key: "W".into(),
            },
        };
        assert!(execute.is_valid());
        let env = Envelope::new(Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::ExecuteAction(execute),
        )));
        let line = env.encode_line().expect("encode execute");
        let decoded = Envelope::decode_line(&line).expect("decode execute");
        assert_eq!(decoded, env);

        let overlay_session = Uuid::new_v4();
        let overlay = MouseGestureOverlayCommand {
            window_handle: 0x9999,
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
            visible: true,
            generation: 1,
            session_id: Some(overlay_session),
        };
        assert!(overlay.is_valid());
        let env = Envelope::new(Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::PrepareOverlay(overlay),
        )));
        let line = env.encode_line().expect("encode overlay");
        assert_eq!(Envelope::decode_line(&line).expect("decode overlay"), env);

        let hide = MouseGestureHideOverlayCommand {
            window_handle: 0x9999,
            generation: 2,
        };
        let env = Envelope::new(Message::PlatformCommand(PlatformCommand::MouseGestures(
            MouseGestureCommand::HideOverlay(hide),
        )));
        let line = env.encode_line().expect("encode hide");
        assert_eq!(Envelope::decode_line(&line).expect("decode hide"), env);

        let event = MouseGestureEvent {
            phase: MouseGesturePhase::Trail,
            session_id: Uuid::new_v4(),
            pattern: "DR".into(),
            target_window_handle: 0x1234,
            target_focus_window_handle: 0x5678,
            target_process_id: 4242,
            target_process_name: "chrome.exe".into(),
            cursor_x: 640,
            cursor_y: 480,
            cursor_monitor_dpi: 144,
            cursor_monitor: Some(CursorMonitorSnapshot {
                display_id: 1,
                work_left: 0,
                work_top: 0,
                work_width: 1920,
                work_height: 1040,
                dpi: 144,
            }),
            points: vec![
                MouseGesturePoint { x: 600, y: 440 },
                MouseGesturePoint { x: 640, y: 480 },
            ],
            reason: None,
            native_error_code: 0,
        };
        let env = Envelope::new(Message::PlatformEvent(PlatformEvent::MouseGesture(event)));
        let line = env.encode_line().expect("encode event");
        let decoded = Envelope::decode_line(&line).expect("decode event");
        assert_eq!(decoded, env);
    }

    #[test]
    fn mouse_gesture_validation_rejects_out_of_range_and_missing_target() {
        let bad_cfg = MouseGestureConfigureCommand {
            enabled: true,
            paused: false,
            trigger_button: MouseGestureTriggerButton::Right,
            track_trail: true,
            threshold_dip: 4,
            segment_dip: 28,
            suppress_in_fullscreen: true,
            excluded_processes: Vec::new(),
            recording: false,
        };
        assert!(!bad_cfg.is_valid());

        let bad_win = MouseGestureExecuteCommand {
            session_id: Uuid::new_v4(),
            target_window_handle: 0,
            target_focus_window_handle: 0,
            activate_start_window: false,
            native_action: MouseGestureNativeAction::WindowOperation {
                operation: MouseGestureWindowOp::ToggleMaximize,
            },
        };
        assert!(!bad_win.is_valid());

        let bad_key = MouseGestureExecuteCommand {
            session_id: Uuid::new_v4(),
            target_window_handle: 10,
            target_focus_window_handle: 0,
            activate_start_window: false,
            native_action: MouseGestureNativeAction::Shortcut {
                modifiers: vec!["BadMod".into()],
                key: "W".into(),
            },
        };
        assert!(!bad_key.is_valid());
    }
}
