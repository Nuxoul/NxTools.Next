//! Wire protocol contracts for the standalone blue-light filter under Other Tools.

use serde::{Deserialize, Serialize};

pub const MIN_KELVIN: u16 = 2000;
pub const MAX_KELVIN: u16 = 6500;
pub const MAX_TRANSITION_MS: u32 = 5_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BlueLightFilterCommand {
    Apply(BlueLightFilterApplyCommand),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlueLightFilterApplyCommand {
    pub active: bool,
    pub kelvin: u16,
    pub transition_ms: u32,
    pub suppress_in_fullscreen: bool,
}

impl BlueLightFilterApplyCommand {
    pub fn is_valid(&self) -> bool {
        (MIN_KELVIN..=MAX_KELVIN).contains(&self.kelvin) && self.transition_ms <= MAX_TRANSITION_MS
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlueLightFilterNativeState {
    #[default]
    Inactive,
    Applied,
    PausedFullscreen,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlueLightFilterBackendKind {
    #[default]
    None,
    Magnification,
    GdiGamma,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlueLightFilterEvent {
    pub state: BlueLightFilterNativeState,
    pub backend: BlueLightFilterBackendKind,
    pub applied_kelvin: u16,
    pub fullscreen_suppressed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_error_code: Option<i32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Envelope, Message, PlatformCommand, PlatformEvent};

    #[test]
    fn apply_command_roundtrips_and_validates_bounds() {
        let cmd = BlueLightFilterApplyCommand {
            active: true,
            kelvin: 3600,
            transition_ms: 400,
            suppress_in_fullscreen: true,
        };
        assert!(cmd.is_valid());

        let envelope = Envelope::new(Message::PlatformCommand(PlatformCommand::BlueLightFilter(
            BlueLightFilterCommand::Apply(cmd),
        )));
        let line = envelope.encode_line().expect("encode command");
        assert!(line.contains("\"command\":\"blue_light_filter\""));
        assert!(line.contains("\"action\":\"apply\""));

        let decoded = Envelope::decode_line(&line).expect("decode command");
        assert_eq!(decoded, envelope);

        assert!(
            !BlueLightFilterApplyCommand {
                active: true,
                kelvin: 1500,
                transition_ms: 0,
                suppress_in_fullscreen: true,
            }
            .is_valid()
        );
        assert!(
            !BlueLightFilterApplyCommand {
                active: true,
                kelvin: 3600,
                transition_ms: 6000,
                suppress_in_fullscreen: true,
            }
            .is_valid()
        );
    }

    #[test]
    fn event_roundtrips_and_rejects_unknown_fields() {
        let event = BlueLightFilterEvent {
            state: BlueLightFilterNativeState::PausedFullscreen,
            backend: BlueLightFilterBackendKind::Magnification,
            applied_kelvin: 6500,
            fullscreen_suppressed: true,
            reason: Some("fullscreen_borderless".into()),
            native_error_code: None,
        };
        let envelope = Envelope::new(Message::PlatformEvent(PlatformEvent::BlueLightFilter(
            event,
        )));
        let line = envelope.encode_line().expect("encode event");
        assert!(line.contains("\"event\":\"blue_light_filter\""));

        let decoded = Envelope::decode_line(&line).expect("decode event");
        assert_eq!(decoded, envelope);

        let unknown = r#"{"state":"applied","backend":"magnification","applied_kelvin":3600,"fullscreen_suppressed":false,"extra":1}"#;
        assert!(serde_json::from_str::<BlueLightFilterEvent>(unknown).is_err());
    }
}
