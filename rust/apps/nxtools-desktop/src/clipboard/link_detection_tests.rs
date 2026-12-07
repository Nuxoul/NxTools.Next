use super::*;
use crate::archive::ordinary_material_test_support as material_support;
use crate::clipboard_worker::ClipboardCaptureWorkerHandle;
use crate::ui::material::{UiMaterialCapabilities, runtime as material_runtime};
use gpui_kit::TestAppContext;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
fn capture(text: Option<&str>) -> ClipboardCapture {
    ClipboardCapture {
        text: text.map(str::to_owned),
        image: None,
        paths: Vec::new(),
        native_formats: Vec::new(),
        source_icon_staging_path: None,
        source: ForegroundContext {
            window_handle: 0,
            focus_window_handle: 0,
            process_id: 1,
            process_name: "fixture.exe".into(),
            window_title: "fixture".into(),
        },
        captured_at_unix_ms: nxtools_ipc::unix_time_ms(),
    }
}

fn fixture(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    Entity<ClipboardApplication>,
    ClipboardCaptureWorkerHandle,
    nxtools_ipc::PlatformServerEndpoint,
) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().expect("link detection fixture");
    let worker = ClipboardCaptureWorkerHandle::spawn(
        directory.path().join("history.db"),
        directory.path().join("images"),
        nxtools_clipboard::ClipboardRetentionPolicy {
            max_items: 100,
            retention_days: 30,
        },
        1_000,
    )
    .expect("link detection history worker");
    let (platform, endpoint) = nxtools_ipc::platform_bridge(64);
    endpoint.set_connected_for_contract_test(true);
    let notifications = cx.update(|cx| cx.new(|_| NotificationCenter::default()));
    let config = AppConfig::default();
    let path = directory.path().join("config.json");
    config
        .save_to(&path)
        .expect("link detection fixture config");
    let owner = cx.update(|cx| {
        cx.new(|cx| {
            ClipboardApplication::new(
                worker.clone(),
                Rc::new(platform),
                config,
                path,
                notifications,
                cx,
            )
        })
    });
    (directory, owner, worker, endpoint)
}

fn drain_detection(
    cx: &mut TestAppContext,
    owner: &Entity<ClipboardApplication>,
    endpoint: &nxtools_ipc::PlatformServerEndpoint,
) {
    ClipboardApplication::drain_link_detection_fixture(cx, owner, endpoint);
}

impl ClipboardApplication {
    /// Drive the connected TestWindow through the original material and passive-show barriers.
    pub(crate) fn drain_link_detection_fixture(
        cx: &mut TestAppContext,
        owner: &Entity<Self>,
        endpoint: &nxtools_ipc::PlatformServerEndpoint,
    ) {
        cx.update(|cx| {
            if cx
                .try_global::<UiMaterialCapabilities>()
                .and_then(|state| state.snapshot())
                .is_none()
            {
                material_support::facts(uuid::Uuid::new_v4(), 1, cx);
            }
        });
        Self::wait_for_link_detection(cx, owner);
        loop {
            cx.run_until_parked();
            let Ok(envelope) = endpoint.try_receive_command_for_contract_test() else {
                break;
            };
            let show = matches!(
                &envelope.message,
                nxtools_protocol::Message::PlatformCommand(PlatformCommand::SetWindowVisibility(
                    SetWindowVisibilityCommand { visible: true, .. }
                ))
            );
            let data = match envelope.message {
                nxtools_protocol::Message::PlatformCommand(
                    PlatformCommand::ApplyWindowMaterial(command),
                ) => {
                    assert_eq!(
                        command.window_handle,
                        owner.read_with(cx, |owner, _| owner.link_panel.native_window_handle)
                    );
                    cx.update(|cx| material_support::accept(endpoint, envelope.id, command, cx));
                    continue;
                }
                nxtools_protocol::Message::PlatformCommand(PlatformCommand::QueryCursorMonitor) => {
                    owner.update(cx, |owner, cx| {
                        if owner
                            .link_panel
                            .window
                            .is_none_or(|window| !cx.windows().contains(&window))
                        {
                            static NEXT_HWND: AtomicI64 = AtomicI64::new(-9002);
                            owner.link_panel.test_native_window_handle =
                                Some(NEXT_HWND.fetch_sub(1, Ordering::SeqCst));
                        }
                    });
                    Some(
                        serde_json::to_string(&nxtools_protocol::CursorMonitorSnapshot {
                            display_id: 1,
                            work_left: 0,
                            work_top: 0,
                            work_width: 1920,
                            work_height: 1040,
                            dpi: 96,
                        })
                        .expect("monitor wire"),
                    )
                }
                nxtools_protocol::Message::PlatformCommand(PlatformCommand::OpenShellTarget(_)) => {
                    panic!("captures must not auto-open targets");
                }
                _ => None,
            };
            let window = owner.update(cx, |owner, cx| {
                if show {
                    let window = owner.link_panel.window.expect("material-qualified panel");
                    assert_eq!(
                        material_runtime::receipt(window, cx)
                            .expect("current material before original show")
                            .window_handle,
                        owner.link_panel.native_window_handle
                    );
                }
                owner.handle_platform_notification(
                    PlatformNotification::CommandResult {
                        correlation_id: envelope.id,
                        result: nxtools_protocol::PlatformCommandResult {
                            success: true,
                            error: None,
                            data,
                            native_error_code: None,
                        },
                    },
                    cx,
                );
                if let Some(window) = owner.link_panel.window {
                    material_runtime::set_test_window_handle(
                        window,
                        owner.link_panel.native_window_handle,
                        cx,
                    );
                }
                owner.link_panel.window
            });
            if show {
                cx.update(|cx| {
                    window
                        .expect("shown panel")
                        .update(cx, |_, window, cx| {
                            window.draw(cx).clear(cx);
                            window.simulate_next_frame(cx);
                        })
                        .expect("submit original staged frame");
                });
            }
        }
        assert!(owner.read_with(cx, |owner, _| owner.pending_link_placement.is_none()));
    }
}

struct HeldProbe {
    entered: mpsc::Receiver<String>,
    release: Option<mpsc::Sender<()>>,
    timed_out: Arc<AtomicBool>,
}

impl HeldProbe {
    fn release(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
    }

    fn next(&self) -> String {
        self.entered
            .recv_timeout(Duration::from_secs(3))
            .expect("probe entered")
    }
}

impl Drop for HeldProbe {
    fn drop(&mut self) {
        self.release();
    }
}

fn hold_first_probe(cx: &mut TestAppContext, owner: &Entity<ClipboardApplication>) -> HeldProbe {
    let (entered, observed) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let blocked = Mutex::new(blocked);
    let first = AtomicBool::new(true);
    let timed_out = Arc::new(AtomicBool::new(false));
    let probe_timed_out = timed_out.clone();
    cx.update(|cx| {
        owner.update(cx, |owner, _| {
            owner.link_detection.resolver = Some(Arc::new(move |text| {
                entered.send(text.to_owned()).expect("record probe input");
                if first.swap(false, Ordering::SeqCst)
                    && blocked
                        .lock()
                        .expect("probe gate")
                        .recv_timeout(Duration::from_secs(3))
                        .is_err()
                {
                    probe_timed_out.store(true, Ordering::SeqCst);
                }
                detect_links(text)
            }));
        });
    });
    HeldProbe {
        entered: observed,
        release: Some(release),
        timed_out,
    }
}

fn visible_targets(cx: &mut TestAppContext, owner: &Entity<ClipboardApplication>) -> Vec<String> {
    let window = cx.read(|cx| owner.read(cx).link_panel.window);
    let Some(window) = window else {
        return Vec::new();
    };
    cx.update(|cx| {
        window
            .update(cx, |root, _, cx| {
                let root = root.downcast::<Root>().expect("link Root");
                let view = root
                    .read(cx)
                    .view()
                    .clone()
                    .downcast::<crate::tools::link_panel::LinkPanelView>()
                    .expect("link view");
                view.read(cx)
                    .links
                    .iter()
                    .map(|link| link.copy_value.clone())
                    .collect()
            })
            .expect("read link panel")
    })
}

#[gpui_kit::test]
fn link_detection_runs_filesystem_work_off_gpui(cx: &mut TestAppContext) {
    let (_directory, owner, worker, endpoint) = fixture(cx);
    let ui_thread = std::thread::current().id();
    let (probed, observed) = mpsc::channel();
    cx.update(|cx| {
        owner.update(cx, |owner, cx| {
            owner.link_detection.resolver = Some(Arc::new(move |_| {
                probed
                    .send(std::thread::current().id())
                    .expect("report probe thread");
                Vec::new()
            }));
            owner.handle_link_detector_capture(r"\\fixture\share\item.txt", cx);
        });
    });
    let probe_thread = observed.recv_timeout(Duration::from_secs(3));
    drain_detection(cx, &owner, &endpoint);
    worker
        .shutdown()
        .expect("stop link detection fixture worker");
    assert_ne!(probe_thread.expect("probe was executed"), ui_thread);
}

#[gpui_kit::test]
fn link_detection_keeps_one_worker_and_only_the_latest_waiting_capture(cx: &mut TestAppContext) {
    let (_directory, owner, worker, endpoint) = fixture(cx);
    let mut probe = hold_first_probe(cx, &owner);
    cx.update(|cx| {
        owner.update(cx, |owner, cx| {
            owner.handle_link_detector_capture("https://example.com/first", cx);
        })
    });
    assert_eq!(probe.next(), "https://example.com/first");
    cx.update(|cx| {
        owner.update(cx, |owner, cx| {
            owner.handle_link_detector_capture("https://example.com/middle", cx);
            owner.handle_link_detector_capture("https://example.com/latest", cx);
            assert!(owner.link_detection.active.is_some());
            assert_eq!(
                owner
                    .link_detection
                    .queued
                    .as_ref()
                    .expect("latest queued")
                    .text,
                "https://example.com/latest"
            );
        })
    });
    assert!(
        probe.entered.try_recv().is_err(),
        "no replacement worker while probe is blocked"
    );
    assert!(
        !probe.timed_out.load(Ordering::SeqCst),
        "GPUI remained responsive during blocked work"
    );
    probe.release();
    drain_detection(cx, &owner, &endpoint);
    assert_eq!(probe.next(), "https://example.com/latest");
    assert!(probe.entered.try_recv().is_err());
    assert_eq!(
        visible_targets(cx, &owner),
        vec!["https://example.com/latest"]
    );
    worker.shutdown().expect("stop fixture worker");
}

#[gpui_kit::test]
fn link_detection_new_empty_capture_retires_pending_and_active_results(cx: &mut TestAppContext) {
    let (_directory, owner, worker, endpoint) = fixture(cx);
    let mut probe = hold_first_probe(cx, &owner);
    cx.update(|cx| {
        owner.update(cx, |owner, cx| {
            owner.handle_link_detector_capture("https://example.com/first", cx);
        })
    });
    probe.next();
    cx.update(|cx| {
        owner.update(cx, |owner, cx| {
            owner.handle_link_detector_capture("https://example.com/queued", cx);
            owner.handle_platform_event(PlatformEvent::ClipboardCaptured(capture(None)), cx);
            assert!(owner.link_detection.queued.is_none());
        })
    });
    probe.release();
    drain_detection(cx, &owner, &endpoint);
    assert!(probe.entered.try_recv().is_err());
    assert!(visible_targets(cx, &owner).is_empty());
    assert!(!probe.timed_out.load(Ordering::SeqCst));
    worker.shutdown().expect("stop fixture worker");
}

#[gpui_kit::test]
fn link_detection_disable_pause_rules_and_disconnect_retire_inflight_results(
    cx: &mut TestAppContext,
) {
    for change in 0..4 {
        let (_directory, owner, worker, endpoint) = fixture(cx);
        let mut probe = hold_first_probe(cx, &owner);
        cx.update(|cx| {
            owner.update(cx, |owner, cx| {
                owner.handle_link_detector_capture("https://example.com/first", cx);
            })
        });
        probe.next();
        cx.update(|cx| {
            owner.update(cx, |owner, cx| {
                let old = owner.link_detection.active.expect("running detection");
                owner.handle_link_detector_capture("https://example.com/queued", cx);
                match change {
                    0 => {
                        owner.set_link_detector_enabled(false, cx);
                        owner.set_link_detector_enabled(true, cx);
                    }
                    1 => owner.set_capture_pause(true, false, cx),
                    2 => owner.apply_live_blacklist(
                        ProcessBlacklistSettings::default(),
                        uuid::Uuid::new_v4(),
                        cx,
                    ),
                    _ => owner.disconnect_capture_pause(cx),
                }
                assert!(owner.link_detection.queued.is_none());
                assert!(!owner.link_detection_is_current(old));
            })
        });
        probe.release();
        drain_detection(cx, &owner, &endpoint);
        assert!(probe.entered.try_recv().is_err());
        assert!(visible_targets(cx, &owner).is_empty());
        assert!(!probe.timed_out.load(Ordering::SeqCst));
        worker.shutdown().expect("stop fixture worker");
    }
}

#[gpui_kit::test]
fn link_detection_duplicate_delivery_preserves_the_current_request(cx: &mut TestAppContext) {
    let (_directory, owner, worker, endpoint) = fixture(cx);
    let mut probe = hold_first_probe(cx, &owner);
    let text = "https://example.com/duplicated";
    cx.update(|cx| {
        owner.update(cx, |owner, cx| {
            owner.handle_platform_event(PlatformEvent::ClipboardCaptured(capture(Some(text))), cx);
        })
    });
    assert_eq!(probe.next(), text);
    cx.update(|cx| {
        owner.update(cx, |owner, cx| {
            let generation = owner.link_detection.generation;
            owner.handle_platform_event(PlatformEvent::ClipboardCaptured(capture(Some(text))), cx);
            assert_eq!(owner.link_detection.generation, generation);
            assert!(owner.link_detection.queued.is_none());
        })
    });
    probe.release();
    drain_detection(cx, &owner, &endpoint);
    assert!(probe.entered.try_recv().is_err());
    assert_eq!(visible_targets(cx, &owner), vec![text]);
    assert!(!probe.timed_out.load(Ordering::SeqCst));
    worker.shutdown().expect("stop duplicate fixture worker");
}

#[gpui_kit::test]
fn link_detection_reuses_single_worker_thread_across_consecutive_captures(
    cx: &mut TestAppContext,
) {
    let (_directory, owner, worker, endpoint) = fixture(cx);
    let ui_thread = std::thread::current().id();
    let (probed, observed) = mpsc::channel();
    cx.update(|cx| {
        owner.update(cx, |owner, _| {
            owner.link_detection.resolver = Some(Arc::new(move |text| {
                probed
                    .send((std::thread::current().id(), text.to_owned()))
                    .expect("report probe thread");
                Vec::new()
            }));
        });
    });

    for label in ["first", "second", "third"] {
        cx.update(|cx| {
            owner.update(cx, |owner, cx| {
                owner.handle_link_detector_capture(label, cx);
            });
        });
        drain_detection(cx, &owner, &endpoint);
    }

    let mut thread_ids = Vec::new();
    let mut inputs = Vec::new();
    for _ in 0..3 {
        let (tid, input) = observed
            .recv_timeout(Duration::from_secs(3))
            .expect("worker observed capture");
        assert_ne!(tid, ui_thread, "detection must stay off the GPUI thread");
        thread_ids.push(tid);
        inputs.push(input);
    }
    assert_eq!(inputs, vec!["first", "second", "third"]);
    assert!(
        thread_ids.windows(2).all(|pair| pair[0] == pair[1]),
        "consecutive link detections must reuse the same worker thread: {thread_ids:?}"
    );
    worker.shutdown().expect("stop reuse fixture worker");
}

#[gpui_kit::test]
fn link_detection_slow_unc_timeout_does_not_starve_subsequent_url_capture(
    cx: &mut TestAppContext,
) {
    let (_directory, owner, worker, endpoint) = fixture(cx);
    cx.update(|cx| {
        owner.update(cx, |owner, _| {
            owner.link_detection.resolver = Some(Arc::new(|text| {
                crate::tools::link_detector::detect_links_with_unc_probe_budget(
                    text,
                    Duration::from_millis(50),
                    |path| {
                        if path.starts_with(r"\\offline-unc") {
                            std::thread::sleep(Duration::from_millis(500));
                        }
                        None
                    },
                )
            }));
        });
    });

    let started = Instant::now();
    cx.update(|cx| {
        owner.update(cx, |owner, cx| {
            owner.handle_link_detector_capture(r"\\offline-unc\share\file.txt", cx);
            owner.handle_link_detector_capture("https://example.com/after-unc", cx);
        });
    });
    drain_detection(cx, &owner, &endpoint);
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(400),
        "bounded UNC timeout must let subsequent URL complete promptly (took {elapsed:?})"
    );
    assert_eq!(
        visible_targets(cx, &owner),
        vec!["https://example.com/after-unc"]
    );
    worker.shutdown().expect("stop unc fixture worker");
}
