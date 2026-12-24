use super::history::Store;

#[test]
fn markdown_reader_history_deduplicates_names_and_keeps_before_restore() {
    let folder = tempfile::tempdir().expect("create history fixture directory");
    let database = folder.path().join("history.sqlite3");
    let source = folder.path().join("document.md");
    let first = b"\xef\xbb\xbf# First\r\n";
    let second = b"# Second\n";
    let third = b"# Latest\n";
    std::fs::write(&source, third).expect("write latest history source fixture");
    let mut store = Store::open(&database).expect("open history fixture database");
    let first_id = store
        .record(&source, first, "opened")
        .expect("record initial history version");
    assert_eq!(
        store
            .record(&source, first, "saved")
            .expect("record duplicate history version"),
        first_id
    );
    store
        .rename(&source, first_id, "Initial")
        .expect("name initial history version");
    store
        .record(&source, second, "saved")
        .expect("record second history version");
    drop(store);
    let mut store = Store::open(&database).expect("reopen persisted history database");
    let rows = store
        .list(&source)
        .expect("list persisted history versions");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].name.as_deref(), Some("Initial"));
    store
        .restore(&source, first_id, third)
        .expect("restore initial history version");
    assert_eq!(
        std::fs::read(&source).expect("read restored source bytes"),
        first
    );
    let latest = store.list(&source).expect("list history after restore");
    assert_eq!(latest.len(), 4);
    assert_eq!(
        store
            .bytes(&source, latest[1].id)
            .expect("read recoverable before-restore version"),
        third
    );
}

#[test]
fn markdown_reader_history_global_quota_evicts_oldest_unnamed_versions_first() {
    let folder = tempfile::tempdir().expect("create quota history fixture");
    let database = folder.path().join("history.sqlite3");
    let doc_a = folder.path().join("a.md");
    let doc_b = folder.path().join("b.md");
    let mut store = Store::open(&database).expect("open quota database");

    let named_id = store
        .record_with_limits(&doc_a, b"named-payload-01", "opened", 4, 100)
        .expect("record named version");
    store
        .rename(&doc_a, named_id, "Pinned")
        .expect("pin version name");

    let unnamed_old = store
        .record_with_limits(&doc_a, b"unnamed-old-0002", "saved", 4, 100)
        .expect("record oldest unnamed");
    let unnamed_mid = store
        .record_with_limits(&doc_b, b"unnamed-mid-0003", "opened", 4, 100)
        .expect("record second unnamed");
    let unnamed_new = store
        .record_with_limits(&doc_b, b"unnamed-new-0004", "saved", 4, 100)
        .expect("record third unnamed");
    assert_eq!(store.total_stats().expect("stats at cap").0, 4);

    // Exceed global row cap (4) -> oldest unnamed version (unnamed_old) is evicted while older named version survives!
    let fifth = store
        .record_with_limits(&doc_b, b"unnamed-five0005", "saved", 4, 100)
        .expect("record fifth version");
    let (rows, bytes) = store.total_stats().expect("stats after row eviction");
    assert_eq!(rows, 4);
    assert!(bytes <= 100);
    assert!(
        store.bytes(&doc_a, named_id).is_ok(),
        "named version survives ahead of unnamed"
    );
    assert!(
        store.bytes(&doc_a, unnamed_old).is_err(),
        "oldest unnamed evicted first"
    );
    assert!(store.bytes(&doc_b, unnamed_mid).is_ok());
    assert!(store.bytes(&doc_b, unnamed_new).is_ok());
    assert!(store.bytes(&doc_b, fifth).is_ok());

    // Exceed global byte cap (40 bytes) -> evicts unnamed versions in age order while preserving named + newest.
    let big = vec![b'x'; 24];
    let latest_id = store
        .record_with_limits(&doc_b, &big, "saved", 10, 40)
        .expect("record byte-capped version");
    let (rows_after_bytes, bytes_after) = store.total_stats().expect("stats after byte eviction");
    assert!(
        bytes_after <= 40,
        "global bytes stayed within cap: {bytes_after}"
    );
    assert_eq!(
        rows_after_bytes, 2,
        "named (16B) + latest (24B) fit exactly within 40B cap"
    );
    assert!(
        store.bytes(&doc_a, named_id).is_ok(),
        "named version still preserved"
    );
    assert!(
        store.bytes(&doc_b, latest_id).is_ok(),
        "newly inserted version preserved"
    );
}
