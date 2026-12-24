//! GPUI regression tests for R6 WorkerArchiveVerifier mapping & R8 auto-exit / batch import & export.
use super::*;
use crate::downloads::archive_handoff::{WorkerArchiveVerifier, map_worker_test_terminal};
use crate::downloads::batch_export::{
    collect_task_source_urls, format_export_urls_payload, write_export_urls_to_path,
};
use crate::downloads::batch_import_view::{
    BatchImportDialogInit, BatchImportDialogView, read_batch_import_text_file,
};
use crate::downloads::new_download_view::{NewDownloadView, NewDownloadViewInit};
use base64::Engine as _;
use gpui_kit::{Modifiers, TestAppContext};
use nxtools_download::{
    DownloadArchiveKind, DownloadArchiveVerifier, DownloadArchiveVerifyOutcome,
    DownloadCompletionAction,
};
use nxtools_protocol::archive_job::{ArchiveJobOutcome, ArchiveJobTerminal};

fn empty_archive_terminal(outcome: ArchiveJobOutcome, code: Option<&str>) -> ArchiveJobTerminal {
    ArchiveJobTerminal {
        outcome,
        code: code.map(str::to_owned),
        files_committed: 0,
        bytes_committed: 0,
        files_verified: 0,
        bytes_verified: 0,
        files_skipped: 0,
        cleanup_complete: true,
        commit_state: None,
        elapsed_ms: 1,
        native_error_code: None,
        journal: Vec::new(),
        journal_summary: None,
        output_shortfall: None,
        result_location: None,
        add_result: None,
        output_published: None,
    }
}

#[test]
fn r6_worker_archive_verifier_maps_outcomes_and_handles_closed_channel() {
    assert_eq!(
        map_worker_test_terminal(empty_archive_terminal(ArchiveJobOutcome::Succeeded, None))
            .expect("succeeded terminal"),
        DownloadArchiveVerifyOutcome::Verified
    );
    assert_eq!(
        map_worker_test_terminal(empty_archive_terminal(
            ArchiveJobOutcome::Failed,
            Some("password_required")
        ))
        .expect("encrypted terminal"),
        DownloadArchiveVerifyOutcome::SkippedEncrypted
    );
    assert_eq!(
        map_worker_test_terminal(empty_archive_terminal(
            ArchiveJobOutcome::Failed,
            Some("disconnected")
        ))
        .expect("disconnected terminal"),
        DownloadArchiveVerifyOutcome::SkippedUnsupported
    );
    assert_eq!(
        map_worker_test_terminal(empty_archive_terminal(ArchiveJobOutcome::Cancelled, None))
            .expect("cancelled terminal"),
        DownloadArchiveVerifyOutcome::SkippedUnsupported
    );
    assert_eq!(
        map_worker_test_terminal(empty_archive_terminal(
            ArchiveJobOutcome::Cancelled,
            Some("cancelled")
        ))
        .expect("cancelled with code terminal"),
        DownloadArchiveVerifyOutcome::SkippedUnsupported
    );
    assert_eq!(
        map_worker_test_terminal(empty_archive_terminal(
            ArchiveJobOutcome::Cancelled,
            Some("password_required")
        ))
        .expect("cancelled encrypted terminal"),
        DownloadArchiveVerifyOutcome::SkippedEncrypted
    );
    assert!(matches!(
        map_worker_test_terminal(empty_archive_terminal(
            ArchiveJobOutcome::Failed,
            Some("corrupt_archive")
        ))
        .expect("corrupt terminal"),
        DownloadArchiveVerifyOutcome::Corrupt { .. }
    ));

    let (tx, rx) = WorkerArchiveVerifier::channel();
    drop(rx);
    let verifier = WorkerArchiveVerifier::new(tx);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let outcome = runtime
        .block_on(verifier.verify_archive(Path::new("nonexistent.7z"), DownloadArchiveKind::SevenZ))
        .expect("closed channel skips cleanly");
    assert_eq!(outcome, DownloadArchiveVerifyOutcome::SkippedUnsupported);
}

#[gpui_kit::test]
fn r8_default_queue_completion_action_arms_and_cancels_auto_exit(cx: &mut TestAppContext) {
    let (application, _engine, _ids, _dir) = detail_request_tests::fixture(cx);
    cx.update(crate::theme::apply_component_theme);

    application.update(cx, |app, cx| {
        assert_eq!(app.default_queue_completion_intention().action, None);
        app.set_default_queue_completion_action(
            Some(DownloadCompletionAction::ExitApplication),
            cx,
        );
        assert_eq!(
            app.default_queue_completion_intention().action,
            Some(DownloadCompletionAction::ExitApplication)
        );
        app.set_default_queue_completion_action(None, cx);
        assert_eq!(app.default_queue_completion_intention().action, None);
    });
}

#[gpui_kit::test]
fn r8_new_download_view_preserves_single_link_and_offers_batch_import_for_multi_links(
    cx: &mut TestAppContext,
) {
    let (application, _engine, _ids, dir) = detail_request_tests::fixture(cx);
    cx.update(crate::theme::apply_component_theme);

    let init = NewDownloadViewInit {
        application: application.clone(),
        default_directory: dir.path().to_path_buf(),
        default_connection_limit: 4,
        default_adaptive_segment_policy: Default::default(),
        categories: Vec::new(),
        initial_source: None,
    };
    let (view, window) = cx.add_window_view(|window, cx| NewDownloadView::new(init, window, cx));
    window.run_until_parked();
    window.refresh().expect("compact new download dialog");

    view.update_in(window, |view, window, cx| {
        view.apply_pasted_clipboard_text(
            "https://example.test/single-archive.zip".into(),
            window,
            cx,
        );
    });
    window.run_until_parked();
    window.refresh().expect("single URL paste");
    assert_eq!(
        view.read_with(window, |view, cx| view.url.read(cx).value().to_string()),
        "https://example.test/single-archive.zip"
    );
    assert!(
        window
            .debug_bounds("download-new-multi-link-alert")
            .is_none(),
        "single URL paste must preserve ordinary single-link prefill without multi-link banner"
    );

    view.update_in(window, |view, window, cx| {
        view.url
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
    });
    let thunder_b64 =
        base64::engine::general_purpose::STANDARD.encode("AAhttps://cdn.example.test/second.7zZZ");
    let multi_payload = format!(
        "https://example.test/first.zip\n备用：thunder://{thunder_b64}\nhttps://example.test/first.zip"
    );
    view.update_in(window, |view, window, cx| {
        view.apply_pasted_clipboard_text(multi_payload, window, cx);
    });
    window.run_until_parked();
    window.refresh().expect("multi-link alert banner");

    let expected_urls = vec![
        "https://example.test/first.zip".to_owned(),
        "https://cdn.example.test/second.7z".to_owned(),
    ];
    assert_eq!(
        view.read_with(window, |view, _| view.multi_link_clipboard_urls.clone()),
        Some(expected_urls.clone())
    );
    assert!(
        window
            .debug_bounds("download-new-multi-link-alert")
            .is_some(),
        "multi-link paste must show Kit Alert::info banner"
    );
    let switch_bounds = window
        .debug_bounds("download-switch-batch-import")
        .expect("batch import transition button");
    window.simulate_click(switch_bounds.center(), Modifiers::default());
    window.run_until_parked();

    let batch_view = application.read_with(window, |app, _| {
        app.batch_import_view
            .clone()
            .and_then(|weak| weak.upgrade())
    });
    let batch_view = batch_view.expect("clicking switch button opens BatchImportDialogView");
    assert_eq!(
        batch_view.read_with(window, |batch, _| {
            batch
                .entries
                .iter()
                .map(|entry| entry.url.clone())
                .collect::<Vec<_>>()
        }),
        expected_urls
    );
}

#[gpui_kit::test]
async fn r8_batch_import_submits_with_batch_and_export_writes_utf8_and_copies_clipboard(
    cx: &mut TestAppContext,
) {
    let (application, engine, initial_ids, dir) = detail_request_tests::fixture(cx);
    cx.update(crate::theme::apply_component_theme);

    let thunder_b64 =
        base64::engine::general_purpose::STANDARD.encode("AAhttps://example.test/item-two.rarZZ");
    let init = BatchImportDialogInit {
        application: application.clone(),
        default_directory: dir.path().to_path_buf(),
        default_connection_limit: 4,
        default_adaptive_segment_policy: Default::default(),
        categories: Vec::new(),
        initial_urls: vec![
            "https://example.test/item-one.zip".into(),
            format!("thunder://{thunder_b64}"),
            "https://example.test/item-three.iso".into(),
        ],
    };
    let (view, window) =
        cx.add_window_view(|window, cx| BatchImportDialogView::new(init, window, cx));
    window.simulate_resize(size(
        px(batch_import_view::BATCH_IMPORT_WINDOW_WIDTH),
        px(batch_import_view::BATCH_IMPORT_WINDOW_HEIGHT),
    ));
    window.run_until_parked();
    window.refresh().expect("batch import dialog rendered");

    let root = window
        .debug_bounds("download-batch-import-root")
        .expect("batch import root bounds");
    let checklist = window
        .debug_bounds("download-batch-import-checklist")
        .expect("batch import checklist bounds");
    let directory = window
        .debug_bounds("download-batch-import-directory")
        .expect("batch import directory bounds");
    let footer = window
        .debug_bounds("download-batch-import-footer")
        .expect("batch import footer bounds");
    assert!(
        window
            .debug_bounds("download-batch-import-count-tag")
            .is_some()
    );
    let queue_btn = window
        .debug_bounds("download-batch-import-queue")
        .expect("batch import queue button");
    let start_btn = window
        .debug_bounds("download-batch-import-start")
        .expect("batch import start button");
    assert!(
        footer.top() >= checklist.bottom()
            && footer.top() >= directory.bottom()
            && footer.bottom() <= root.bottom() + px(0.5),
        "footer must sit cleanly below checklist and directory without overlapping: root={root:?} checklist={checklist:?} directory={directory:?} footer={footer:?}"
    );
    assert!(
        queue_btn.top() >= footer.top()
            && queue_btn.bottom() <= footer.bottom()
            && start_btn.top() >= footer.top()
            && start_btn.bottom() <= footer.bottom(),
        "footer action buttons must stay inside the dedicated bottom footer bar"
    );

    // Deselect the middle URL before submitting to queue.
    view.update(window, |view, cx| {
        assert_eq!(view.entries.len(), 3);
        view.entries[1].selected = false;
        cx.notify();
    });
    view.update_in(window, |view, window, cx| {
        view.submit(DownloadSubmitMode::QueueOnly, window, cx);
    });
    window.run_until_parked();
    window.condition(&view, |view, _| !view.submitting).await;
    view.read_with(window, |view, _| {
        assert_eq!(view.entries.len(), 1);
        assert_eq!(view.entries[0].url, "https://example.test/item-two.rar");
        assert!(!view.entries[0].selected);
    });

    let snapshot = load_download_snapshot(&engine).expect("engine snapshot after batch import");
    let tasks = download_snapshot_tasks(&snapshot).expect("snapshot tasks");
    let new_tasks: Vec<_> = tasks
        .iter()
        .filter(|task| !initial_ids.contains(&task.task.id()))
        .collect();
    assert_eq!(new_tasks.len(), 2, "only checked URLs must be submitted");
    let submitted_urls: Vec<String> = new_tasks
        .iter()
        .map(|task| task.task.request().source_url.clone())
        .collect();
    assert!(submitted_urls.contains(&"https://example.test/item-one.zip".to_owned()));
    assert!(submitted_urls.contains(&"https://example.test/item-three.iso".to_owned()));
    assert!(!submitted_urls.contains(&"https://example.test/item-two.rar".to_owned()));
    assert!(
        new_tasks
            .iter()
            .all(|task| task.task.status() == DownloadStatus::Created)
    );

    // Batch export: clipboard copy + atomic UTF-8 file write/read roundtrip.
    let selected_ids: Vec<_> = new_tasks.iter().map(|task| task.task.id()).collect();
    application.update(window, |app, cx| {
        app.copy_selected_task_urls(&selected_ids, cx);
    });
    window.run_until_parked();
    let expected_urls = application.read_with(window, |app, _| {
        collect_task_source_urls(app.tasks(), &selected_ids)
    });
    let expected_payload = format_export_urls_payload(&expected_urls);
    let clipboard_text = window
        .read(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
        .expect("clipboard text after copy_selected_task_urls");
    assert_eq!(clipboard_text, expected_payload);

    let export_file = dir.path().join("exported-links.txt");
    write_export_urls_to_path(&export_file, &expected_urls).expect("atomic UTF-8 file export");
    let imported_back =
        read_batch_import_text_file(&export_file).expect("read exported UTF-8 text file");
    assert_eq!(imported_back, expected_payload);
}

#[test]
fn link_export_preserves_previous_bytes_and_only_cleans_owned_sibling() {
    use std::io::Write as _;
    let dir = tempfile::tempdir().expect("export fixture directory");
    let target = dir.path().join("links.txt");
    let temporary = dir.path().join(".links.tmp");
    std::fs::write(&target, b"previous").expect("seed previous export");
    let fail = |file: &mut std::fs::File| {
        file.write_all(b"partial")?;
        Err(std::io::Error::other("write failure"))
    };
    assert!(batch_export::publish_links(&target, &temporary, fail).is_err());
    assert!(!temporary.exists());
    assert_eq!(
        std::fs::read(&target).expect("read preserved export"),
        b"previous"
    );
    std::fs::write(&temporary, b"not ours").expect("seed unrelated sibling");
    assert!(batch_export::publish_links(&target, &temporary, fail).is_err());
    assert_eq!(
        std::fs::read(&temporary).expect("read unrelated sibling"),
        b"not ours"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&target)
            .expect("lock previous export");
        assert!(write_export_urls_to_path(&target, &["new".into()]).is_err());
        drop(locked);
        assert_eq!(
            std::fs::read(&target).expect("read previous export after lock"),
            b"previous"
        );
        assert_eq!(
            std::fs::read_dir(dir.path())
                .expect("list export folder")
                .count(),
            2
        );
    }
    write_export_urls_to_path(&target, &["new".into()]).expect("publish new links");
    assert_eq!(std::fs::read(&target).expect("read new export"), b"new");
}

#[gpui_kit::test]
fn imported_links_append_to_draft_and_page_without_losing_checks(cx: &mut TestAppContext) {
    let (application, _, _, dir) = detail_request_tests::fixture(cx);
    cx.update(crate::theme::apply_component_theme);
    let all: Vec<_> = (0..1001)
        .map(|i| format!("https://example.test/{i}.zip"))
        .collect();
    application.update(cx, |app, cx| {
        app.open_batch_import_window(all[..500].to_vec(), cx)
    });
    cx.run_until_parked();
    let view = application.read_with(cx, |app, _| {
        app.batch_import_view
            .as_ref()
            .expect("registered import view")
            .upgrade()
            .expect("live import view")
    });
    view.update(cx, |view, _| {
        assert_eq!(view.selected_urls(), all[..500]);
        view.entries[0].selected = false;
    });
    application.update(cx, |app, cx| {
        app.open_batch_import_window(all[499..501].to_vec(), cx)
    });
    cx.run_until_parked();
    let file = dir.path().join("pending.txt");
    std::fs::write(&file, all[500..].join("\n")).expect("write remaining links");
    let text = read_batch_import_text_file(&file).expect("read remaining links");
    let handle = application.read_with(cx, |app, _| {
        app.batch_import_window.expect("batch import window")
    });
    handle
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                assert_eq!(view.entries.len(), 501);
                assert_eq!(view.selected_urls(), all[1..500]);
                view.apply_imported_text(text, window, cx);
                assert_eq!(view.entries.len(), 1001);
                assert_eq!(view.selected_urls(), all[1..500]);
                view.page = 1;
                assert_eq!(view.selected_urls(), all[500..1000]);
                view.page = 2;
                assert_eq!(view.selected_urls(), all[1000..]);
            })
        })
        .expect("update import draft");
}

#[gpui_kit::test]
async fn batch_rejection_retains_only_unfinished_work_and_retry_does_not_replay_success(
    cx: &mut TestAppContext,
) {
    let (application, engine, initial, dir) = detail_request_tests::fixture(cx);
    cx.update(crate::theme::apply_component_theme);
    let urls = ["good", "bad", "unchecked"].map(|name| format!("https://example.test/{name}.zip"));
    let init = BatchImportDialogInit {
        application,
        default_directory: dir.path().to_owned(),
        default_connection_limit: 4,
        default_adaptive_segment_policy: Default::default(),
        categories: Vec::new(),
        initial_urls: urls.to_vec(),
    };
    let (view, window) =
        cx.add_window_view(|window, cx| BatchImportDialogView::new(init, window, cx));
    window.simulate_resize(size(px(560.0), px(460.0)));
    view.update_in(window, |view, window, cx| {
        // Force one request through the real engine's unsupported-scheme rejection.
        view.entries[1].url = "ftp://example.test/bad.zip".into();
        view.entries[2].selected = false;
        view.submit(DownloadSubmitMode::QueueOnly, window, cx);
    });
    window.condition(&view, |view, _| !view.submitting).await;
    window.run_until_parked();
    window.refresh().expect("partial import");
    let copy = window
        .debug_bounds("download-batch-copy-failed")
        .expect("copy failures control");
    let retry = window
        .debug_bounds("download-batch-retry-failed")
        .expect("retry failures control");
    let root = window
        .debug_bounds("download-batch-import-root")
        .expect("import dialog bounds");
    assert!(copy.left() >= root.left() && retry.right() <= root.right());
    window.simulate_click(copy.center(), Modifiers::default());
    window.run_until_parked();
    let copied = window.read(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("ftp://example.test/bad.zip"));
    view.update_in(window, |view, window, cx| {
        assert_eq!(view.entries.len(), 2);
        assert!(view.entries[0].failure.is_some());
        assert!(!view.entries[1].selected);
        assert!(!view.raw_input.read(cx).value().contains(urls[0].as_str()));
        view.entries[0].url = urls[1].clone();
        view.entries[1].selected = true;
        view.apply_imported_text(urls[0].clone(), window, cx);
        assert_eq!(
            view.entries.len(),
            2,
            "accepted links stay out of the remaining draft"
        );
    });
    window.run_until_parked();
    window.refresh().expect("retry after draft edit");
    let retry = window
        .debug_bounds("download-batch-retry-failed")
        .expect("retry after rejection");
    window.simulate_click(retry.center(), Modifiers::default());
    window.run_until_parked();
    window.condition(&view, |view, _| !view.submitting).await;
    view.read_with(window, |view, _| {
        assert_eq!(view.entries.len(), 1);
        assert_eq!(view.entries[0].url, urls[2]);
        assert!(view.entries[0].selected);
    });
    let tasks = download_snapshot_tasks(&load_download_snapshot(&engine).expect("engine snapshot"))
        .expect("project accepted tasks");
    assert_eq!(tasks.len(), initial.len() + 2);
    for url in &urls[..2] {
        assert_eq!(
            tasks
                .iter()
                .filter(|t| t.task.request().source_url == *url)
                .count(),
            1
        );
    }
}

#[gpui_kit::test]
async fn batch_stop_and_close_do_not_wait_for_storage_or_mutate_replacement(
    cx: &mut TestAppContext,
) {
    let (application, engine, initial, _dir) = detail_request_tests::fixture(cx);
    cx.update(crate::theme::apply_component_theme);
    let urls = (0..5)
        .map(|i| format!("https://example.test/{i}.zip"))
        .collect();
    application.update(cx, |app, cx| app.open_batch_import_window(urls, cx));
    cx.run_until_parked();
    let (old, handle) = application.read_with(cx, |app, _| {
        (
            app.batch_import_view
                .as_ref()
                .expect("original import view")
                .upgrade()
                .expect("live original import view"),
            app.batch_import_window.expect("original import window"),
        )
    });
    let held = detail_request_tests::HeldStore::new(engine.clone());
    handle
        .update(cx, |_, window, cx| {
            old.update(cx, |view, cx| {
                view.submit(DownloadSubmitMode::QueueOnly, window, cx);
            })
        })
        .expect("submit original batch");
    cx.run_until_parked();
    handle
        .update(cx, |_, window, cx| {
            old.update(cx, |view, cx| {
                assert!(view.submitting);
                view.stop(cx);
                window.remove_window();
            })
        })
        .expect("close original batch");
    let replacement = "https://example.test/new.zip";
    application.update(cx, |app, cx| {
        app.open_batch_import_window(vec![replacement.into()], cx)
    });
    held.release();
    cx.condition(&application, |app, _| app.active_batch_import.is_none())
        .await;
    application.read_with(cx, |app, cx| {
        let current = app
            .batch_import_view
            .as_ref()
            .expect("replacement view")
            .upgrade()
            .expect("live replacement view");
        assert_eq!(current.read(cx).selected_urls(), [replacement]);
        assert!(!current.read(cx).submitting);
    });
    let tasks = download_snapshot_tasks(&load_download_snapshot(&engine).expect("engine snapshot"))
        .expect("project stopped batch");
    assert!(tasks.len() <= initial.len() + 1);
}
