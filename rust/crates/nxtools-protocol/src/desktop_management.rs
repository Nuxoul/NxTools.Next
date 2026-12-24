//! Desktop baskets use native file operations; an IPC receipt is not a completed move.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub mod tab_move;

pub const CAPABILITY: &str = "desktop_management_v1";
pub const ENVIRONMENT_CAPABILITY: &str = "desktop_environment_v1";

/// A path-free invalidation; the application re-queries facts without rewriting saved bindings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopEnvironmentChanged {
    pub correlation_id: Uuid,
}

/// Path-free notification that shortcut files (.lnk/.url/.website) changed on a desktop folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopShortcutsChanged {
    pub correlation_id: Uuid,
}

/// Absolute client bounds in device pixels; policy/material and reveal are separate commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopClientBoundsCommand {
    pub version: u16,
    pub operation_id: Uuid,
    pub session_id: Uuid,
    pub generation: u64,
    pub source_window_handle: i64,
    pub source_process_id: u32,
    pub bounds: DesktopRect,
    #[serde(default)]
    pub topmost: bool,
}

impl DesktopClientBoundsCommand {
    pub fn is_valid(&self) -> bool {
        DesktopMoveIdentity {
            version: self.version,
            operation_id: self.operation_id,
            session_id: self.session_id,
            generation: self.generation,
        }
        .is_valid()
            && self.source_window_handle != 0
            && self.source_process_id != 0
            && self.bounds.is_valid()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopClientBoundsReply {
    pub version: u16,
    pub operation_id: Uuid,
    pub session_id: Uuid,
    pub generation: u64,
    pub source_window_handle: i64,
    pub actual_bounds: DesktopRect,
    pub outer_bounds: DesktopRect,
    pub dpi: u32,
    pub visible: bool,
}

impl DesktopClientBoundsReply {
    pub fn is_for(&self, command: &DesktopClientBoundsCommand) -> bool {
        self.version == command.version
            && self.operation_id == command.operation_id
            && self.session_id == command.session_id
            && self.generation == command.generation
            && self.source_window_handle == command.source_window_handle
            && self.actual_bounds == command.bounds
            && self.outer_bounds.is_valid()
            && (48..=960).contains(&self.dpi)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopMoveProgress {
    pub version: u16,
    pub operation_id: Uuid,
    pub session_id: Uuid,
    pub generation: u64,
    pub completed: u32,
    /// Zero means the Shell has not supplied a total yet.
    pub total: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", content = "data", rename_all = "snake_case")]
pub enum DesktopManagementCommand {
    Move(DesktopMoveCommand),
    Cancel(DesktopMoveIdentity),
    QueryEnvironment,
    ApplyClientBounds(DesktopClientBoundsCommand),
    InspectShortcuts(DesktopInspectShortcutsCommand),
    SyncDuplicateShortcut(DesktopSyncDuplicateShortcutCommand),
    RenameItem(DesktopRenameItemCommand),
    DeleteItems(DesktopDeleteItemsCommand),
}

impl DesktopManagementCommand {
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Move(command) => command.is_valid(),
            Self::Cancel(identity) => identity.is_valid(),
            Self::QueryEnvironment => true,
            Self::ApplyClientBounds(command) => command.is_valid(),
            Self::InspectShortcuts(command) => command.is_valid(),
            Self::SyncDuplicateShortcut(command) => command.is_valid(),
            Self::RenameItem(command) => command.is_valid(),
            Self::DeleteItems(command) => command.is_valid(),
        }
    }
}

pub const MAX_INSPECT_SHORTCUTS: usize = 512;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopInspectShortcutsCommand {
    pub paths: Vec<String>,
}

impl std::fmt::Debug for DesktopInspectShortcutsCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopInspectShortcutsCommand")
            .field("path_count", &self.paths.len())
            .finish_non_exhaustive()
    }
}

impl DesktopInspectShortcutsCommand {
    pub fn is_valid(&self) -> bool {
        !self.paths.is_empty()
            && self.paths.len() <= MAX_INSPECT_SHORTCUTS
            && self.paths.iter().all(|path| valid_desktop_path(path))
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopShortcutMetadata {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_user_model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_exists: Option<bool>,
}

impl std::fmt::Debug for DesktopShortcutMetadata {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopShortcutMetadata")
            .field("has_target", &self.target_path.is_some())
            .field("has_arguments", &self.arguments.is_some())
            .field("has_aumid", &self.app_user_model_id.is_some())
            .field("has_url", &self.url.is_some())
            .field("target_exists", &self.target_exists)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopInspectShortcutsReply {
    pub items: Vec<DesktopShortcutMetadata>,
}

impl std::fmt::Debug for DesktopInspectShortcutsReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopInspectShortcutsReply")
            .field("item_count", &self.items.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopSyncDuplicateShortcutCommand {
    pub version: u16,
    pub operation_id: Uuid,
    pub desktop_path: String,
    pub basket_path: String,
    pub update_basket_copy: bool,
}

impl std::fmt::Debug for DesktopSyncDuplicateShortcutCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopSyncDuplicateShortcutCommand")
            .field("operation_id", &self.operation_id)
            .field("update_basket_copy", &self.update_basket_copy)
            .finish_non_exhaustive()
    }
}

impl DesktopSyncDuplicateShortcutCommand {
    pub fn is_valid(&self) -> bool {
        self.version == 1
            && !self.operation_id.is_nil()
            && valid_desktop_path(&self.desktop_path)
            && valid_desktop_path(&self.basket_path)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopShortcutSyncOutcome {
    Synced,
    AccessDenied,
    NotFound,
    Locked,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopSyncDuplicateShortcutReply {
    pub version: u16,
    pub operation_id: Uuid,
    pub outcome: DesktopShortcutSyncOutcome,
    pub basket_updated: bool,
    pub native_error_code: Option<i32>,
}

impl DesktopSyncDuplicateShortcutReply {
    pub fn is_for(&self, command: &DesktopSyncDuplicateShortcutCommand) -> bool {
        self.version == command.version && self.operation_id == command.operation_id
    }
}

pub const MAX_DELETE_ITEMS: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopItemActionOutcome {
    Completed,
    Partial,
    AlreadyExists,
    NotFound,
    AccessDenied,
    Locked,
    InvalidName,
    Cancelled,
    Failed,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopRenameItemCommand {
    pub version: u16,
    pub operation_id: Uuid,
    pub source_window_handle: i64,
    pub source_process_id: u32,
    pub path: String,
    pub new_name: String,
}

impl std::fmt::Debug for DesktopRenameItemCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopRenameItemCommand")
            .field("operation_id", &self.operation_id)
            .field("source_window_handle", &self.source_window_handle)
            .finish_non_exhaustive()
    }
}

impl DesktopRenameItemCommand {
    pub fn is_valid(&self) -> bool {
        self.version == 1
            && !self.operation_id.is_nil()
            && self.source_window_handle != 0
            && self.source_process_id != 0
            && valid_desktop_path(&self.path)
            && valid_desktop_item_name(&self.new_name)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopRenameItemReply {
    pub version: u16,
    pub operation_id: Uuid,
    pub outcome: DesktopItemActionOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_error_code: Option<i32>,
}

impl std::fmt::Debug for DesktopRenameItemReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopRenameItemReply")
            .field("operation_id", &self.operation_id)
            .field("outcome", &self.outcome)
            .field("has_new_path", &self.new_path.is_some())
            .field("native_error_code", &self.native_error_code)
            .finish()
    }
}

impl DesktopRenameItemReply {
    pub fn is_for(&self, command: &DesktopRenameItemCommand) -> bool {
        self.version == command.version && self.operation_id == command.operation_id
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopDeleteItemsCommand {
    pub version: u16,
    pub operation_id: Uuid,
    pub source_window_handle: i64,
    pub source_process_id: u32,
    pub paths: Vec<String>,
    pub recycle: bool,
}

impl std::fmt::Debug for DesktopDeleteItemsCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopDeleteItemsCommand")
            .field("operation_id", &self.operation_id)
            .field("item_count", &self.paths.len())
            .field("recycle", &self.recycle)
            .finish_non_exhaustive()
    }
}

impl DesktopDeleteItemsCommand {
    pub fn is_valid(&self) -> bool {
        self.version == 1
            && !self.operation_id.is_nil()
            && self.source_window_handle != 0
            && self.source_process_id != 0
            && !self.paths.is_empty()
            && self.paths.len() <= MAX_DELETE_ITEMS
            && self.paths.iter().all(|path| valid_desktop_path(path))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopDeleteItemsReply {
    pub version: u16,
    pub operation_id: Uuid,
    pub outcome: DesktopItemActionOutcome,
    pub deleted_count: u32,
    pub failed_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_error_code: Option<i32>,
}

impl DesktopDeleteItemsReply {
    pub fn is_for(&self, command: &DesktopDeleteItemsCommand) -> bool {
        self.version == command.version && self.operation_id == command.operation_id
    }
}

pub fn valid_desktop_item_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed != name
        || trimmed == "."
        || trimmed == ".."
        || trimmed.ends_with('.')
        || trimmed.encode_utf16().count() > 255
        || trimmed.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
    {
        return false;
    }
    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    let upper = stem.to_ascii_uppercase();
    !matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopMoveIdentity {
    pub version: u16,
    pub operation_id: Uuid,
    pub session_id: Uuid,
    pub generation: u64,
}

impl DesktopMoveIdentity {
    pub fn is_valid(&self) -> bool {
        self.version == 1
            && !self.operation_id.is_nil()
            && !self.session_id.is_nil()
            && self.generation != 0
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopMoveCommand {
    pub version: u16,
    pub operation_id: Uuid,
    pub session_id: Uuid,
    pub generation: u64,
    pub source_window_handle: i64,
    pub source_process_id: u32,
    pub paths: Vec<String>,
    pub destination_directory: String,
}

impl std::fmt::Debug for DesktopMoveCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopMoveCommand")
            .field("operation_id", &self.operation_id)
            .field("session_id", &self.session_id)
            .field("generation", &self.generation)
            .field("item_count", &self.paths.len())
            .finish_non_exhaustive()
    }
}

impl DesktopMoveCommand {
    pub fn is_valid(&self) -> bool {
        self.version == 1
            && !self.operation_id.is_nil()
            && !self.session_id.is_nil()
            && self.generation != 0
            && self.source_window_handle != 0
            && self.source_process_id != 0
            && !self.paths.is_empty()
            && self.paths.iter().all(|path| valid_desktop_path(path))
            && valid_desktop_path(&self.destination_directory)
    }
}

fn valid_desktop_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    !path.contains('\0')
        && path.encode_utf16().count() <= 32767
        && (path.starts_with(r"\\")
            || bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'\\' | b'/'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopMoveOutcome {
    Moved,
    Skipped,
    Cancelled,
    Failed,
    Partial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopMoveItemOutcome {
    Moved,
    Skipped,
    Cancelled,
    Failed,
    Partial,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopMoveItemResult {
    pub source: String,
    pub destination: Option<String>,
    pub outcome: DesktopMoveItemOutcome,
    pub native_error_code: Option<i32>,
}

impl std::fmt::Debug for DesktopMoveItemResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopMoveItemResult")
            .field("outcome", &self.outcome)
            .field("native_error_code", &self.native_error_code)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopMoveReply {
    pub version: u16,
    pub operation_id: Uuid,
    pub session_id: Uuid,
    pub generation: u64,
    pub outcome: DesktopMoveOutcome,
    pub items: Vec<DesktopMoveItemResult>,
    pub native_error_code: Option<i32>,
}

impl std::fmt::Debug for DesktopMoveReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopMoveReply")
            .field("operation_id", &self.operation_id)
            .field("session_id", &self.session_id)
            .field("generation", &self.generation)
            .field("outcome", &self.outcome)
            .field("item_count", &self.items.len())
            .field("native_error_code", &self.native_error_code)
            .finish_non_exhaustive()
    }
}

impl DesktopMoveReply {
    pub fn is_for(&self, command: &DesktopMoveCommand) -> bool {
        self.version == command.version
            && self.operation_id == command.operation_id
            && self.session_id == command.session_id
            && self.generation == command.generation
    }
}

/// Absolute device-pixel rectangle, including negative virtual-desktop coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl DesktopRect {
    pub fn is_valid(&self) -> bool {
        self.right
            .checked_sub(self.left)
            .is_some_and(|size| size > 0)
            && self
                .bottom
                .checked_sub(self.top)
                .is_some_and(|size| size > 0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopDisplay {
    pub device_name: String,
    pub is_primary: bool,
    pub dpi: u32,
    pub bounds: DesktopRect,
    pub work_area: DesktopRect,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopEnvironment {
    pub documents_directory: Option<String>,
    pub desktop_directory: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_desktop_directory: Option<String>,
    pub cursor_device_name: String,
    pub displays: Vec<DesktopDisplay>,
}

impl std::fmt::Debug for DesktopEnvironment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopEnvironment")
            .field("display_count", &self.displays.len())
            .finish_non_exhaustive()
    }
}

impl DesktopEnvironment {
    pub fn is_valid(&self) -> bool {
        valid_desktop_path(&self.desktop_directory)
            && self
                .public_desktop_directory
                .as_deref()
                .is_none_or(valid_desktop_path)
            && self
                .documents_directory
                .as_deref()
                .is_none_or(valid_desktop_path)
            && self
                .displays
                .iter()
                .filter(|display| display.is_primary)
                .count()
                == 1
            && self
                .displays
                .iter()
                .any(|display| display.device_name == self.cursor_device_name)
            && self.displays.iter().all(|display| {
                !display.device_name.is_empty()
                    && (48..=960).contains(&display.dpi)
                    && display.bounds.is_valid()
                    && display.work_area.is_valid()
                    && display.work_area.left >= display.bounds.left
                    && display.work_area.top >= display.bounds.top
                    && display.work_area.right <= display.bounds.right
                    && display.work_area.bottom <= display.bounds.bottom
            })
    }
}

#[cfg(test)]
mod cancellation_tests {
    use super::*;

    #[test]
    fn desktop_management_cancel_has_only_current_operation_identity() {
        let operation_id = Uuid::new_v4();
        let session_id = Uuid::new_v4();
        let value = serde_json::json!({
            "action": "cancel",
            "data": { "version": 1, "operation_id": operation_id,
                "session_id": session_id, "generation": 9 }
        });
        let command: DesktopManagementCommand =
            serde_json::from_value(value.clone()).expect("decode exact cancellation identity");
        assert!(command.is_valid());
        assert_eq!(serde_json::to_value(command).expect("encode cancel"), value);
        let mut stale = value.clone();
        stale["data"]["generation"] = 0.into();
        let invalid: DesktopManagementCommand =
            serde_json::from_value(stale).expect("cancel shape");
        assert!(!invalid.is_valid());
        let mut unrelated = value;
        unrelated["data"]["paths"] = serde_json::json!([r"C:\Desktop\unexpected.txt"]);
        assert!(serde_json::from_value::<DesktopManagementCommand>(unrelated).is_err());
    }
}

#[cfg(test)]
mod drag_wire_tests {
    use crate::BeginFileDragCommand;

    #[test]
    fn desktop_management_drag_paths_preserve_legacy_copy_defaults() {
        let legacy = serde_json::json!({"path": "C:/fixture/one.txt", "source_window_handle": 42});
        let command: BeginFileDragCommand =
            serde_json::from_value(legacy.clone()).expect("decode legacy drag");
        assert_eq!(
            serde_json::to_value(command).expect("encode legacy drag"),
            legacy
        );
        let basket = serde_json::json!({"path": "C:/fixture/folder", "source_window_handle": 42,
            "paths": ["C:/fixture/folder", "C:/fixture/two.txt"], "prefer_move": true});
        let command: BeginFileDragCommand =
            serde_json::from_value(basket.clone()).expect("decode basket drag");
        assert_eq!(
            serde_json::to_value(command).expect("encode basket drag"),
            basket
        );
    }

    #[test]
    fn desktop_management_native_terminal_outcomes_decode() {
        use super::DesktopMoveOutcome;
        for value in ["moved", "skipped", "cancelled", "failed", "partial"] {
            let outcome: DesktopMoveOutcome =
                serde_json::from_value(value.into()).expect("decode native outcome");
            assert_eq!(
                serde_json::to_value(outcome).expect("encode native outcome"),
                value
            );
        }
    }
}

#[cfg(test)]
mod query_tests {
    use super::*;

    #[test]
    fn desktop_management_environment_query_has_no_file_effect_payload() {
        let value = serde_json::json!({"action": "query_environment"});
        let command: DesktopManagementCommand =
            serde_json::from_value(value.clone()).expect("decode environment query");
        assert!(command.is_valid());
        assert_eq!(
            serde_json::to_value(command).expect("encode environment query"),
            value
        );
    }
}

#[cfg(test)]
mod progress_tests {
    use crate::{Envelope, Message, PlatformEvent};

    #[test]
    fn desktop_management_progress_roundtrips_unknown_total_and_identity() {
        let value = serde_json::json!({"event": "desktop_management_progress", "data": {
            "version": 1, "operation_id": uuid::Uuid::new_v4(), "session_id": uuid::Uuid::new_v4(),
            "generation": 2, "completed": 1, "total": 0
        }});
        let event: PlatformEvent =
            serde_json::from_value(value.clone()).expect("decode progress event");
        assert_eq!(
            serde_json::to_value(&event).expect("encode progress event"),
            value
        );
        let envelope = Envelope::new(Message::PlatformEvent(event));
        assert_eq!(
            Envelope::decode_line(&envelope.encode_line().expect("encode progress envelope"))
                .expect("decode progress envelope"),
            envelope
        );
    }
}

#[cfg(test)]
mod tab_move_tests {
    use crate::PlatformCommand;

    #[test]
    fn desktop_management_tab_move_binds_source_without_file_payload() {
        let value = serde_json::json!({"command": "move_desktop_tab", "data": {
            "version": 1, "operation_id": uuid::Uuid::new_v4(), "session_id": uuid::Uuid::new_v4(),
            "generation": 3, "source_window_handle": 77, "source_process_id": 27
        }});
        let command: PlatformCommand =
            serde_json::from_value(value.clone()).expect("decode tab move");
        assert_eq!(
            serde_json::to_value(command).expect("encode tab move"),
            value
        );
        let mut invalid = value;
        invalid["data"]["paths"] = serde_json::json!(["C:/fixture/unexpected"]);
        assert!(serde_json::from_value::<PlatformCommand>(invalid).is_err());
    }
}

#[cfg(test)]
mod wire_tests;

#[cfg(test)]
mod drawer_tests {
    use super::*;
    use crate::{Envelope, Message, PlatformCommand, PlatformEvent};

    #[test]
    fn desktop_management_client_bounds_roundtrip_and_measured_reply() {
        let command = DesktopClientBoundsCommand {
            version: 1,
            operation_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            generation: 7,
            source_window_handle: 71,
            source_process_id: 42,
            bounds: DesktopRect {
                left: -470,
                top: -240,
                right: -238,
                bottom: -199,
            },
            topmost: false,
        };
        assert!(command.is_valid());
        let wire = serde_json::json!({"command": "desktop_management", "data": {
            "action": "apply_client_bounds", "data": command
        }});
        let typed: PlatformCommand =
            serde_json::from_value(wire.clone()).expect("decode client bounds");
        assert_eq!(
            serde_json::to_value(typed).expect("encode client bounds"),
            wire
        );
        let reply = DesktopClientBoundsReply {
            version: command.version,
            operation_id: command.operation_id,
            session_id: command.session_id,
            generation: command.generation,
            source_window_handle: command.source_window_handle,
            actual_bounds: command.bounds,
            outer_bounds: DesktopRect {
                left: -487,
                top: -261,
                right: -221,
                bottom: -182,
            },
            dpi: 144,
            visible: false,
        };
        let measured: DesktopClientBoundsReply =
            serde_json::from_value(serde_json::to_value(reply).expect("encode measured bounds"))
                .expect("decode measured bounds");
        assert!(measured.is_for(&command));
        assert!(
            !DesktopClientBoundsReply {
                generation: 8,
                ..measured
            }
            .is_for(&command)
        );
        assert!(
            !DesktopClientBoundsReply {
                actual_bounds: measured.outer_bounds,
                ..measured
            }
            .is_for(&command)
        );
        assert!(
            !DesktopClientBoundsCommand {
                bounds: DesktopRect {
                    left: i32::MIN,
                    right: i32::MAX,
                    ..command.bounds
                },
                ..command
            }
            .is_valid()
        );
        let mut extra = wire;
        extra["data"]["data"]["paths"] = serde_json::json!(["C:/unexpected"]);
        assert!(serde_json::from_value::<PlatformCommand>(extra).is_err());
    }

    #[test]
    fn desktop_management_environment_changed_is_path_free_invalidation() {
        let correlation_id = Uuid::new_v4();
        let value = serde_json::json!({"event": "desktop_environment_changed", "data": {
            "correlation_id": correlation_id
        }});
        let event: PlatformEvent =
            serde_json::from_value(value.clone()).expect("decode topology invalidation");
        assert_eq!(
            serde_json::to_value(&event).expect("encode topology invalidation"),
            value
        );
        let mut envelope = Envelope::new(Message::PlatformEvent(event));
        envelope.correlation_id = Some(correlation_id);
        assert_eq!(
            Envelope::decode_line(&envelope.encode_line().expect("encode envelope"))
                .expect("decode envelope"),
            envelope
        );
        let mut extra = value;
        extra["data"]["documents_directory"] = "C:/private".into();
        assert!(serde_json::from_value::<PlatformEvent>(extra).is_err());
    }

    #[test]
    fn desktop_management_item_rename_and_delete_wire_roundtrip() {
        assert!(valid_desktop_item_name("新建文档.txt"));
        assert!(valid_desktop_item_name("app.lnk"));
        for bad in [
            "",
            "   ",
            ".",
            "..",
            "a/b",
            r"a\b",
            "a:b",
            "trailing.",
            " leading",
            "CON",
            "nul.txt",
            "bad\nname",
        ] {
            assert!(
                !valid_desktop_item_name(bad),
                "expected invalid name: {bad:?}"
            );
        }

        let rename = DesktopRenameItemCommand {
            version: 1,
            operation_id: Uuid::new_v4(),
            source_window_handle: 71,
            source_process_id: 42,
            path: r"C:\Users\demo\Documents\NxTools\Baskets\a\old.txt".into(),
            new_name: "new.txt".into(),
        };
        assert!(rename.is_valid());
        let wire = serde_json::json!({"command": "desktop_management", "data": {
            "action": "rename_item", "data": rename
        }});
        let decoded: PlatformCommand =
            serde_json::from_value(wire.clone()).expect("decode rename command");
        assert_eq!(
            serde_json::to_value(decoded).expect("encode rename command"),
            wire
        );
        let reply = DesktopRenameItemReply {
            version: 1,
            operation_id: rename.operation_id,
            outcome: DesktopItemActionOutcome::Completed,
            new_path: Some(r"C:\Users\demo\Documents\NxTools\Baskets\a\new.txt".into()),
            native_error_code: None,
        };
        assert!(reply.is_for(&rename));

        let delete = DesktopDeleteItemsCommand {
            version: 1,
            operation_id: Uuid::new_v4(),
            source_window_handle: 71,
            source_process_id: 42,
            paths: vec![r"C:\Users\demo\Documents\NxTools\Baskets\a\one.txt".into()],
            recycle: true,
        };
        assert!(delete.is_valid());
        let wire = serde_json::json!({"command": "desktop_management", "data": {
            "action": "delete_items", "data": delete
        }});
        let decoded: PlatformCommand =
            serde_json::from_value(wire.clone()).expect("decode delete command");
        assert_eq!(
            serde_json::to_value(decoded).expect("encode delete command"),
            wire
        );
        let reply = DesktopDeleteItemsReply {
            version: 1,
            operation_id: delete.operation_id,
            outcome: DesktopItemActionOutcome::Completed,
            deleted_count: 1,
            failed_count: 0,
            native_error_code: None,
        };
        assert!(reply.is_for(&delete));
    }
}
