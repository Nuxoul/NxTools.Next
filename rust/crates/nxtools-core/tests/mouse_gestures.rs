use nxtools_core::{
    AppConfig, AppGestureProfile, FREEFORM_PRESET_TEMPLATES, GestureAction, GestureBuiltinAction,
    GestureTriggerButton, GestureWindowOperation, MouseGestureBinding, MouseGesturesSettings,
    PRESET_GESTURE_TEMPLATES, custom_gesture_pattern_key, custom_stroke_similarity,
    default_mouse_gesture_bindings, format_gesture_pattern_arrows, freeform_preset_points,
    normalize_excluded_process, normalize_hex_color, normalize_shortcut_key,
    resample_normalize_stroke, validate_gesture_pattern,
};
use uuid::Uuid;

#[test]
fn mouse_gestures_defaults_are_disabled_valid_and_roundtrip_under_section_update() {
    let defaults = MouseGesturesSettings::default();
    assert!(!defaults.enabled);
    assert_eq!(defaults.trigger_button, GestureTriggerButton::Right);
    assert!(!defaults.activate_start_window);
    assert!(defaults.show_track);
    assert_eq!(defaults.stroke_width, 4);
    assert!(defaults.show_hint);
    assert!(!defaults.fixed_hint_position);
    assert!(defaults.suppress_in_fullscreen);
    assert_eq!(defaults.threshold_dip, 16);
    assert_eq!(defaults.segment_dip, 28);
    assert!(defaults.excluded_processes.is_empty());
    assert!(defaults.app_profiles.is_empty());
    assert_eq!(defaults.bindings, default_mouse_gesture_bindings());
    assert!(defaults.validate().is_ok());

    for preset in PRESET_GESTURE_TEMPLATES {
        assert_eq!(
            validate_gesture_pattern(preset.pattern).expect("preset valid"),
            preset.pattern
        );
    }

    assert_eq!(format_gesture_pattern_arrows("dr"), "↓ →");
    assert_eq!(format_gesture_pattern_arrows("udlr"), "↑ ↓ ← →");
    assert_eq!(
        defaults
            .find_enabled_binding("dr")
            .map(|binding| binding.name.as_str()),
        Some("关闭标签页")
    );

    let dir = tempfile::tempdir().expect("tempdir");
    let config_path = dir.path().join("config.json");
    let mut initial = AppConfig::default();
    initial.desktop_management.enabled = true;
    initial.save_to(&config_path).expect("initial save");

    let mut updated = defaults;
    updated.enabled = true;
    updated.trigger_button = GestureTriggerButton::Middle;
    updated.show_track = true;
    updated.stroke_width = 6;
    updated.fixed_hint_position = true;
    updated.excluded_processes = vec![
        r"C:\Program Files\Blender\Blender.EXE".into(),
        "blender".into(),
        "msedge.exe".into(),
    ];
    let committed = AppConfig::update_mouse_gestures_settings(&config_path, updated)
        .expect("section update succeeds");
    assert!(committed.mouse_gestures.enabled);
    assert_eq!(
        committed.mouse_gestures.trigger_button,
        GestureTriggerButton::Middle
    );
    assert_eq!(committed.mouse_gestures.stroke_width, 6);
    assert!(committed.mouse_gestures.fixed_hint_position);
    assert!(
        committed.desktop_management.enabled,
        "unrelated sections must remain preserved"
    );
    assert_eq!(
        committed.mouse_gestures.excluded_processes,
        vec!["blender".to_owned(), "msedge".to_owned()]
    );
    assert_eq!(committed.mouse_gestures.app_profiles.len(), 2);
    assert!(
        committed
            .mouse_gestures
            .app_profiles
            .iter()
            .all(|profile| profile.disabled)
    );
    let reloaded = AppConfig::load_from(&config_path).expect("reload");
    assert_eq!(reloaded.mouse_gestures, committed.mouse_gestures);
}

#[test]
fn mouse_gestures_app_profiles_override_suppress_inherit_and_disable_cleanly() {
    let mut settings = MouseGesturesSettings::default();
    settings.app_profiles.push(AppGestureProfile {
        process_name: "MSEdge.EXE".into(),
        disabled: false,
        bindings: vec![
            MouseGestureBinding {
                id: Uuid::new_v4(),
                enabled: true,
                pattern: "dr".into(),
                name: "浏览器自定义关闭".into(),
                action: GestureAction::shortcut(&["Ctrl"], "F4"),
                custom_points: Vec::new(),
            },
            MouseGestureBinding {
                id: Uuid::new_v4(),
                enabled: false,
                pattern: "u".into(),
                name: "浏览器禁用向上".into(),
                action: GestureAction::WindowOperation {
                    operation: GestureWindowOperation::ToggleMaximize,
                },
                custom_points: Vec::new(),
            },
        ],
    });
    settings.app_profiles.push(AppGestureProfile {
        process_name: "Blender.exe".into(),
        disabled: true,
        bindings: Vec::new(),
    });
    settings.normalize();
    assert!(settings.validate().is_ok());

    // Excluded processes stays synchronized with disabled profiles only.
    assert_eq!(settings.effective_excluded_processes(), vec!["blender"]);

    // Overridden pattern in msedge resolves app override.
    assert_eq!(
        settings
            .resolve_binding_for_process("DR", "msedge.exe")
            .map(|b| b.name.as_str()),
        Some("浏览器自定义关闭")
    );
    // Explicitly disabled pattern in msedge suppresses global default.
    assert!(
        settings
            .resolve_binding_for_process("U", "msedge")
            .is_none()
    );
    // Unspecified pattern in msedge inherits global default.
    assert_eq!(
        settings
            .resolve_binding_for_process("L", "msedge.exe")
            .map(|b| b.name.as_str()),
        Some("后退")
    );
    // Disabled profile blocks all patterns for blender.
    assert!(
        settings
            .resolve_binding_for_process("L", "blender.exe")
            .is_none()
    );
}

#[test]
fn mouse_gestures_rejects_invalid_and_duplicate_patterns_actions_and_processes() {
    assert!(validate_gesture_pattern("").is_err());
    assert!(validate_gesture_pattern("UU").is_err());
    assert!(validate_gesture_pattern("UDLRU").is_err());
    assert!(validate_gesture_pattern("UX").is_err());
    assert_eq!(validate_gesture_pattern(" d r ").expect("valid"), "DR");

    assert_eq!(
        normalize_excluded_process(r"D:\Games\Game.EXE").expect("valid process"),
        "game"
    );
    assert!(normalize_excluded_process("   ").is_err());
    assert!(normalize_excluded_process("bad*name").is_err());

    let mut dup = MouseGesturesSettings::default();
    dup.bindings.push(MouseGestureBinding {
        id: Uuid::new_v4(),
        enabled: true,
        pattern: "L".into(),
        name: "重复向左".into(),
        action: GestureAction::WindowOperation {
            operation: GestureWindowOperation::Close,
        },
        custom_points: Vec::new(),
    });
    assert!(dup.validate().is_err());

    let mut bad_shortcut = MouseGesturesSettings::default();
    bad_shortcut.bindings[0].action = GestureAction::Shortcut {
        modifiers: vec!["Ctrl".into()],
        key: "NotAKey".into(),
        display: String::new(),
    };
    assert!(bad_shortcut.validate().is_err());

    let mut bad_target = MouseGesturesSettings::default();
    bad_target.bindings[0].action = GestureAction::OpenTarget {
        target: "   ".into(),
    };
    assert!(bad_target.validate().is_err());

    let mut valid_builtin = MouseGesturesSettings::default();
    valid_builtin.bindings[0].action = GestureAction::Builtin {
        action: GestureBuiltinAction::OpenMainWindow,
    };
    assert!(valid_builtin.validate().is_ok());
}

#[test]
fn mouse_gestures_supports_oem_keys_hex_colors_and_prefix_continuation_candidates() {
    // OEM punctuation + utility keys normalize and validate cleanly.
    for (input, expected) in [
        ("minus", "-"),
        ("equal", "="),
        ("+", "="),
        ("bracketleft", "["),
        ("]", "]"),
        ("slash", "/"),
        ("backquote", "`"),
        ("prtsc", "PrintScreen"),
        ("pause", "Pause"),
        ("forward", "BrowserForward"),
    ] {
        assert_eq!(normalize_shortcut_key(input).as_deref(), Some(expected));
        let action = GestureAction::shortcut(&["Ctrl"], input);
        assert!(
            action.validate().is_ok(),
            "action for {input} must validate"
        );
    }

    // Stroke color normalization & validation.
    assert_eq!(normalize_hex_color("10b981").as_deref(), Some("#10B981"));
    assert!(normalize_hex_color("#XYZ123").is_none());
    let mut settings = MouseGesturesSettings {
        valid_stroke_color: "bad".into(),
        ..Default::default()
    };
    assert!(settings.validate().is_err());
    settings.normalize();
    assert_eq!(settings.valid_stroke_color, "#2563EB");
    assert_eq!(settings.invalid_stroke_color, "#9CA3AF");

    // Prefix continuation candidates respect app overrides, suppression, and disable.
    settings.app_profiles.push(AppGestureProfile {
        process_name: "msedge".into(),
        disabled: false,
        bindings: vec![
            MouseGestureBinding {
                id: Uuid::new_v4(),
                enabled: true,
                pattern: "DR".into(),
                name: "关闭 Edge 标签".into(),
                action: GestureAction::shortcut(&["Ctrl"], "W"),
                custom_points: Vec::new(),
            },
            MouseGestureBinding {
                id: Uuid::new_v4(),
                enabled: false,
                pattern: "DL".into(),
                name: "屏蔽恢复".into(),
                action: GestureAction::shortcut(&["Ctrl", "Shift"], "T"),
                custom_points: Vec::new(),
            },
            MouseGestureBinding {
                id: Uuid::new_v4(),
                enabled: true,
                pattern: "DRU".into(),
                name: "放大页面".into(),
                action: GestureAction::shortcut(&["Ctrl"], "="),
                custom_points: Vec::new(),
            },
        ],
    });
    settings.app_profiles.push(AppGestureProfile {
        process_name: "blender".into(),
        disabled: true,
        bindings: Vec::new(),
    });

    // Global "D" has continuations "DL" and "DR".
    let global_candidates = settings.prefix_candidates_for_process("D", "notepad.exe", 4);
    assert_eq!(
        global_candidates,
        vec![
            ("L".to_owned(), "恢复标签页".to_owned()),
            ("R".to_owned(), "关闭标签页".to_owned()),
        ]
    );
    // In msedge: "DL" is suppressed, "DR" uses app name, "DRU" is app-only.
    let edge_candidates = settings.prefix_candidates_for_process("D", "msedge.exe", 4);
    assert_eq!(
        edge_candidates,
        vec![
            ("R".to_owned(), "关闭 Edge 标签".to_owned()),
            ("RU".to_owned(), "放大页面".to_owned()),
        ]
    );
    // In blender (disabled): zero candidates.
    assert!(
        settings
            .prefix_candidates_for_process("D", "blender.exe", 4)
            .is_empty()
    );
}

#[test]
fn mouse_gestures_freeform_custom_strokes_match_orientation_and_respect_app_overrides() {
    // Every built-in freeform preset produces valid 32-point normalized templates.
    for preset in FREEFORM_PRESET_TEMPLATES {
        let pts = freeform_preset_points(preset.key);
        assert_eq!(pts.len(), 32, "preset {} must have 32 samples", preset.key);
        assert!(
            custom_stroke_similarity(&pts, &pts) > 0.99,
            "preset {} must self-match",
            preset.key
        );
    }

    // Orientation sensitivity: diagonal up-right (↗) does NOT match opposite (↙) or horizontal (→).
    let diag_ur = freeform_preset_points("diag_ur");
    let diag_dl = freeform_preset_points("diag_dl");
    let right_line = resample_normalize_stroke(&[(0.0, 0.0), (120.0, 0.0)]).expect("right line");
    assert!(custom_stroke_similarity(&diag_ur, &diag_dl) < 0.2);
    assert!(custom_stroke_similarity(&diag_ur, &right_line) < 0.65);

    // Register a custom V-shape and diagonal up-right gesture in settings.
    let v_id = Uuid::new_v4();
    let v_pattern = custom_gesture_pattern_key(v_id);
    let ur_id = Uuid::new_v4();
    let ur_pattern = custom_gesture_pattern_key(ur_id);
    let mut settings = MouseGesturesSettings::default();
    settings.bindings.push(MouseGestureBinding {
        id: v_id,
        enabled: true,
        pattern: v_pattern.clone(),
        name: "自由 V 形粘贴".into(),
        action: GestureAction::shortcut(&["Ctrl"], "V"),
        custom_points: freeform_preset_points("shape_v"),
    });
    settings.bindings.push(MouseGestureBinding {
        id: ur_id,
        enabled: true,
        pattern: ur_pattern.clone(),
        name: "斜向右上新标签".into(),
        action: GestureAction::shortcut(&["Ctrl"], "T"),
        custom_points: diag_ur,
    });
    // Suppress the custom V shape in notepad.exe.
    settings.app_profiles.push(AppGestureProfile {
        process_name: "notepad".into(),
        disabled: false,
        bindings: vec![MouseGestureBinding {
            id: Uuid::new_v4(),
            enabled: false,
            pattern: v_pattern.clone(),
            name: "屏蔽 V 形".into(),
            action: GestureAction::shortcut(&["Ctrl"], "V"),
            custom_points: freeform_preset_points("shape_v"),
        }],
    });
    settings.normalize();
    assert!(settings.validate().is_ok());
    assert!(settings.has_any_custom_stroke_binding());
    assert_eq!(format_gesture_pattern_arrows(&v_pattern), "自由手势");

    // Slightly noisy hand-drawn V trail matches "自由 V 形粘贴" in chrome.exe.
    let hand_v = vec![(100, 100), (125, 152), (148, 198), (176, 148), (204, 102)];
    assert_eq!(
        settings
            .resolve_binding_for_stroke("", &hand_v, "chrome.exe")
            .map(|b| b.name.as_str()),
        Some("自由 V 形粘贴")
    );
    // In notepad.exe, the custom V shape was suppressed.
    assert!(
        settings
            .resolve_binding_for_stroke("", &hand_v, "notepad.exe")
            .is_none()
    );
    // Diagonal up-right trail matches "斜向右上新标签".
    let hand_ur = vec![(300, 400), (350, 348), (402, 298)];
    assert_eq!(
        settings
            .resolve_binding_for_stroke("", &hand_ur, "chrome.exe")
            .map(|b| b.name.as_str()),
        Some("斜向右上新标签")
    );
    // Exact directional "L" still resolves "后退" cleanly.
    let hand_left = vec![(500, 300), (420, 300)];
    assert_eq!(
        settings
            .resolve_binding_for_stroke("L", &hand_left, "chrome.exe")
            .map(|b| b.name.as_str()),
        Some("后退")
    );
}
