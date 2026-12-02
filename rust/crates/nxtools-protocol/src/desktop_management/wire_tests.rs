use super::*;
use crate::{Envelope, Message, PlatformCommand};

#[test]
fn desktop_management_move_roundtrip_preserves_identity_and_paths() {
    let command = DesktopManagementCommand::Move(DesktopMoveCommand {
        version: 1,
        operation_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        generation: 4,
        source_window_handle: 44,
        source_process_id: 27,
        paths: vec![r"C:\Users\fixture\Desktop\办公".into()],
        destination_directory: r"D:\Collections\办公".into(),
    });
    assert!(command.is_valid());
    let envelope = Envelope::new(Message::PlatformCommand(
        PlatformCommand::DesktopManagement(command),
    ));
    let encoded = envelope.encode_line().expect("encode desktop move");
    let value: serde_json::Value = serde_json::from_str(&encoded).expect("wire JSON");
    assert_eq!(value["payload"]["command"], "desktop_management");
    assert_eq!(value["payload"]["data"]["action"], "move");
    assert_eq!(
        Envelope::decode_line(&encoded).expect("decode desktop move"),
        envelope
    );
}

#[test]
fn desktop_management_partial_result_keeps_commits_and_rejects_stale_identity() {
    let command = DesktopMoveCommand {
        version: 1,
        operation_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        generation: 8,
        source_window_handle: 71,
        source_process_id: 27,
        paths: vec![
            r"C:\Desktop\first.txt".into(),
            r"C:\Desktop\locked.txt".into(),
        ],
        destination_directory: r"D:\Collections\Work".into(),
    };
    let mut result = DesktopMoveReply {
        version: 1,
        operation_id: command.operation_id,
        session_id: command.session_id,
        generation: 8,
        outcome: DesktopMoveOutcome::Partial,
        native_error_code: Some(32),
        items: vec![
            DesktopMoveItemResult {
                source: command.paths[0].clone(),
                destination: Some(r"D:\Collections\Work\first.txt".into()),
                outcome: DesktopMoveItemOutcome::Moved,
                native_error_code: None,
            },
            DesktopMoveItemResult {
                source: command.paths[1].clone(),
                destination: None,
                outcome: DesktopMoveItemOutcome::Failed,
                native_error_code: Some(32),
            },
        ],
    };
    assert!(result.is_for(&command));
    let encoded = serde_json::to_string(&result).expect("encode partial result");
    let decoded: DesktopMoveReply = serde_json::from_str(&encoded).expect("decode partial result");
    assert_eq!(decoded.items[0].outcome, DesktopMoveItemOutcome::Moved);
    assert_eq!(decoded.items[1].native_error_code, Some(32));
    assert_eq!(decoded.outcome, DesktopMoveOutcome::Partial);
    result.generation = 7;
    assert!(!result.is_for(&command));
    assert!(!format!("{decoded:?}").contains("first.txt"));
}

#[test]
fn desktop_management_environment_retains_negative_coordinates_and_per_display_dpi() {
    let snapshot = DesktopEnvironment {
        documents_directory: Some(r"C:\Users\fixture\Documents".into()),
        desktop_directory: r"C:\Users\fixture\Desktop".into(),
        public_desktop_directory: Some(r"C:\Users\Public\Desktop".into()),
        cursor_device_name: r"\\.\DISPLAY2".into(),
        displays: vec![
            DesktopDisplay {
                device_name: r"\\.\DISPLAY1".into(),
                is_primary: true,
                dpi: 96,
                bounds: DesktopRect {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1080,
                },
                work_area: DesktopRect {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1040,
                },
            },
            DesktopDisplay {
                device_name: r"\\.\DISPLAY2".into(),
                is_primary: false,
                dpi: 144,
                bounds: DesktopRect {
                    left: -2560,
                    top: -200,
                    right: 0,
                    bottom: 1240,
                },
                work_area: DesktopRect {
                    left: -2560,
                    top: -200,
                    right: 0,
                    bottom: 1200,
                },
            },
        ],
    };
    assert!(snapshot.is_valid());
    let encoded = serde_json::to_string(&snapshot).expect("encode displays");
    let decoded: DesktopEnvironment = serde_json::from_str(&encoded).expect("decode displays");
    assert_eq!(decoded.displays[1].work_area.left, -2560);
    assert_eq!(decoded.displays[1].work_area.top, -200);
    assert_eq!(decoded.displays[1].dpi, 144);
    assert_eq!(decoded.displays[0].dpi, 96);
    assert_eq!(decoded.cursor_device_name, r"\\.\DISPLAY2");
    let mut invalid = decoded;
    invalid.displays[1].dpi = 0;
    assert!(!invalid.is_valid());
}

#[test]
fn desktop_shortcut_sync_and_inspect_roundtrip_and_redact_paths_in_debug() {
    let inspect = DesktopManagementCommand::InspectShortcuts(DesktopInspectShortcutsCommand {
        paths: vec![r"C:\Users\fixture\Desktop\WeChat.lnk".into()],
    });
    assert!(inspect.is_valid());
    assert!(!format!("{inspect:?}").contains("WeChat.lnk"));
    let inspect_env = Envelope::new(Message::PlatformCommand(
        PlatformCommand::DesktopManagement(inspect),
    ));
    let encoded = inspect_env.encode_line().expect("encode inspect");
    assert_eq!(
        Envelope::decode_line(&encoded).expect("decode inspect"),
        inspect_env
    );

    let sync =
        DesktopManagementCommand::SyncDuplicateShortcut(DesktopSyncDuplicateShortcutCommand {
            version: 1,
            operation_id: Uuid::new_v4(),
            desktop_path: r"C:\Users\fixture\Desktop\WeChat.lnk".into(),
            basket_path: r"C:\Users\fixture\Documents\NxTools\Baskets\a\WeChat.lnk".into(),
            update_basket_copy: true,
        });
    assert!(sync.is_valid());
    assert!(!format!("{sync:?}").contains("WeChat.lnk"));
    let sync_env = Envelope::new(Message::PlatformCommand(
        PlatformCommand::DesktopManagement(sync),
    ));
    let encoded = sync_env.encode_line().expect("encode sync");
    assert_eq!(
        Envelope::decode_line(&encoded).expect("decode sync"),
        sync_env
    );

    let changed = crate::PlatformEvent::DesktopShortcutsChanged(DesktopShortcutsChanged {
        correlation_id: Uuid::new_v4(),
    });
    let changed_env = Envelope::new(Message::PlatformEvent(changed));
    let encoded = changed_env.encode_line().expect("encode shortcuts changed");
    assert_eq!(
        Envelope::decode_line(&encoded).expect("decode shortcuts changed"),
        changed_env
    );
}

#[test]
fn desktop_client_bounds_roundtrip_preserves_topmost_layer() {
    for topmost in [false, true] {
        let command = DesktopManagementCommand::ApplyClientBounds(DesktopClientBoundsCommand {
            version: 1,
            operation_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            generation: 3,
            source_window_handle: 99,
            source_process_id: 42,
            bounds: DesktopRect {
                left: 10,
                top: 20,
                right: 330,
                bottom: 420,
            },
            topmost,
        });
        assert!(command.is_valid());
        let env = Envelope::new(Message::PlatformCommand(
            PlatformCommand::DesktopManagement(command),
        ));
        let encoded = env.encode_line().expect("encode client bounds");
        let value: serde_json::Value = serde_json::from_str(&encoded).expect("json");
        assert_eq!(value["payload"]["data"]["data"]["topmost"], topmost);
        assert_eq!(
            Envelope::decode_line(&encoded).expect("decode client bounds"),
            env
        );
    }
}
