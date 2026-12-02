use std::{fs, path::PathBuf};

use nxtools_core::{AppConfig, DesktopBasket, DesktopEdge, DesktopManagementSettings};
use uuid::Uuid;

struct Fixture {
    root: PathBuf,
    config: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("nxtools-desktop-management-{}", Uuid::new_v4()));
        fs::create_dir(&root).expect("create owned fixture");
        let config = root.join("config.json");
        Self { root, config }
    }

    fn basket(&self, name: &str) -> DesktopBasket {
        DesktopBasket {
            id: Uuid::new_v4(),
            name: name.into(),
            directory: self.root.join(name),
            display_device_name: r"\\.\DISPLAY2".into(),
            edge: DesktopEdge::Right,
            anchor: 0.25,
            panel_width: 360.0,
            panel_height: 320.0,
            layout: Default::default(),
            order: vec!["shortcut.lnk".into(), "folder".into()],
            auto_collapse_on_outside_click: true,
            auto_collapse_on_open: true,
            panel_opacity: 94,
            item_origins: Default::default(),
        }
    }

    fn initial(&self) -> AppConfig {
        let mut initial = AppConfig::default();
        initial.desktop_management.baskets = vec![self.basket("first"), self.basket("second")];
        initial.save_to(&self.config).expect("save initial config");
        AppConfig::load_from(&self.config).expect("normalized initial config")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).expect("remove owned fixture");
    }
}

#[test]
fn desktop_management_additive_defaults_load_without_writes_or_directories() {
    let fixture = Fixture::new();
    for section in [None, Some(serde_json::json!({}))] {
        let mut json = serde_json::json!({"theme": "system", "platform_pipe_name": "fixture"});
        if let Some(section) = section {
            json["desktop_management"] = section;
        }
        let bytes = serde_json::to_vec(&json).expect("legacy bytes");
        fs::write(&fixture.config, &bytes).expect("legacy config");
        let config = AppConfig::load_from(&fixture.config).expect("additive defaults");
        assert_eq!(
            config.desktop_management,
            DesktopManagementSettings::default()
        );
        assert!(!config.desktop_management.enabled);
        assert_eq!(fs::read(&fixture.config).expect("unchanged bytes"), bytes);
        assert_eq!(
            fs::read_dir(&fixture.root)
                .expect("fixture entries")
                .count(),
            1
        );
    }
    let basket = fixture.basket("not-created");
    let minimal = serde_json::json!({
        "id": basket.id, "name": basket.name, "directory": basket.directory,
        "display_device_name": basket.display_device_name, "anchor": 0.5
    });
    let restored: DesktopBasket =
        serde_json::from_value(minimal).expect("basket optional defaults");
    assert_eq!(restored.edge, DesktopEdge::Right);
    assert_eq!(restored.panel_width, 360.0);
    assert_eq!(restored.panel_height, 320.0);
    assert!(restored.order.is_empty());
    assert!(!restored.directory.exists());
}

#[test]
fn desktop_management_uuid_four_edges_and_stable_display_anchor_roundtrip() {
    let fixture = Fixture::new();
    let initial = fixture.initial();
    for (edge, wire) in [
        (DesktopEdge::Left, "left"),
        (DesktopEdge::Right, "right"),
        (DesktopEdge::Top, "top"),
        (DesktopEdge::Bottom, "bottom"),
    ] {
        let baseline = AppConfig::load_from(&fixture.config)
            .expect("current binding")
            .desktop_management;
        let mut desired = baseline.clone();
        desired.baskets[0].edge = edge;
        desired.baskets[0].anchor = 0.75;
        AppConfig::merge_desktop_management_settings(&fixture.config, &baseline, &desired)
            .expect("persist binding");
        let restored = AppConfig::load_from(&fixture.config).expect("restart");
        let basket = &restored.desktop_management.baskets[0];
        assert_eq!(basket.id, initial.desktop_management.baskets[0].id);
        assert_eq!(basket.display_device_name, r"\\.\DISPLAY2");
        assert_eq!(basket.edge, edge);
        assert_eq!(basket.anchor, 0.75);
        // The same binding projects on displays left/above the primary without persisting origins.
        for origin in [-3840.0, -1440.0, 0.0, 1920.0] {
            let position = origin + basket.anchor * 1000.0;
            assert_eq!((position - origin) / 1000.0, 0.75);
        }
        let json = serde_json::to_value(basket).expect("basket wire");
        assert_eq!(json["edge"], wire);
        assert_eq!(json["id"], basket.id.to_string());
        assert_eq!(json.as_object().expect("record").len(), 10);
        assert_eq!(json["layout"], serde_json::json!({"columns":3,"rows":2}));
        assert!(!basket.directory.exists());
    }
}

#[test]
fn desktop_management_each_changed_leaf_preserves_all_latest_unchanged_leaves() {
    let fixture = Fixture::new();
    let initial = fixture.initial();
    let baseline = &initial.desktop_management;
    let mut latest = initial.clone();
    latest.desktop_management.enabled = true;
    let current = &mut latest.desktop_management.baskets[0];
    current.name = "concurrent name".into();
    current.directory = fixture.root.join("concurrent directory");
    current.display_device_name = r"\\.\DISPLAY3".into();
    current.edge = DesktopEdge::Top;
    current.anchor = 0.8;
    current.panel_width = 600.0;
    current.panel_height = 700.0;
    current.order = vec!["new.txt".into()];
    latest.desktop_management.baskets[1].name = "other basket latest".into();
    latest.markdown_reader.font_size = 24;
    latest.system.close_to_tray = false;
    for (field, value) in [
        ("name", serde_json::json!("edited name")),
        (
            "directory",
            serde_json::json!(fixture.root.join("edited directory")),
        ),
        ("display_device_name", serde_json::json!(r"\\.\DISPLAY4")),
        ("edge", serde_json::json!("bottom")),
        ("anchor", serde_json::json!(0.6)),
        ("panel_width", serde_json::json!(480.0)),
        ("panel_height", serde_json::json!(520.0)),
        ("order", serde_json::json!(["edited.txt", "folder"])),
    ] {
        latest.save_to(&fixture.config).expect("concurrent update");
        let mut desired_json = serde_json::to_value(baseline).expect("baseline wire");
        desired_json["baskets"][0][field] = value.clone();
        let desired = serde_json::from_value(desired_json).expect("edited leaf");
        let merged =
            AppConfig::merge_desktop_management_settings(&fixture.config, baseline, &desired)
                .expect("merge edited leaf");
        let mut expected = serde_json::to_value(&latest).expect("latest wire");
        expected["desktop_management"]["baskets"][0][field] = value;
        assert_eq!(
            serde_json::to_value(&merged).expect("merged wire"),
            expected,
            "{field}"
        );
        assert_eq!(
            AppConfig::load_from(&fixture.config).expect("durable result"),
            merged
        );
    }
}

#[test]
fn desktop_management_stale_removals_and_concurrent_additions_are_keyed_by_id() {
    let fixture = Fixture::new();
    let initial = fixture.initial();
    let baseline = &initial.desktop_management;
    let concurrent = fixture.basket("concurrent addition");
    let own = fixture.basket("own addition");
    let mut latest = initial.clone();
    latest.desktop_management.baskets.push(concurrent.clone());
    latest.desktop_management.baskets.reverse();
    latest
        .save_to(&fixture.config)
        .expect("concurrent reorder and addition");
    let mut desired = baseline.clone();
    desired.enabled = true;
    desired.baskets.remove(0);
    desired.baskets[0].name = "renamed second".into();
    desired.baskets.push(own.clone());
    let merged = AppConfig::merge_desktop_management_settings(&fixture.config, baseline, &desired)
        .expect("keyed remove and add");
    assert!(merged.desktop_management.enabled);
    assert_eq!(merged.desktop_management.baskets.len(), 3);
    assert_eq!(merged.desktop_management.baskets[0], concurrent);
    assert_eq!(
        merged.desktop_management.baskets[1].id,
        baseline.baskets[1].id
    );
    assert_eq!(merged.desktop_management.baskets[1].name, "renamed second");
    assert_eq!(merged.desktop_management.baskets[2], own);
}

#[test]
fn desktop_management_stale_edit_does_not_resurrect_removed_basket() {
    let fixture = Fixture::new();
    let initial = fixture.initial();
    let baseline = &initial.desktop_management;
    let mut removal = baseline.clone();
    removal.baskets.remove(0);
    AppConfig::merge_desktop_management_settings(&fixture.config, baseline, &removal)
        .expect("concurrent removal");
    let bytes = fs::read(&fixture.config).expect("removed config bytes");
    let mut desired = baseline.clone();
    desired.enabled = true;
    desired.baskets[0].name = "stale rename".into();
    let failure = AppConfig::merge_desktop_management_settings(&fixture.config, baseline, &desired)
        .expect_err("removed ID conflicts");
    assert!(failure.to_string().contains("removed"));
    assert_eq!(fs::read(&fixture.config).expect("retained bytes"), bytes);
    let unchanged =
        AppConfig::merge_desktop_management_settings(&fixture.config, baseline, baseline)
            .expect("untouched missing ID remains absent");
    assert_eq!(unchanged.desktop_management, removal);
    AppConfig::merge_desktop_management_settings(&fixture.config, baseline, &removal)
        .expect("repeated explicit removal is harmless");
}

#[test]
fn desktop_management_same_new_id_is_idempotent_or_conflicts_without_overwrite() {
    let fixture = Fixture::new();
    let initial = fixture.initial();
    let baseline = &initial.desktop_management;
    let mut desired = baseline.clone();
    desired.baskets.push(fixture.basket("new"));
    AppConfig::merge_desktop_management_settings(&fixture.config, baseline, &desired)
        .expect("initial addition");
    AppConfig::merge_desktop_management_settings(&fixture.config, baseline, &desired)
        .expect("identical addition is idempotent");
    let bytes = fs::read(&fixture.config).expect("latest bytes");
    desired.baskets[2].name = "different addition".into();
    let failure = AppConfig::merge_desktop_management_settings(&fixture.config, baseline, &desired)
        .expect_err("same new ID with different record conflicts");
    assert!(failure.to_string().contains("already exists"));
    assert_eq!(fs::read(&fixture.config).expect("retained bytes"), bytes);
}

#[test]
fn desktop_management_validation_rejects_invalid_drafts_without_writes() {
    let fixture = Fixture::new();
    let initial = fixture.initial();
    let baseline = &initial.desktop_management;
    let bytes = fs::read(&fixture.config).expect("initial bytes");
    let mut invalid = Vec::new();
    let mut duplicate = baseline.clone();
    duplicate.baskets.push(duplicate.baskets[0].clone());
    invalid.push(duplicate);
    let mut empty = baseline.clone();
    empty.baskets[0].name = " \t ".into();
    invalid.push(empty);
    let mut relative = baseline.clone();
    relative.baskets[0].directory = "relative".into();
    invalid.push(relative);
    for anchor in [f64::NAN, f64::INFINITY, -0.1, 1.1] {
        let mut desired = baseline.clone();
        desired.baskets[0].anchor = anchor;
        invalid.push(desired);
    }
    for size in [f32::NAN, f32::INFINITY, 0.0, -1.0] {
        let mut width = baseline.clone();
        width.baskets[0].panel_width = size;
        invalid.push(width);
        let mut height = baseline.clone();
        height.baskets[0].panel_height = size;
        invalid.push(height);
    }
    for name in ["", ".", "..", "nested/file", r"nested\file"] {
        let mut desired = baseline.clone();
        desired.baskets[0].order = vec![name.into()];
        invalid.push(desired);
    }
    for desired in invalid {
        assert!(
            AppConfig::merge_desktop_management_settings(&fixture.config, baseline, &desired)
                .is_err()
        );
        assert_eq!(
            fs::read(&fixture.config).expect("invalid draft retains bytes"),
            bytes
        );
        let mut direct = initial.clone();
        direct.desktop_management = desired;
        assert!(direct.save_to(&fixture.config).is_err());
        assert_eq!(
            fs::read(&fixture.config).expect("direct save retains bytes"),
            bytes
        );
    }
    let mut invalid_baseline = baseline.clone();
    invalid_baseline
        .baskets
        .push(invalid_baseline.baskets[0].clone());
    assert!(
        AppConfig::merge_desktop_management_settings(&fixture.config, &invalid_baseline, baseline)
            .is_err()
    );
    assert_eq!(
        fs::read(&fixture.config).expect("baseline retains bytes"),
        bytes
    );
}

#[test]
fn desktop_management_invalid_persisted_records_cannot_be_erased_by_section_update() {
    let fixture = Fixture::new();
    let initial = fixture.initial();
    let baseline = &initial.desktop_management;
    for field in ["duplicate", "name", "directory", "anchor", "panel_width"] {
        let mut json = serde_json::to_value(&initial).expect("initial wire");
        match field {
            "duplicate" => {
                let record = json["desktop_management"]["baskets"][0].clone();
                json["desktop_management"]["baskets"]
                    .as_array_mut()
                    .expect("records")
                    .push(record);
            }
            "name" => json["desktop_management"]["baskets"][0][field] = "  ".into(),
            "directory" => json["desktop_management"]["baskets"][0][field] = "relative".into(),
            "anchor" => json["desktop_management"]["baskets"][0][field] = 2.0.into(),
            _ => json["desktop_management"]["baskets"][0][field] = 0.0.into(),
        }
        let bytes = serde_json::to_vec(&json).expect("invalid config bytes");
        fs::write(&fixture.config, &bytes).expect("inject invalid metadata");
        assert!(AppConfig::load_from(&fixture.config).is_err(), "{field}");
        assert!(
            AppConfig::merge_desktop_management_settings(
                &fixture.config,
                baseline,
                &DesktopManagementSettings::default()
            )
            .is_err()
        );
        assert!(
            AppConfig::update_section(&fixture.config, |config| config.system.close_to_tray =
                false)
            .is_err()
        );
        assert_eq!(
            fs::read(&fixture.config).expect("retained invalid bytes"),
            bytes
        );
    }
}

#[test]
fn desktop_management_corrupt_and_missing_targets_preserve_bytes_and_previous_config() {
    let fixture = Fixture::new();
    let initial = fixture.initial();
    let previous = initial.clone();
    let mut desired = initial.desktop_management.clone();
    desired.enabled = true;
    fs::write(&fixture.config, b"{broken").expect("inject corrupt config");
    assert!(
        AppConfig::merge_desktop_management_settings(
            &fixture.config,
            &initial.desktop_management,
            &desired
        )
        .is_err()
    );
    assert_eq!(
        fs::read(&fixture.config).expect("corrupt retained"),
        b"{broken"
    );
    fs::remove_file(&fixture.config).expect("inject missing config");
    assert!(
        AppConfig::merge_desktop_management_settings(
            &fixture.config,
            &initial.desktop_management,
            &desired
        )
        .is_err()
    );
    assert!(!fixture.config.exists());
    assert_eq!(initial, previous);
}

#[cfg(windows)]
#[test]
fn desktop_management_failed_atomic_replace_preserves_bytes_and_previous_config() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::new();
    let initial = fixture.initial();
    let previous = initial.clone();
    let bytes = fs::read(&fixture.config).expect("initial bytes");
    // Allow reads but deny delete-sharing: reread succeeds and the original rename must fail.
    let retained = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&fixture.config)
        .expect("hold target without delete sharing");
    let mut desired = initial.desktop_management.clone();
    desired.enabled = true;
    assert!(
        AppConfig::merge_desktop_management_settings(
            &fixture.config,
            &initial.desktop_management,
            &desired
        )
        .is_err()
    );
    assert_eq!(
        fs::read(&fixture.config).expect("old target retained"),
        bytes
    );
    assert_eq!(initial, previous);
    assert_eq!(
        fs::read_dir(&fixture.root)
            .expect("temporary cleanup")
            .count(),
        2
    );
    drop(retained);
    assert_eq!(
        AppConfig::load_from(&fixture.config).expect("old config valid"),
        initial
    );
}

#[test]
fn desktop_management_normalize_disable_remove_and_reset_never_touch_content() {
    let fixture = Fixture::new();
    let initial = fixture.initial();
    let basket = &initial.desktop_management.baskets[0];
    fs::create_dir(&basket.directory).expect("explicit fixture content directory");
    fs::create_dir(basket.directory.join("folder")).expect("fixture child folder");
    fs::write(
        basket.directory.join("shortcut.lnk"),
        b"opaque shortcut fixture",
    )
    .expect("fixture shortcut");
    fs::write(
        basket.directory.join("folder").join("file.txt"),
        b"retained payload",
    )
    .expect("fixture payload");
    let mut desired = initial.desktop_management.clone();
    desired.enabled = true;
    desired.baskets[0].name = "  Renamed  ".into();
    desired.baskets[0].order.reverse();
    desired.baskets[1].directory = fixture.root.join("never-created");
    let merged = AppConfig::merge_desktop_management_settings(
        &fixture.config,
        &initial.desktop_management,
        &desired,
    )
    .expect("metadata edit");
    assert_eq!(merged.desktop_management.baskets[0].name, "Renamed");
    assert_eq!(
        merged.desktop_management.baskets[0].directory,
        basket.directory
    );
    assert!(!merged.desktop_management.baskets[1].directory.exists());
    let mut normalized = desired.clone();
    normalized.normalize();
    assert_eq!(normalized, merged.desktop_management);
    normalized.normalize();
    assert_eq!(normalized, merged.desktop_management);
    let mut disabled = merged.desktop_management.clone();
    disabled.enabled = false;
    let merged = AppConfig::merge_desktop_management_settings(
        &fixture.config,
        &merged.desktop_management,
        &disabled,
    )
    .expect("disable");
    AppConfig::merge_desktop_management_settings(
        &fixture.config,
        &merged.desktop_management,
        &DesktopManagementSettings::default(),
    )
    .expect("unregister only");
    AppConfig::default()
        .save_to(&fixture.config)
        .expect("explicit config reset");
    assert_eq!(
        fs::read(basket.directory.join("shortcut.lnk")).expect("shortcut remains"),
        b"opaque shortcut fixture"
    );
    assert_eq!(
        fs::read(basket.directory.join("folder").join("file.txt")).expect("folder remains"),
        b"retained payload"
    );
    assert!(!fixture.root.join("Renamed").exists());
    assert!(!fixture.root.join("never-created").exists());
}

#[test]
fn desktop_management_layout_legacy_defaults_and_invalid_grid_are_explicit() {
    let fixture = Fixture::new();
    let basket = fixture.basket("layout");
    let mut legacy = serde_json::to_value(&basket).expect("basket metadata");
    legacy
        .as_object_mut()
        .expect("basket object")
        .remove("layout");
    let restored: DesktopBasket = serde_json::from_value(legacy.clone()).expect("legacy basket");
    let saved = serde_json::to_value(&restored).expect("normalized layout");
    assert_eq!(saved["layout"], serde_json::json!({"columns":3,"rows":2}));
    for (columns, rows) in [(0, 2), (3, 0), (9, 2), (3, 9)] {
        let mut invalid = legacy.clone();
        invalid["layout"] = serde_json::json!({"columns":columns,"rows":rows});
        let basket = serde_json::from_value(invalid).expect("typed layout draft");
        assert!(
            DesktopManagementSettings {
                enabled: true,
                baskets: vec![basket],
                auto_sync_desktop_shortcuts: true,
            }
            .validate()
            .is_err()
        );
    }
}

#[test]
fn desktop_management_layout_is_one_changed_leaf_and_preserves_other_basket_fields() {
    let fixture = Fixture::new();
    let initial = fixture.initial();
    let baseline = initial.desktop_management;
    let mut latest = baseline.clone();
    latest.baskets[0].name = "concurrent name".into();
    latest.baskets[0].panel_width = 640.;
    AppConfig::merge_desktop_management_settings(&fixture.config, &baseline, &latest)
        .expect("concurrent fields");
    let mut edited = serde_json::to_value(&baseline).expect("layout draft");
    edited["baskets"][0]["layout"] = serde_json::json!({"columns":5,"rows":4});
    let desired = serde_json::from_value(edited).expect("typed edited layout");
    let committed =
        AppConfig::merge_desktop_management_settings(&fixture.config, &baseline, &desired)
            .expect("layout-only commit");
    let basket = &committed.desktop_management.baskets[0];
    assert_eq!(basket.name, "concurrent name");
    assert_eq!(basket.panel_width, 640.);
    assert_eq!(
        serde_json::to_value(basket).expect("persisted grid")["layout"],
        serde_json::json!({"columns":5,"rows":4})
    );
    assert_eq!(committed.desktop_management.baskets[1], baseline.baskets[1]);
}

#[test]
fn desktop_management_tile_size_and_panel_preferences_roundtrip_and_validate() {
    let fixture = Fixture::new();
    let initial = fixture.initial();
    let baseline = initial.desktop_management;
    let mut desired = baseline.clone();
    desired.baskets[0].layout.tile_size = nxtools_core::DesktopTileSize::Small;
    desired.baskets[0].layout.auto_grid = false;
    desired.baskets[0].auto_collapse_on_outside_click = false;
    desired.baskets[0].auto_collapse_on_open = false;
    desired.baskets[0].panel_opacity = 80;
    let committed =
        AppConfig::merge_desktop_management_settings(&fixture.config, &baseline, &desired)
            .expect("preferences merge");
    let saved = &committed.desktop_management.baskets[0];
    assert_eq!(saved.layout.tile_size, nxtools_core::DesktopTileSize::Small);
    assert!(!saved.layout.auto_grid);
    assert!(!saved.auto_collapse_on_outside_click);
    assert!(!saved.auto_collapse_on_open);
    assert_eq!(saved.panel_opacity, 80);
    for invalid_opacity in [0, 49, 101] {
        let mut bad = desired.clone();
        bad.baskets[0].panel_opacity = invalid_opacity;
        assert!(bad.validate().is_err());
    }
    let mut with_origins = committed.desktop_management.clone();
    with_origins.baskets[0]
        .item_origins
        .insert("report.pdf".into(), PathBuf::from(r"D:\Work\Reports"));
    let saved_origins = AppConfig::merge_desktop_management_settings(
        &fixture.config,
        &committed.desktop_management,
        &with_origins,
    )
    .expect("save item_origins");
    assert_eq!(
        saved_origins.desktop_management.baskets[0]
            .item_origins
            .get("report.pdf"),
        Some(&PathBuf::from(r"D:\Work\Reports"))
    );
    let mut bad_origin = saved_origins.desktop_management.clone();
    bad_origin.baskets[0]
        .item_origins
        .insert("bad.txt".into(), PathBuf::from("relative/folder"));
    assert!(bad_origin.validate().is_err());
    let mut bad_key = saved_origins.desktop_management.clone();
    bad_key.baskets[0]
        .item_origins
        .insert("sub/file.txt".into(), PathBuf::from(r"D:\Work"));
    assert!(bad_key.validate().is_err());
}
