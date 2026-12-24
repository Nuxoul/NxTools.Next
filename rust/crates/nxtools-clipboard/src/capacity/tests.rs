use super::*;
use crate::{CaptureSource, TextCapture};

fn insert(history: &mut ClipboardHistory, text: &str, when: i64, icon: &Path) -> i64 {
    history
        .capture(TextCapture {
            text: text.to_owned(),
            native_formats: Vec::new(),
            captured_at_unix_ms: when,
            source: CaptureSource {
                window_handle: 0,
                process_id: 0,
                process_name: String::new(),
                process_icon_path: icon.to_string_lossy().into_owned(),
                window_title: String::new(),
            },
        })
        .expect("capture");
    history.connection.last_insert_rowid()
}

#[test]
fn preview_counts_shared_assets_once_and_protects_recent_and_pinned_rows() {
    let dir = tempfile::tempdir().expect("root");
    let root = dir.path().join("images");
    std::fs::create_dir(&root).expect("assets");
    let icon = root.join("source.png");
    std::fs::write(&icon, [0_u8; 40]).expect("icon");
    let mut history = ClipboardHistory::open(dir.path().join("db")).expect("history");
    let old = insert(&mut history, "aaaa", 1, &icon);
    let pinned = insert(&mut history, "bbbb", 2, &icon);
    let favorite = insert(&mut history, "cccc", 3, &icon);
    let new = insert(&mut history, "dddd", 4, &icon);
    history.set_pinned(pinned, true).expect("pin");
    history.set_favorite(favorite, true).expect("favorite");
    let preview = history.preview_capacity(&root, 52).expect("preview");
    assert_eq!(
        (
            preview.used_bytes,
            preview.remaining_bytes,
            preview.affected
        ),
        (56, 52, 1)
    );
    assert_eq!(history.counts().expect("no preview writes").total, 4);
    history.apply_capacity(&preview, 500).expect("soft delete");
    let ids: Vec<_> = history
        .recent(10)
        .expect("recent")
        .into_iter()
        .map(|row| row.id)
        .collect();
    assert!(!ids.contains(&old));
    assert!(ids.contains(&new) && ids.contains(&pinned) && ids.contains(&favorite));
    assert!(icon.exists());
    let protected = history
        .preview_capacity(&root, 1)
        .expect("protected over budget");
    assert_eq!(protected.remaining_bytes, 48);
}

#[test]
fn external_images_are_not_owned_and_a_changed_preview_cannot_delete_rows() {
    let dir = tempfile::tempdir().expect("root");
    let root = dir.path().join("images");
    let external = dir.path().join("original.png");
    std::fs::write(&external, [0_u8; 64]).expect("external");
    let mut history = ClipboardHistory::open(dir.path().join("db")).expect("history");
    let id = insert(&mut history, "hello", 1, Path::new(""));
    history
        .connection
        .execute(
            "UPDATE clipboard_items SET image_path=?1 WHERE id=?2",
            rusqlite::params![external.to_string_lossy(), id],
        )
        .expect("reference original");
    let preview = history.preview_capacity(&root, 2).expect("preview");
    assert_eq!(preview.used_bytes, 5);
    history.set_favorite(id, true).expect("protect");
    assert!(history.apply_capacity(&preview, 100).is_err());
    assert_eq!(history.counts().expect("still active").total, 1);
    assert!(external.exists());
}
