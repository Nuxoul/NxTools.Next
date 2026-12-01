//! A window move receipt is emitted only after the native modal move loop returns.
use super::{DesktopMoveIdentity, DesktopRect};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const RESIZE_EDGE_LEFT: u8 = 1;
pub const RESIZE_EDGE_RIGHT: u8 = 2;
pub const RESIZE_EDGE_TOP: u8 = 4;
pub const RESIZE_EDGE_BOTTOM: u8 = 8;

fn is_zero_u8(value: &u8) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopTabMoveCommand {
    pub version: u16,
    pub operation_id: Uuid,
    pub session_id: Uuid,
    pub generation: u64,
    pub source_window_handle: i64,
    pub source_process_id: u32,
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub resize_edges: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_width: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_height: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bounds: Option<DesktopRect>,
}

impl DesktopTabMoveCommand {
    pub fn is_valid(&self) -> bool {
        let base = self.identity().is_valid()
            && self.source_window_handle != 0
            && self.source_process_id != 0;
        if !base {
            return false;
        }
        if self.resize_edges == 0 {
            self.min_width.is_none() && self.min_height.is_none() && self.max_bounds.is_none()
        } else {
            (self.resize_edges & !0x0f) == 0
                && (self.resize_edges & (RESIZE_EDGE_LEFT | RESIZE_EDGE_RIGHT))
                    != (RESIZE_EDGE_LEFT | RESIZE_EDGE_RIGHT)
                && (self.resize_edges & (RESIZE_EDGE_TOP | RESIZE_EDGE_BOTTOM))
                    != (RESIZE_EDGE_TOP | RESIZE_EDGE_BOTTOM)
                && self.min_width.is_some_and(|width| width > 0)
                && self.min_height.is_some_and(|height| height > 0)
                && self.max_bounds.is_some_and(|rect| rect.is_valid())
        }
    }

    pub fn identity(&self) -> DesktopMoveIdentity {
        DesktopMoveIdentity {
            version: self.version,
            operation_id: self.operation_id,
            session_id: self.session_id,
            generation: self.generation,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopTabMoveOutcome {
    Changed,
    Unchanged,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopTabMoveReply {
    pub version: u16,
    pub operation_id: Uuid,
    pub session_id: Uuid,
    pub generation: u64,
    pub outcome: DesktopTabMoveOutcome,
    pub initial_bounds: Option<DesktopRect>,
    pub final_bounds: Option<DesktopRect>,
    pub native_error_code: Option<i32>,
}

impl DesktopTabMoveReply {
    pub fn is_for(&self, command: &DesktopTabMoveCommand) -> bool {
        self.version == command.version
            && self.operation_id == command.operation_id
            && self.session_id == command.session_id
            && self.generation == command.generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_management_tab_move_retains_final_native_geometry_and_generation() {
        let command = DesktopTabMoveCommand {
            version: 1,
            operation_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            generation: 4,
            source_window_handle: 77,
            source_process_id: 27,
            resize_edges: 0,
            min_width: None,
            min_height: None,
            max_bounds: None,
        };
        assert!(command.is_valid());
        let resize = DesktopTabMoveCommand {
            resize_edges: RESIZE_EDGE_LEFT | RESIZE_EDGE_BOTTOM,
            min_width: Some(280),
            min_height: Some(240),
            max_bounds: Some(DesktopRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            }),
            ..command
        };
        assert!(resize.is_valid());
        let invalid_resize = DesktopTabMoveCommand {
            resize_edges: RESIZE_EDGE_LEFT | RESIZE_EDGE_RIGHT,
            ..resize
        };
        assert!(!invalid_resize.is_valid());
        let mut invalid = command;
        invalid.generation = 0;
        assert!(!invalid.is_valid());
        let initial = DesktopRect {
            left: 0,
            top: 200,
            right: 160,
            bottom: 232,
        };
        let final_bounds = DesktopRect {
            left: -2560,
            top: -100,
            right: -2320,
            bottom: -52,
        };
        let reply = DesktopTabMoveReply {
            version: 1,
            operation_id: command.operation_id,
            session_id: command.session_id,
            generation: command.generation,
            outcome: DesktopTabMoveOutcome::Changed,
            initial_bounds: Some(initial),
            final_bounds: Some(final_bounds),
            native_error_code: None,
        };
        assert!(reply.is_for(&command));
        let encoded = serde_json::to_string(&reply).expect("encode tab move reply");
        let mut decoded: DesktopTabMoveReply =
            serde_json::from_str(&encoded).expect("decode tab move reply");
        assert_eq!(decoded.final_bounds, Some(final_bounds));
        decoded.generation -= 1;
        assert!(!decoded.is_for(&command));
        for outcome in ["changed", "unchanged", "cancelled", "failed"] {
            let decoded: DesktopTabMoveOutcome =
                serde_json::from_value(outcome.into()).expect("decode tab move outcome");
            assert_eq!(
                serde_json::to_value(decoded).expect("encode tab move outcome"),
                outcome
            );
        }
    }
}
