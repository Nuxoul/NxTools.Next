use super::*;
use crate::{ClipboardNativeFormat, ImageCapture, TextCapture};

fn capture_text(
    history: &mut ClipboardHistory,
    text: String,
    icon: &Path,
    native_formats: Vec<ClipboardNativeFormat>,
) -> i64 {
    let outcome = history
        .capture(TextCapture {
            text,
            native_formats,
            source: CaptureSource {
                window_handle: 1,
                process_id: 2,
                process_name: "editor".into(),
                process_icon_path: icon.to_string_lossy().into_owned(),
                window_title: String::new(),
            },
            captured_at_unix_ms: 100,
        })
        .expect("capture fixture");
    let CaptureOutcome::Inserted(item) = outcome else {
        panic!("fixture must be unique");
    };
    item.id
}

fn native(path: &Path, order: u32) -> ClipboardNativeFormat {
    ClipboardNativeFormat {
        format_id: 10 - order,
        format_name: format!("fixture-{order}"),
        data_path: path.to_string_lossy().into_owned(),
        size_bytes: 4,
        sort_order: order,
    }
}

fn assert_unchanged(destination: &Path, previous: &[u8]) {
    assert_eq!(
        fs::read(destination).expect("read previous export"),
        previous
    );
    assert_eq!(
        fs::read_dir(destination.parent().expect("export folder"))
            .expect("list export folder")
            .count(),
        1,
        "only the original destination should remain"
    );
}

#[test]
fn export_and_import_enforce_identical_inclusive_uncompressed_limits() {
    let dir = tempfile::tempdir().expect("temporary history");
    let root = dir.path();
    let mut history = ClipboardHistory::open(root.join("source.db")).expect("open source");
    let icon = root.join("icon.png");
    let data = root.join("format.bin");
    fs::write(&icon, b"abc").expect("icon");
    fs::write(&data, b"1234").expect("format");
    for suffix in ["a", "b"] {
        capture_text(
            &mut history,
            format!("{}{}", "\0\"中".repeat(500), suffix),
            &icon,
            vec![native(&data, 0)],
        );
    }
    let destination = root.join("exports/portable.nxtclip");
    history
        .export_archive(&destination)
        .expect("initial export");
    let manifest_bytes = ZipArchive::new(File::open(&destination).expect("open ZIP"))
        .expect("ZIP")
        .by_name("manifest.json")
        .expect("manifest")
        .size();
    let limits = ArchiveLimits {
        items: 2,
        manifest_bytes,
        asset_bytes: 4,
        total_asset_bytes: 7,
    };
    let report = export_with_limits(&history, &destination, limits).expect("inclusive limits");
    assert_eq!((report.item_count, report.asset_count), (2, 2));
    let previous = fs::read(&destination).expect("saved archive");
    let mut target = ClipboardHistory::open(root.join("target.db")).expect("open target");
    let assets = root.join("assets");
    for budget in [
        ArchiveLimits { items: 1, ..limits },
        ArchiveLimits {
            manifest_bytes: manifest_bytes - 1,
            ..limits
        },
        ArchiveLimits {
            asset_bytes: 3,
            ..limits
        },
        ArchiveLimits {
            total_asset_bytes: 6,
            ..limits
        },
    ] {
        let export = export_with_limits(&history, &destination, budget).expect_err("over budget");
        assert_unchanged(&destination, &previous);
        let import = import_with_limits(&mut target, &destination, &assets, budget)
            .expect_err("import must reject the same limit");
        assert_eq!(
            std::mem::discriminant(&export),
            std::mem::discriminant(&import)
        );
        assert_eq!(target.counts().expect("target count").total, 0);
        assert_eq!(fs::read_dir(&assets).expect("assets").count(), 1);
        assert_eq!(
            fs::read_dir(assets.join("native-formats"))
                .expect("formats")
                .count(),
            0
        );
    }
    let imported = import_with_limits(&mut target, &destination, &assets, limits)
        .expect("restore at exact limits");
    assert_eq!(
        (imported.inserted, imported.skipped, imported.assets_written),
        (2, 0, 2)
    );
}

#[test]
fn missing_required_assets_block_publication_but_optional_icons_are_reported_per_row() {
    let dir = tempfile::tempdir().expect("temporary history");
    let root = dir.path();
    let mut history = ClipboardHistory::open(root.join("source.db")).expect("open source");
    let absent = root.join("unavailable.png");
    for text in ["one", "two"] {
        capture_text(&mut history, text.into(), &absent, Vec::new());
    }
    let id = capture_text(&mut history, "no icon".into(), Path::new(""), Vec::new());
    let destination = root.join("exports/history.nxtclip");
    let report = history
        .export_archive(&destination)
        .expect("optional icons");
    assert_eq!(
        (report.item_count, report.asset_count, report.omitted_icons),
        (3, 0, 2)
    );
    let previous = fs::read(&destination).expect("preserved archive");
    let source = history.active_item(id).expect("capture source").source;
    for path in [&absent, &root.join("moved.jpg")] {
        history
            .capture_image(ImageCapture {
                image_path: path.to_string_lossy().into_owned(),
                width: 10,
                height: 20,
                native_formats: Vec::new(),
                source: source.clone(),
                captured_at_unix_ms: 2,
            })
            .expect("reference external image");
    }
    assert!(matches!(
        history.export_archive(&destination),
        Err(ClipboardArchiveError::MissingAssets {
            images: 2,
            native_formats: 0
        })
    ));
    assert_unchanged(&destination, &previous);
    capture_text(
        &mut history,
        "rich".into(),
        &absent,
        vec![native(&absent, 0)],
    );
    assert!(matches!(
        history.export_archive(&destination),
        Err(ClipboardArchiveError::MissingAssets {
            images: 2,
            native_formats: 1
        })
    ));
    assert_unchanged(&destination, &previous);
    let mut target = ClipboardHistory::open(root.join("target.db")).expect("open target");
    let restored = target
        .import_archive(&destination, &root.join("assets"))
        .expect("old archive");
    assert_eq!((restored.inserted, restored.skipped), (3, 0));
}

#[cfg(windows)]
#[test]
fn locked_previous_export_survives_rename_failure_without_a_temporary_sibling() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = tempfile::tempdir().expect("temporary history");
    let mut history = ClipboardHistory::open(dir.path().join("source.db")).expect("open source");
    let destination = dir.path().join("exports/previous.nxtclip");
    history.export_archive(&destination).expect("first export");
    let previous = fs::read(&destination).expect("previous bytes");
    capture_text(&mut history, "changed".into(), Path::new(""), Vec::new());
    let locked = File::options()
        .read(true)
        .share_mode(1)
        .open(&destination)
        .expect("deny delete");
    assert!(matches!(
        history.export_archive(&destination),
        Err(ClipboardArchiveError::Io(_))
    ));
    assert_unchanged(&destination, &previous);
    drop(locked);
    history
        .export_archive(&destination)
        .expect("replace after unlock");
    assert_ne!(fs::read(&destination).expect("replacement"), previous);
}

#[test]
fn cursor_export_preserves_full_order_and_shared_native_assets_across_tied_pages() {
    let dir = tempfile::tempdir().expect("temporary history");
    let root = dir.path();
    let mut history = ClipboardHistory::open(root.join("source.db")).expect("open source");
    let data = root.join("data.bin");
    let alias = root.join("same-bytes.bin");
    fs::write(&data, b"1234").expect("format");
    fs::write(&alias, b"1234").expect("second path");
    for index in 0..(2 * EXPORT_PAGE_SIZE + 5) {
        let formats = if index % 3 == 0 {
            Vec::new()
        } else {
            vec![native(&alias, 1), native(&data, 0)]
        };
        let id = capture_text(
            &mut history,
            format!("{}\0{index}", "中".repeat(500)),
            Path::new(""),
            formats,
        );
        if index == 0 {
            history.soft_delete(id, 5).expect("exclude deleted");
        } else if index % 5 == 0 {
            history.set_pinned(id, true).expect("pin");
        } else if index % 7 == 0 {
            history.mark_used(id, 200).expect("move by use");
        }
    }
    let expected = history.recent(500).expect("full order");
    let destination = root.join("portable.nxtclip");
    let report = export_with_limits(
        &history,
        &destination,
        ArchiveLimits {
            total_asset_bytes: 4,
            ..LIMITS
        },
    )
    .expect("paged export");
    assert_eq!((report.item_count, report.asset_count), (expected.len(), 1));
    let mut zip = ZipArchive::new(File::open(&destination).expect("open export")).expect("ZIP");
    assert_eq!(zip.len(), 2);
    let manifest = read_manifest(&mut zip, LIMITS).expect("manifest");
    assert_eq!(manifest.items.len(), expected.len());
    for (entry, row) in manifest.items.iter().zip(&expected) {
        assert_eq!(entry.text, row.text);
        assert_eq!(entry.last_used_at_unix_ms, Some(row.last_used_at_unix_ms));
        let formats = history.native_formats(row.id).expect("ordered formats");
        assert_eq!(entry.formats.len(), formats.len());
        for (saved, original) in entry.formats.iter().zip(formats) {
            assert_eq!(saved.format_id, original.format_id);
            assert_eq!(saved.sort_order, original.sort_order);
        }
    }
    let mut target = ClipboardHistory::open(root.join("target.db")).expect("open target");
    let assets = root.join("assets");
    let first = target
        .import_archive(&destination, &assets)
        .expect("restore shared formats");
    assert_eq!((first.inserted, first.assets_written), (expected.len(), 1));
    let again = target
        .import_archive(&destination, &assets)
        .expect("merge shared formats");
    assert_eq!((again.updated, again.assets_written), (expected.len(), 0));
}

#[test]
fn matching_visible_text_does_not_merge_distinct_native_payloads() {
    let dir = tempfile::tempdir().expect("temporary history");
    let root = dir.path();
    let mut source = ClipboardHistory::open(root.join("source.db")).expect("open source");
    for (idx, bytes) in ["aaaa", "bbbb"].into_iter().enumerate() {
        let data = root.join(bytes);
        fs::write(&data, bytes).expect("native data");
        let outcome = source
            .persist_payload(
                HistoryPayload::Text("same".into()),
                vec![native(&data, 0)],
                CaptureSource {
                    window_handle: 1,
                    process_id: 2,
                    process_name: "editor".into(),
                    process_icon_path: String::new(),
                    window_title: String::new(),
                },
                100 + idx as i64,
                Some(RestoreMetadata {
                    last_used_at_unix_ms: 100 + idx as i64,
                    is_favorite: false,
                    is_pinned: false,
                }),
            )
            .expect("seed archived row");
        assert!(matches!(outcome, CaptureOutcome::Inserted(_)));
    }
    let path = root.join("native.nxtclip");
    source.export_archive(&path).expect("export");
    let mut target = ClipboardHistory::open(root.join("target.db")).expect("open target");
    let assets = root.join("assets");
    assert_eq!(
        target
            .import_archive(&path, &assets)
            .expect("restore")
            .inserted,
        2
    );
    assert_eq!(
        target
            .import_archive(&path, &assets)
            .expect("merge")
            .updated,
        2
    );
    let rows = target.recent(10).expect("restored rows");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.copy_count == 1));
    assert_ne!(
        target
            .native_formats(rows[0].id)
            .expect("first native format"),
        target
            .native_formats(rows[1].id)
            .expect("second native format")
    );
}

#[test]
fn older_import_keeps_an_icon_still_referenced_during_deletion_grace() {
    let dir = tempfile::tempdir().expect("temporary history");
    let root = dir.path();
    let icon = root.join("icon.png");
    fs::write(&icon, b"original").expect("source icon");
    let mut remote = ClipboardHistory::open(root.join("remote.db")).expect("open source");
    capture_text(&mut remote, "shared".into(), &icon, Vec::new());
    let path = root.join("history.nxtclip");
    remote.export_archive(&path).expect("export");
    let mut local = ClipboardHistory::open(root.join("local.db")).expect("open target");
    let assets = root.join("assets");
    let restored_icon = assets.join(format!("source-{:x}.png", Sha256::digest(b"original")));
    let deleted = capture_text(&mut local, "deleted".into(), &restored_icon, Vec::new());
    local.soft_delete(deleted, 101).expect("soft delete");
    let active = capture_text(&mut local, "shared".into(), Path::new(""), Vec::new());
    let report = local.import_archive(&path, &assets).expect("merge");
    assert_eq!((report.updated, report.assets_written), (1, 1));
    assert!(
        local
            .active_item(active)
            .expect("active")
            .source
            .process_icon_path
            .is_empty()
    );
    local.restore(deleted).expect("restore soft-deleted row");
    assert_eq!(fs::read(restored_icon).expect("retained icon"), b"original");
}
