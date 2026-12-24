use super::*;
use files::{Artifacts, Inventory, Module};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

fn fixture(root: &Path) -> Inventory {
    let paths = nxtools_core::AppPaths {
        data_dir: root.join("relocated/data"),
        config_dir: root.join("relocated/config"),
        cache_dir: root.join("fixed/cache"),
        log_dir: root.join("fixed/logs"),
    };
    for dir in [&paths.data_dir, &paths.log_dir, &paths.cache_dir] {
        fs::create_dir_all(dir).expect("create storage root");
    }
    Inventory {
        clipboard: Some(paths.cache_dir.join("independent/clipboard.db")),
        archive: Some(paths.cache_dir.join("archive/sessions")),
        index: root.join("unavailable"),
        downloads: Some(Artifacts::default()),
        paths,
    }
}

fn write(path: &Path, bytes: usize) {
    fs::create_dir_all(path.parent().expect("fixture parent")).expect("create fixture folder");
    fs::write(path, vec![1; bytes]).expect("write storage fixture");
}

fn expired(path: &Path, bytes: usize) {
    write(path, bytes);
    fs::File::options()
        .write(true)
        .open(path)
        .expect("open log for aging")
        .set_modified(SystemTime::now() - Duration::from_secs(16 * 86400))
        .expect("set expired timestamp");
}

#[test]
fn relocated_and_nested_roots_count_shared_assets_once_without_walking_downloads() {
    let root = tempfile::tempdir().expect("relocation directory");
    let mut inventory = fixture(root.path());
    let db = inventory.clipboard.as_ref().expect("clipboard database");
    write(db, 10);
    write(&db.with_file_name("clipboard.db-wal"), 2);
    write(&db.with_file_name("clipboard-images/shared.png"), 30);
    write(
        &inventory.paths.data_dir.join("markdown-versions.sqlite3"),
        4,
    );
    write(
        &nxtools_ocr::default_pack_dir(&inventory.paths.data_dir).join("model"),
        5,
    );
    write(
        &inventory
            .archive
            .as_ref()
            .expect("archive sessions root")
            .join("lease/item"),
        6,
    );
    let partial = root.path().join("user/active.part");
    write(&partial, 7);
    write(&partial.with_file_name("unrelated.part"), 1024);
    write(&partial.with_file_name("original.png"), 2048);
    inventory
        .downloads
        .as_mut()
        .expect("partial downloads")
        .partials = vec![partial.clone(), partial];
    let completed = inventory.paths.cache_dir.join("user-download.bin");
    write(&completed, 4096);
    inventory
        .downloads
        .as_mut()
        .expect("completed downloads")
        .finals
        .push(completed);
    let report = inventory
        .scan(&AtomicBool::new(false))
        .expect("complete inventory");
    assert_eq!(report.occupied(), 64);
    assert_eq!(report.largest[0].bytes, 30);
    assert_eq!(report.largest[0].module, Module::Assets);
    assert!(
        report
            .rows
            .iter()
            .any(|row| row.module == Module::Index && row.errors > 0)
    );
    assert!(report.candidates.is_empty());
}

#[test]
fn recheck_changed_missing_and_newly_owned_paths_and_report_only_successful_deletes() {
    let root = tempfile::tempdir().expect("cleanup directory");
    let mut inventory = fixture(root.path());
    let log = |day| {
        root.path()
            .join(format!("fixed/logs/desktop.log.2020-01-{day:02}"))
    };
    for day in 1..=4 {
        expired(&log(day), day);
    }
    let stage = inventory
        .paths
        .cache_dir
        .join(".data-location-123-1600000000000000000.tmp");
    expired(&stage, 11);
    let protected = [
        inventory.paths.log_dir.join("desktop.log.2020-01-01.bak"),
        inventory
            .paths
            .log_dir
            .join("nested/desktop.log.2020-01-01"),
        inventory.paths.log_dir.join("desktop.log.2099-01-01"),
        inventory.paths.cache_dir.join("data-location.json"),
        inventory.paths.cache_dir.join("unknown.tmp"),
        inventory
            .paths
            .cache_dir
            .join("archive/sessions/leased.tmp"),
        inventory
            .paths
            .cache_dir
            .join("independent/clipboard-images/shared.png"),
        log(5),
    ];
    for path in &protected {
        expired(path, 10);
    }
    inventory
        .downloads
        .as_mut()
        .expect("download paths")
        .partials
        .push(log(5));
    write(&log(6), 20);
    let stop = AtomicBool::new(false);
    let preview = inventory.scan(&stop).expect("cleanup preview");
    assert_eq!(preview.reclaimable(), 21);
    assert_eq!(preview.candidates.len(), 5);
    assert!(stage.exists());
    expired(&log(2), 22);
    fs::remove_file(log(3)).expect("remove preview candidate");
    inventory
        .downloads
        .as_mut()
        .expect("new download paths")
        .finals
        .push(log(4));
    let result = inventory.cleanup(&preview.candidates, &stop);
    assert_eq!(
        (
            result.released,
            result.deleted,
            result.skipped,
            result.failed
        ),
        (12, 2, 2, 1)
    );
    assert!(!log(1).exists() && !stage.exists());
    assert!(log(2).exists() && log(4).exists() && log(6).exists());
    assert!(protected.iter().all(|path| path.exists()));
}

#[test]
fn cancelled_work_stale_confirmation_and_missing_download_authority_cannot_delete() {
    let root = tempfile::tempdir().expect("cancellation directory");
    let mut inventory = fixture(root.path());
    let path = inventory.paths.log_dir.join("desktop.log.2020-02-02");
    expired(&path, 90);
    let stopped = AtomicBool::new(true);
    assert!(inventory.scan(&stopped).is_none());
    let report = inventory
        .scan(&AtomicBool::new(false))
        .expect("fresh inventory");
    assert_eq!(report.reclaimable(), 90);
    let result = inventory.cleanup(&report.candidates, &stopped);
    assert!(result.cancelled && result.deleted == 0);
    inventory.downloads = None;
    assert_eq!(
        inventory
            .cleanup(&report.candidates, &AtomicBool::new(false))
            .deleted,
        0
    );
    let mut center = Center {
        report: Some(report),
        ..Default::default()
    };
    let id = center.report.as_ref().expect("pending preview").id;
    assert!(center.take_preview(uuid::Uuid::new_v4()).is_none());
    assert!(center.take_preview(id).is_some());
    assert!(center.take_preview(id).is_none());
    assert!(path.exists());
}

#[cfg(windows)]
#[test]
fn open_log_is_not_deleted_even_if_it_was_idle_during_preview() {
    let root = tempfile::tempdir().expect("open log fixture");
    let inventory = fixture(root.path());
    let path = inventory.paths.log_dir.join("desktop.log.2020-02-02");
    expired(&path, 90);
    let stop = AtomicBool::new(false);
    let report = inventory.scan(&stop).expect("unlocked preview");
    let _reader = fs::File::open(&path).expect("keep log in use");
    assert_eq!(inventory.cleanup(&report.candidates, &stop).deleted, 0);
    assert!(path.exists());
}

#[gpui_kit::test]
fn settings_cancel_preview_folder_routing_and_window_retirement(cx: &mut gpui_kit::TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    // Test the two decisions independently of the platform animation clock.
    cx.update(|cx| cx.set_reduce_motion(true));
    let (app, root, _) = super::super::tests::application_fixture(cx, "storage-preview");
    let inventory = fixture(&root);
    let log = inventory.paths.log_dir.join("desktop.log.2020-01-01");
    expired(&log, 123);
    let engine =
        nxtools_download::DownloadEngine::open_in_memory().expect("isolated download engine");
    let (bridge, endpoint) = nxtools_ipc::platform_bridge(16);
    endpoint.set_connected_for_contract_test(true);
    app.update(cx, |app, cx| {
        app.data_paths = Some(inventory.paths.clone());
        app.bind_storage_downloads(engine.downgrade());
        app.open_window(cx);
        app.platform = Some(Rc::new(bridge));
    });
    cx.run_until_parked();
    let (handle, view) = cx.read(|cx| {
        let app = app.read(cx);
        (
            app.window.expect("settings window"),
            app.settings_view.clone().expect("settings view"),
        )
    });
    let mut surface = gpui_kit::VisualTestContext::from_window(handle, cx);
    surface.simulate_resize(size(px(900.0), px(900.0)));
    super::super::kit_migration_tests::select_page(&mut surface, 4);
    surface.refresh().expect("render idle storage center");
    assert!(
        surface.debug_bounds("storage-header").is_some()
            && surface.debug_bounds("storage-idle-card").is_some(),
        "idle storage center must show header and structured on-demand scan card"
    );
    view.update(&mut surface, |view, cx| {
        assert!(!view.storage.busy() && view.storage.report.is_none());
        view.storage.report = inventory.scan(&AtomicBool::new(false));
        cx.notify();
    });
    surface.run_until_parked();
    surface.refresh().expect("render scanned storage center");
    let summary = surface
        .debug_bounds("storage-summary-strip")
        .expect("storage summary strip");
    let modules = surface
        .debug_bounds("storage-modules-list")
        .expect("storage modules list");
    assert!(
        summary.bottom() <= modules.top(),
        "summary strip must sit cleanly above module breakdown: {summary:?} vs {modules:?}"
    );
    assert!(
        surface.debug_bounds("storage-largest-list").is_some(),
        "largest files section must render when files exist"
    );
    for decision in ["storage-confirm-cancel", "storage-confirm-delete"] {
        for selector in ["storage-preview", decision] {
            surface.refresh().expect("render storage settings");
            let bounds = surface
                .debug_bounds(selector)
                .expect("storage control bounds");
            surface.simulate_click(bounds.center(), Default::default());
            surface.run_until_parked();
            surface.refresh().expect("apply dialog visibility");
            surface.run_until_parked();
            if selector == decision {
                assert!(surface.debug_bounds(decision).is_none(), "dialog retired");
            }
        }
        assert!(!view.read_with(&surface, |view, _| view.storage.busy()));
        if decision == "storage-confirm-cancel" {
            assert!(view.read_with(&surface, |view, _| view.storage.report.is_some()));
            assert!(log.exists());
        } else {
            assert_eq!(
                view.read_with(&surface, |view, _| {
                    view.storage
                        .outcome
                        .as_ref()
                        .expect("cleanup result")
                        .released
                }),
                123
            );
            assert!(!log.exists());
        }
    }
    view.update(&mut surface, |view, cx| {
        view.open_storage_folder(inventory.paths.log_dir.clone(), cx)
    });
    surface.run_until_parked();
    let request = endpoint
        .try_receive_command_for_contract_test()
        .expect("folder navigation request");
    assert!(matches!(request.message,
        nxtools_protocol::Message::PlatformCommand(PlatformCommand::OpenShellTarget(command))
        if command.action == nxtools_protocol::ShellOpenAction::OpenInExplorer));
    let stop = Arc::new(AtomicBool::new(false));
    view.update(&mut surface, |view, _| {
        view.storage.work = Some(Work {
            id: Uuid::new_v4(),
            cleaning: true,
            stop: stop.clone(),
        });
    });
    app.update(&mut surface, |app, cx| app.close_window(cx));
    assert!(stop.load(Ordering::Relaxed));
    assert!(app.read_with(&surface, |app, _| app.storage_folder.is_none()));
    fs::remove_dir_all(root).expect("remove isolated storage fixtures");
}
