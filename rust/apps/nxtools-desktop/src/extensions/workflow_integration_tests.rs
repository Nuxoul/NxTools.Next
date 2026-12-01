//! GPUI/application regressions through the real service, Clipboard worker, and UI host.

use super::{
    ExtensionApplication, manual_actions,
    manual_runs::ManualState,
    register_global,
    service::ExtensionService,
    ui_host::{ExtensionServiceGlobal, start_ui_host},
    workflow_trials::{TrialEvent, TrialHandle},
};
use crate::{
    clipboard::ClipboardApplication,
    clipboard_worker::{
        ClipboardCaptureWorkerHandle, ClipboardCommitCausality, ClipboardCommitChange,
    },
    notifications::{NotificationCenter, NotificationLevel as UiLevel},
};
use gpui_kit::{AppContext, Entity, TestAppContext, WeakEntity};
use nxtools_core::AppConfig;
use nxtools_download::DownloadEngine;
use nxtools_extensions::{
    ImportPreview, InputKind, InputSelection, InstalledPackage, PackageRegistry,
    workflow::{
        NotificationLevel, StepState, TextBinding, WorkflowAction, WorkflowDefinition,
        WorkflowEffectErrorCode, WorkflowErrorCode, WorkflowReceipt, WorkflowRunResult,
        WorkflowRunStatus, WorkflowStep,
    },
};
use nxtools_ipc::{PlatformNotification, PlatformServerEndpoint, platform_bridge, unix_time_ms};
use nxtools_protocol::{
    ClipboardCapture, Envelope, ForegroundContext, Message, PlatformCommand, PlatformCommandResult,
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    future::Future,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};
use uuid::Uuid;

const PACKAGE: &str = "fixture.workflow";
const HANDLER: &str = "run";
const WAIT: Duration = Duration::from_secs(6);
const SOURCE: &str = "  source 雪  ";
const DERIVED: &str = "derived 雪";

struct Fixture {
    extensions: Entity<ExtensionApplication>,
    clipboard: Entity<ClipboardApplication>,
    notices: Entity<NotificationCenter>,
    service: ExtensionService,
    endpoint: PlatformServerEndpoint,
    worker: ClipboardCaptureWorkerHandle,
    config_path: PathBuf,
    _engine: DownloadEngine,
    _root: tempfile::TempDir,
}

impl Fixture {
    fn new(cx: &mut TestAppContext, registry: PackageRegistry) -> Self {
        let root = tempfile::tempdir().expect("owned workflow root");
        let config_path = root.path().join("config.json");
        let config = AppConfig {
            extensions: registry.clone(),
            ..AppConfig::default()
        };
        config.save_to(&config_path).expect("owned workflow config");
        let engine = DownloadEngine::open(root.path().join("downloads.db")).expect("owned engine");
        let worker = ClipboardCaptureWorkerHandle::spawn(
            root.path().join("clipboard.db"),
            root.path().join("assets"),
            nxtools_clipboard::ClipboardRetentionPolicy {
                max_items: 1000,
                retention_days: 30,
            },
            unix_time_ms(),
        )
        .expect("real Clipboard worker");
        let (service, receiver) =
            ExtensionService::new(&engine, registry, Some(worker.clone()), true)
                .expect("production extension composition");
        let (platform, endpoint) = platform_bridge(8);
        endpoint.set_connected_for_contract_test(true);
        let platform = Rc::new(platform);
        cx.executor().allow_parking();
        let notices = cx.new(|_| NotificationCenter::default());
        let clipboard = cx.new(|cx| {
            ClipboardApplication::new(
                worker.clone(),
                platform.clone(),
                config.clone(),
                config_path.clone(),
                notices.clone(),
                cx,
            )
        });
        let extensions = cx.new(|_| {
            ExtensionApplication::new(
                config,
                config_path.clone(),
                Some(platform),
                WeakEntity::new_invalid(),
            )
        });
        cx.update(|cx| {
            cx.set_global(ExtensionServiceGlobal(service.clone()));
            register_global(&extensions, cx);
            start_ui_host(receiver.expect("production UI-host receiver"), cx);
        });
        extensions.update(cx, |app, cx| {
            app.bind_ui(clipboard.downgrade(), notices.clone(), cx)
        });
        Self {
            extensions,
            clipboard,
            notices,
            service,
            endpoint,
            worker,
            config_path,
            _engine: engine,
            _root: root,
        }
    }

    fn io<T>(&self, future: impl Future<Output = T>) -> T {
        self.service.executor().block_on(async {
            tokio::time::timeout(WAIT, future)
                .await
                .expect("owned Clipboard request completed")
        })
    }

    fn source(&self) -> i64 {
        self.io(self.worker.capture_committed_async(
            ClipboardCapture {
                text: Some(SOURCE.into()),
                paths: Vec::new(),
                image: None,
                native_formats: Vec::new(),
                source_icon_staging_path: None,
                source: ForegroundContext {
                    window_handle: 0,
                    focus_window_handle: 0,
                    process_id: 0,
                    process_name: String::new(),
                    window_title: String::new(),
                },
                captured_at_unix_ms: unix_time_ms(),
            },
            ClipboardCommitCausality::capture(),
        ))
        .expect("persist original")
        .expect("original item")
        .item_id
    }

    fn start_saved(&self, cx: &mut TestAppContext, context: Value) -> Result<Uuid, &'static str> {
        self.extensions.update(cx, |app, cx| {
            app.start_manual(PACKAGE.into(), HANDLER.into(), "clipboard", context, cx)
        })
    }

    fn start_trial(
        &self,
        cx: &mut TestAppContext,
        definition: WorkflowDefinition,
        input: &str,
        source: i64,
        base: Option<InstalledPackage>,
    ) -> TrialHandle {
        self.extensions.update(cx, |app, cx| {
            app.start_workflow_trial(definition, input.into(), Some(source), 7, base, cx)
                .expect("explicit trial accepted")
        })
    }

    fn copy_request(&self, cx: &mut TestAppContext, text: &str) -> Envelope {
        let command = wait_for(cx, "native copy command", |_| {
            self.endpoint.try_receive_command_for_contract_test().ok()
        });
        assert!(
            matches!(&command.message,
            Message::PlatformCommand(PlatformCommand::PasteText(copy))
                if copy.text == text && !copy.paste_after_write && copy.target_window_handle == 0),
            "Copy must write the bound text without injecting paste"
        );
        command
    }

    fn ack(&self, cx: &mut TestAppContext, id: Uuid, success: bool) {
        self.clipboard.update(cx, |app, cx| {
            app.handle_platform_notification(
                PlatformNotification::CommandResult {
                    correlation_id: id,
                    result: PlatformCommandResult {
                        success,
                        error: (!success).then(|| "fixture native failure".into()),
                        native_error_code: (!success).then_some(5),
                        data: None,
                    },
                },
                cx,
            )
        });
    }

    fn shutdown(self) {
        self.service
            .shutdown_and_wait()
            .expect("sole extension service shut down");
        self.worker
            .shutdown()
            .expect("sole Clipboard worker shut down");
    }
}

fn wait_for<T>(
    cx: &mut TestAppContext,
    boundary: &str,
    mut check: impl FnMut(&mut TestAppContext) -> Option<T>,
) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        cx.run_until_parked();
        if let Some(value) = check(cx) {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {boundary}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn trial_result(cx: &mut TestAppContext, trial: &TrialHandle) -> WorkflowRunResult {
    wait_for(cx, "real trial terminal", |_| {
        loop {
            match trial.events.try_recv() {
                Ok(TrialEvent::Finished(result)) => return Some(*result),
                Ok(TrialEvent::Step(_)) => {}
                Err(async_channel::TryRecvError::Empty) => return None,
                Err(async_channel::TryRecvError::Closed) => {
                    panic!("trial closed without a terminal")
                }
            }
        }
    })
}

fn wait_for_step(cx: &mut TestAppContext, trial: &TrialHandle, id: Uuid, state: StepState) {
    wait_for(cx, "workflow step transition", |_| {
        loop {
            match trial.events.try_recv() {
                Ok(TrialEvent::Step(step)) if step.step_id == id && step.state == state => {
                    return Some(());
                }
                Ok(TrialEvent::Step(_)) => {}
                Ok(TrialEvent::Finished(result)) => {
                    panic!("trial finished before {state:?}: {result:?}")
                }
                Err(async_channel::TryRecvError::Empty) => return None,
                Err(async_channel::TryRecvError::Closed) => panic!("trial closed before {state:?}"),
            }
        }
    });
}

fn step(id: u128, action: WorkflowAction) -> WorkflowStep {
    WorkflowStep {
        id: Uuid::from_u128(id),
        name: format!("Step {id}"),
        comment: String::new(),
        enabled: true,
        post_delay_ms: 0,
        failure_policy: Default::default(),
        action,
        outputs: Vec::new(),
    }
}

fn definition(steps: Vec<WorkflowStep>) -> WorkflowDefinition {
    WorkflowDefinition {
        steps,
        ..WorkflowDefinition::default()
    }
}

fn literal(value: &str) -> TextBinding {
    TextBinding::Literal {
        value: value.into(),
    }
}

fn saved_registry(definition: &WorkflowDefinition) -> PackageRegistry {
    // Accepts remains independent of the finite Clipboard snapshot kind.
    let bytes = serde_json::to_vec(
        &json!({"schema_version":1,"id":PACKAGE,"name":"Workflow fixture","version":"1",
        "handlers":[{"id":HANDLER,"title":"Run workflow","feature":"clipboard","entry":"action",
            "action":{"type":"workflow","definition":definition}}]}),
    )
    .expect("serialize fixture manifest");
    let mut registry = PackageRegistry::default();
    registry
        .install(
            ImportPreview::from_json(&bytes).expect("no-runtime workflow manifest"),
            "owned fixture".into(),
            false,
        )
        .expect("install fixture into isolated registry");
    assert!(!registry.packages[0].enabled);
    registry
        .set_enabled(PACKAGE, true, &[])
        .expect("explicit enable without script trust");
    assert!(registry.packages[0].trust.is_none());
    assert!(registry.packages[0].manifest.runtime.is_none());
    registry
}

fn notice(level: NotificationLevel, title: &str) -> WorkflowAction {
    WorkflowAction::Notify {
        level,
        title: title.into(),
        message: literal("Workflow notice 雪"),
    }
}

#[gpui_kit::test]
fn saved_workflow_uses_selected_text_and_waits_for_matching_copy_ack(cx: &mut TestAppContext) {
    let levels = [
        (NotificationLevel::Info, UiLevel::Info, "Workflow info"),
        (
            NotificationLevel::Success,
            UiLevel::Success,
            "Workflow success",
        ),
        (NotificationLevel::Error, UiLevel::Error, "Workflow error"),
    ];
    let mut steps = vec![
        step(
            1,
            WorkflowAction::Trim {
                text: TextBinding::Input,
            },
        ),
        step(
            2,
            WorkflowAction::Copy {
                text: TextBinding::Step {
                    step_id: Uuid::from_u128(1),
                },
            },
        ),
    ];
    steps.extend(
        levels
            .into_iter()
            .enumerate()
            .map(|(i, (level, _, title))| step(3 + i as u128, notice(level, title))),
    );
    let fixture = Fixture::new(cx, saved_registry(&definition(steps)));
    let observed = Rc::new(RefCell::new(Vec::new()));
    let observed_notices = observed.clone();
    let _observation = cx.update(|cx| {
        cx.observe(&fixture.notices, move |center, cx| {
            for item in center.read(cx).items() {
                if item.title.starts_with("Workflow ")
                    && !observed_notices
                        .borrow()
                        .iter()
                        .any(|(title, _, _)| title == &item.title)
                {
                    observed_notices.borrow_mut().push((
                        item.title.clone(),
                        item.level,
                        item.message.clone(),
                    ));
                }
            }
        })
    });
    let source = fixture.source();
    let text_selection = Some(InputSelection {
        kind: InputKind::Text,
        count: 1,
        bytes: SOURCE.len(),
    });
    let visible = cx.read(|cx| manual_actions::available_for("clipboard", text_selection, cx));
    assert_eq!(visible.len(), 1);
    assert_eq!(
        (&*visible[0].package_id, &*visible[0].handler_id),
        (PACKAGE, HANDLER)
    );
    for kind in [InputKind::Image, InputKind::Files] {
        assert_eq!(
            cx.read(|cx| manual_actions::available_for(
                "clipboard",
                Some(InputSelection {
                    kind,
                    count: 1,
                    bytes: 0
                }),
                cx
            ))
            .len(),
            1
        );
    }
    assert!(
        fixture
            .start_saved(
                cx,
                json!({"selection":{"kind":"files","item_id":0,"paths":["C:\\fixture.txt"]}})
            )
            .is_err()
    );
    let item = fixture
        .io(fixture.worker.extension_get_async(source))
        .expect("active source");
    let context = manual_actions::clipboard_context(&item).expect("production Clipboard context");
    let run_id = fixture
        .start_saved(cx, context.clone())
        .expect("saved workflow admitted");
    let command = fixture.copy_request(cx, "source 雪");
    fixture.ack(cx, Uuid::new_v4(), false);
    cx.run_until_parked();
    assert!(cx.read(|cx| {
        fixture
            .extensions
            .read(cx)
            .manual_run(run_id)
            .expect("manual record")
            .state
            .pending()
    }));
    assert!(cx.read(|cx| {
        fixture
            .notices
            .read(cx)
            .items()
            .iter()
            .all(|item| !item.title.starts_with("Workflow "))
    }));
    fixture.ack(cx, command.id, true);
    let terminal = wait_for(cx, "saved run terminal", |cx| {
        cx.read(|cx| {
            fixture
                .extensions
                .read(cx)
                .manual_run(run_id)
                .filter(|run| !run.state.pending())
        })
    });
    assert_eq!(terminal.state, ManualState::Succeeded);
    for (_, level, title) in levels {
        let observed = observed.borrow();
        let notices: Vec<_> = observed
            .iter()
            .filter(|(seen_title, _, _)| seen_title.as_ref() == title)
            .collect();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].1, level);
        assert_eq!(notices[0].2.as_ref(), "Workflow notice 雪");
    }
    assert!(
        fixture
            .endpoint
            .try_receive_command_for_contract_test()
            .is_err()
    );
    assert_eq!(
        fixture
            .io(fixture.worker.counts_async())
            .expect("unchanged history")
            .total,
        1
    );
    fixture
        .extensions
        .update(cx, |app, cx| app.set_enabled(PACKAGE.into(), false, cx));
    assert_eq!(
        wait_for(cx, "disable publication", |cx| cx
            .read(|cx| fixture.extensions.read(cx).last_commit)),
        ("disable", true, true)
    );
    assert!(
        cx.read(|cx| manual_actions::available_for("clipboard", text_selection, cx))
            .is_empty()
    );
    assert!(
        fixture.start_saved(cx, context).is_err(),
        "a stale menu selection cannot run a disabled package"
    );
    fixture.shutdown();
}

#[gpui_kit::test]
fn uninstalled_trial_uses_real_history_for_unchanged_duplicate_and_deleted_source(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx, PackageRegistry::default());
    let before_config = std::fs::read(&fixture.config_path).expect("original config bytes");
    let source = fixture.source();
    let events = fixture
        .worker
        .subscribe_committed()
        .expect("metadata-only commit subscription");
    let derive = |value: &str| {
        definition(vec![step(
            1,
            WorkflowAction::DerivedHistory {
                text: literal(value),
            },
        )])
    };

    let trial = fixture.start_trial(cx, derive(SOURCE), "overridden input", source, None);
    let unchanged = trial_result(cx, &trial);
    assert_eq!(unchanged.status, WorkflowRunStatus::Completed);
    assert_eq!(unchanged.receipts[0].receipt, WorkflowReceipt::NoChange);
    assert_eq!(unchanged.outputs[&Uuid::from_u128(1)], SOURCE);
    assert!(events.receiver.try_recv().is_err());

    let mut derived_id = None;
    for change in [
        ClipboardCommitChange::Inserted,
        ClipboardCommitChange::Updated,
    ] {
        let trial = fixture.start_trial(cx, derive(DERIVED), DERIVED, source, None);
        let result = trial_result(cx, &trial);
        assert_eq!(result.status, WorkflowRunStatus::Completed);
        let commit = events.receiver.try_recv().expect("actual SQLite commit");
        assert_eq!(commit.change, change);
        assert_eq!(commit.causality.derived_from, Some(source));
        assert_eq!(commit.causality.depth, 1);
        assert_ne!(commit.item_id, source);
        assert_eq!(result.receipts.len(), 1);
        assert_eq!(
            result.receipts[0].receipt,
            WorkflowReceipt::Committed {
                item_id: commit.item_id
            }
        );
        if let Some(item_id) = derived_id {
            assert_eq!(commit.item_id, item_id);
        }
        derived_id = Some(commit.item_id);
        assert!(
            events.receiver.try_recv().is_err(),
            "effect and terminal must not replay the write"
        );
    }
    let item_id = derived_id.expect("real committed result identity");
    assert_eq!(
        fixture
            .io(fixture.worker.extension_get_async(item_id))
            .expect("derived row")
            .text,
        DERIVED
    );
    assert_eq!(
        fixture
            .io(fixture.worker.extension_get_async(source))
            .expect("original row")
            .text,
        SOURCE
    );
    fixture
        .io(fixture.worker.soft_delete_async(source, unix_time_ms()))
        .expect("delete source");
    let trial = fixture.start_trial(cx, derive("must not be written"), SOURCE, source, None);
    let deleted = trial_result(cx, &trial);
    assert_eq!(deleted.status, WorkflowRunStatus::Failed);
    assert_eq!(
        deleted.error.expect("source error").code,
        WorkflowErrorCode::Effect(WorkflowEffectErrorCode::SourceUnavailable)
    );
    assert!(deleted.receipts.is_empty());
    assert!(events.receiver.try_recv().is_err());
    assert_eq!(
        std::fs::read(&fixture.config_path).expect("untouched config"),
        before_config
    );
    assert!(
        fixture
            .service
            .runtime
            .snapshot()
            .expect("runtime catalog")
            .packages
            .is_empty()
    );
    assert!(cx.read(|cx| fixture.extensions.read(cx).packages.packages.is_empty()));
    fixture.shutdown();
}

#[gpui_kit::test]
fn cancelled_trial_retains_one_history_commit_and_waits_for_in_flight_copy(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx, PackageRegistry::default());
    let source = fixture.source();
    let events = fixture
        .worker
        .subscribe_committed()
        .expect("commit subscription");
    let trial = fixture.start_trial(
        cx,
        definition(vec![
            step(
                1,
                WorkflowAction::DerivedHistory {
                    text: literal(DERIVED),
                },
            ),
            step(
                2,
                WorkflowAction::Copy {
                    text: TextBinding::Step {
                        step_id: Uuid::from_u128(1),
                    },
                },
            ),
            step(
                3,
                WorkflowAction::DerivedHistory {
                    text: literal("must not run after Stop"),
                },
            ),
        ]),
        SOURCE,
        source,
        None,
    );
    let command = fixture.copy_request(cx, DERIVED);
    let actual = events.receiver.try_recv().expect("prior SQLite commit");
    assert_eq!(actual.causality.derived_from, Some(source));
    trial.cancel.send(true).expect("Stop running trial");
    wait_for_step(cx, &trial, Uuid::from_u128(2), StepState::CleanupPending);
    assert!(matches!(
        trial.events.try_recv(),
        Err(async_channel::TryRecvError::Empty)
    ));
    fixture.ack(cx, command.id, true);
    let result = trial_result(cx, &trial);
    assert_eq!(result.status, WorkflowRunStatus::Cancelled);
    assert_eq!(result.steps[&Uuid::from_u128(3)], StepState::Pending);
    assert_eq!(result.outputs[&Uuid::from_u128(1)], DERIVED);
    assert_eq!(
        result
            .receipts
            .iter()
            .map(|effect| (effect.step_id, effect.receipt))
            .collect::<Vec<_>>(),
        vec![
            (
                Uuid::from_u128(1),
                WorkflowReceipt::Committed {
                    item_id: actual.item_id
                }
            ),
            (Uuid::from_u128(2), WorkflowReceipt::Applied),
        ]
    );
    assert!(
        events.receiver.try_recv().is_err(),
        "exactly one commit even when cancellation follows it"
    );
    let manual = cx.read(|cx| {
        fixture
            .extensions
            .read(cx)
            .recent_manual_runs()
            .into_iter()
            .next()
            .expect("real trial activity")
    });
    assert_eq!(manual.id, actual.causality.root_operation_id);
    assert_eq!(manual.state, ManualState::Cancelled);
    assert_eq!(manual.items, vec![actual.item_id]);
    assert_eq!(
        fixture
            .io(fixture.worker.counts_async())
            .expect("source + result")
            .total,
        2
    );
    fixture.shutdown();
}

#[gpui_kit::test]
fn checked_base_edit_retires_active_trial_and_rejects_stale_reentry(cx: &mut TestAppContext) {
    let base_definition = definition(vec![step(
        9,
        WorkflowAction::Trim {
            text: TextBinding::Input,
        },
    )]);
    let registry = saved_registry(&base_definition);
    let base = registry.packages[0].clone();
    let fixture = Fixture::new(cx, registry);
    let source = fixture.source();
    let draft = definition(vec![
        step(
            1,
            WorkflowAction::Delay {
                milliseconds: 60_000,
            },
        ),
        step(
            2,
            WorkflowAction::Copy {
                text: literal("stale trial must not dispatch"),
            },
        ),
    ]);
    let active = fixture.start_trial(cx, draft.clone(), SOURCE, source, Some(base.clone()));
    wait_for_step(cx, &active, Uuid::from_u128(1), StepState::Running);
    let next = definition(vec![step(
        10,
        WorkflowAction::Uppercase {
            text: TextBinding::Input,
        },
    )]);
    fixture.extensions.update(cx, |app, cx| {
        app.save_workflow(
            PACKAGE.into(),
            Some(base.content_hash.clone()),
            "Updated workflow".into(),
            String::new(),
            next,
            cx,
        )
    });
    assert_eq!(
        wait_for(cx, "checked base publication", |cx| cx
            .read(|cx| fixture.extensions.read(cx).last_commit)),
        ("workflow", true, true)
    );
    let result = trial_result(cx, &active);
    assert_eq!(result.status, WorkflowRunStatus::Cancelled);
    assert_eq!(result.steps[&Uuid::from_u128(2)], StepState::Pending);
    assert!(result.receipts.is_empty());
    assert!(
        fixture
            .extensions
            .update(cx, |app, cx| app.start_workflow_trial(
                draft,
                SOURCE.into(),
                Some(source),
                8,
                Some(base.clone()),
                cx,
            ))
            .is_err(),
        "obsolete base must not admit a fresh trial"
    );
    assert!(
        fixture
            .endpoint
            .try_receive_command_for_contract_test()
            .is_err()
    );
    let saved = AppConfig::load_from(&fixture.config_path).expect("published config");
    assert!(saved.extensions.packages[0].enabled);
    assert_ne!(saved.extensions.packages[0].content_hash, base.content_hash);
    fixture.shutdown();
}

#[gpui_kit::test]
fn trial_copy_failure_keeps_the_native_code_with_and_without_stop(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, PackageRegistry::default());
    let source = fixture.source();
    let copy_id = Uuid::from_u128(1);
    let notice_id = Uuid::from_u128(2);
    let notice_title = "Must not run after Copy failure";
    let draft = definition(vec![
        step(
            1,
            WorkflowAction::Copy {
                text: TextBinding::Input,
            },
        ),
        step(2, notice(NotificationLevel::Success, notice_title)),
    ]);

    for (stop, expected_status, expected_step) in [
        (false, WorkflowRunStatus::Failed, StepState::Failed),
        (true, WorkflowRunStatus::Cancelled, StepState::Cancelled),
    ] {
        let trial = fixture.start_trial(cx, draft.clone(), SOURCE, source, None);
        let command = fixture.copy_request(cx, SOURCE);
        if stop {
            trial.cancel.send(true).expect("Stop while Copy awaits ACK");
            wait_for_step(cx, &trial, copy_id, StepState::CleanupPending);
            assert!(matches!(
                trial.events.try_recv(),
                Err(async_channel::TryRecvError::Empty)
            ));
        }
        assert!(cx.read(|cx| fixture.extensions.read(cx).has_pending_manual()));

        fixture.ack(cx, command.id, false);
        let result = trial_result(cx, &trial);
        assert_eq!(result.status, expected_status);
        let error = result.error.expect("matching native failure retained");
        assert_eq!(
            error.code,
            WorkflowErrorCode::Effect(WorkflowEffectErrorCode::NativeFailed)
        );
        assert_eq!(error.native_code, Some(5));
        assert_eq!(error.step_id, Some(copy_id));
        assert!(result.receipts.is_empty(), "failed Copy did not apply");
        assert!(!result.outputs.contains_key(&copy_id));
        assert_eq!(result.steps[&copy_id], expected_step);
        assert_eq!(result.steps[&notice_id], StepState::Pending);
        assert!(!cx.read(|cx| fixture.extensions.read(cx).has_pending_manual()));
        assert!(cx.read(|cx| {
            fixture
                .notices
                .read(cx)
                .items()
                .iter()
                .all(|item| item.title.as_ref() != notice_title)
        }));
        assert!(
            fixture
                .endpoint
                .try_receive_command_for_contract_test()
                .is_err()
        );
    }
    fixture.shutdown();
}

fn role_registry(
    role: nxtools_extensions::workflow::WorkflowRole,
    definition: &WorkflowDefinition,
) -> PackageRegistry {
    let (feature, entry) = role.entry();
    let bytes = serde_json::to_vec(&json!({
        "schema_version":1,"id":PACKAGE,"name":"Role fixture","version":"1",
        "handlers":[{"id":HANDLER,"title":"Role workflow","feature":feature,"entry":entry,
            "keywords": if feature == "quick_launch" { vec!["fixture"] } else { vec![] },
            "action":{"type":"workflow","definition":definition}}]
    }))
    .expect("fixture manifest");
    let mut registry = PackageRegistry::default();
    registry
        .install(
            ImportPreview::from_json(&bytes).expect("role registration"),
            "owned fixture".into(),
            false,
        )
        .expect("install");
    registry
        .set_enabled(PACKAGE, true, &[])
        .expect("builtin enable");
    registry
}

#[gpui_kit::test]
fn typed_tools_trial_waits_for_native_open_ack_and_retains_late_failure(cx: &mut TestAppContext) {
    use nxtools_extensions::workflow::{WorkflowInput, WorkflowRole};
    let fixture = Fixture::new(cx, PackageRegistry::default());
    let input = WorkflowInput::from_host(WorkflowRole::ToolsAction, &json!({"input":"explicit"}))
        .expect("typed input");
    let trial = fixture.extensions.update(cx, |app, cx| {
        app.start_workflow_trial_typed(
            definition(vec![step(
                1,
                WorkflowAction::Open {
                    target: literal("https://fixture.invalid/open"),
                },
            )]),
            input,
            4,
            None,
            cx,
        )
        .expect("typed trial")
    });
    let command = wait_for(cx, "builtin native open", |_| {
        fixture
            .endpoint
            .try_receive_command_for_contract_test()
            .ok()
    });
    assert!(matches!(
        command.message,
        Message::PlatformCommand(PlatformCommand::OpenShellTarget(_))
    ));
    while let Ok(event) = trial.events.try_recv() {
        assert!(!matches!(event, TrialEvent::Finished(_)));
    }
    trial.cancel.send(true).expect("stop");
    fixture.extensions.update(cx, |app, cx| {
        app.handle_platform_notification(
            PlatformNotification::CommandResult {
                correlation_id: command.id,
                result: PlatformCommandResult {
                    success: false,
                    error: Some("fixture failure".into()),
                    native_error_code: Some(5),
                    data: None,
                },
            },
            cx,
        )
    });
    let result = trial_result(cx, &trial);
    assert_eq!(result.status, WorkflowRunStatus::Cancelled);
    assert_eq!(
        result.error.expect("actual failure retained").native_code,
        Some(5)
    );
    fixture.shutdown();
}

#[gpui_kit::test]
fn saved_download_and_tools_manual_gates_preserve_typed_context(cx: &mut TestAppContext) {
    use nxtools_extensions::workflow::{ContextField, WorkflowRole};
    for (role, context, field) in [
        (
            WorkflowRole::DownloadAction,
            json!({"task_ids":[Uuid::from_u128(81).to_string()]}),
            ContextField::DownloadTaskIds,
        ),
        (
            WorkflowRole::ToolsAction,
            json!({"input":"explicit tools text"}),
            ContextField::ManualText,
        ),
    ] {
        let fixture = Fixture::new(cx, role_registry(role, &definition(Vec::new())));
        let (feature, _) = role.entry();
        assert_eq!(
            cx.read(|cx| manual_actions::available(feature, cx)).len(),
            1
        );
        let input = nxtools_extensions::workflow::WorkflowInput::from_host(role, &context)
            .expect("real envelope");
        assert!(input.fields.contains_key(&field));
        let id = fixture
            .extensions
            .update(cx, |app, cx| {
                app.start_manual(PACKAGE.into(), HANDLER.into(), feature, context, cx)
            })
            .expect("original manual gate");
        let run = wait_for(cx, "typed manual terminal", |cx| {
            cx.read(|cx| {
                fixture
                    .extensions
                    .read(cx)
                    .manual_run(id)
                    .filter(|run| !run.state.pending())
            })
        });
        assert_eq!(run.state, ManualState::Succeeded);
        assert!(
            fixture
                .endpoint
                .try_receive_command_for_contract_test()
                .is_err()
        );
        fixture.shutdown();
    }
}

#[gpui_kit::test]
fn typed_download_trial_reads_actual_task_and_reports_accepted_not_applied(
    cx: &mut TestAppContext,
) {
    use nxtools_extensions::workflow::{
        WorkflowDownloadOperation, WorkflowInput, WorkflowOutput, WorkflowRole, WorkflowValue,
    };
    let fixture = Fixture::new(cx, PackageRegistry::default());
    let request = serde_json::from_value(json!({"source_url":"https://fixture.invalid/task","save_directory":fixture._root.path(),"save_directory_explicit":true,"file_name":"fixture.bin","headers":[]})).expect("owned request");
    let task_id = fixture
        ._engine
        .enqueue(request, nxtools_download::RequestOrigin::Ui)
        .expect("durable fixture task");
    let input =
        WorkflowInput::from_host(WorkflowRole::DownloadAction, &json!({"task_ids":[task_id]}))
            .expect("selected task input");
    let trial = fixture
        .extensions
        .update(cx, |app, cx| {
            app.start_workflow_trial_typed(
                definition(vec![
                    step(
                        1,
                        WorkflowAction::ReadDownload {
                            task_id: literal(&task_id.as_uuid().to_string()),
                        },
                    ),
                    step(
                        2,
                        WorkflowAction::DownloadOperation {
                            task_id: literal(&task_id.as_uuid().to_string()),
                            operation: WorkflowDownloadOperation::Cancel,
                        },
                    ),
                ]),
                input,
                9,
                None,
                cx,
            )
        })
        .expect("typed task trial");
    let result = trial_result(cx, &trial);
    assert_eq!(result.status, WorkflowRunStatus::Completed);
    assert_eq!(
        result.field_outputs[&Uuid::from_u128(1)][&WorkflowOutput::SourceUrl],
        WorkflowValue::Text("https://fixture.invalid/task".into())
    );
    assert_eq!(
        result.receipts.last().expect("real engine receipt").receipt,
        WorkflowReceipt::Accepted
    );
    assert_eq!(fixture._engine.tasks().expect("tasks").len(), 1);
    assert!(
        fixture
            .endpoint
            .try_receive_command_for_contract_test()
            .is_err()
    );
    fixture.shutdown();
}

#[gpui_kit::test]
fn committed_workflow_derived_write_has_real_receipt_without_a_manual_source_lease(
    cx: &mut TestAppContext,
) {
    use nxtools_extensions::workflow::WorkflowRole;
    let mut registry = role_registry(
        WorkflowRole::ClipboardCommitted,
        &definition(vec![step(
            1,
            WorkflowAction::DerivedHistory {
                text: literal("event derived fixture"),
            },
        )]),
    );
    registry.packages[0].enabled_events.insert(HANDLER.into());
    let fixture = Fixture::new(cx, registry);
    let source = fixture.source();
    wait_for(cx, "automatic derived commit", |_| {
        (fixture
            .io(fixture.worker.counts_async())
            .expect("counts")
            .total
            == 2)
            .then_some(())
    });
    let terminal = wait_for(cx, "automatic workflow terminal", |_| {
        fixture.service.events.latest(PACKAGE, HANDLER)
    });
    assert!(terminal.outcome.success());
    let items = fixture
        .io(fixture
            .worker
            .extension_query_async("event derived fixture".into(), 8))
        .expect("derived item query");
    assert_eq!(items.len(), 1);
    assert_ne!(items[0].id, source);
    assert!(cx.read(|cx| fixture.extensions.read(cx).recent_manual_runs().is_empty()));
    assert!(
        fixture
            .endpoint
            .try_receive_command_for_contract_test()
            .is_err()
    );
    fixture.shutdown();
}

#[gpui_kit::test]
fn saved_tools_open_and_program_wait_for_actual_native_ack(cx: &mut TestAppContext) {
    use nxtools_extensions::workflow::WorkflowRole;
    for action in [
        WorkflowAction::Open {
            target: literal("https://fixture.invalid/open"),
        },
        WorkflowAction::Program {
            executable: literal("C:\\owned-fixture.exe"),
            arguments: vec!["fixture".into()],
            working_directory: String::new(),
        },
    ] {
        let fixture = Fixture::new(
            cx,
            role_registry(
                WorkflowRole::ToolsAction,
                &definition(vec![step(1, action)]),
            ),
        );
        let id = fixture
            .extensions
            .update(cx, |app, cx| {
                app.start_manual(
                    PACKAGE.into(),
                    HANDLER.into(),
                    "tools",
                    json!({"input":"explicit"}),
                    cx,
                )
            })
            .expect("saved builtin manual gate");
        let command = wait_for(cx, "saved native dispatch", |_| {
            fixture
                .endpoint
                .try_receive_command_for_contract_test()
                .ok()
        });
        assert!(matches!(
            command.message,
            Message::PlatformCommand(
                PlatformCommand::OpenShellTarget(_) | PlatformCommand::LaunchProcess(_)
            )
        ));
        assert!(cx.read(|cx| {
            fixture
                .extensions
                .read(cx)
                .manual_run(id)
                .expect("manual run")
                .state
                .pending()
        }));
        fixture.extensions.update(cx, |app, cx| {
            app.handle_platform_notification(
                PlatformNotification::CommandResult {
                    correlation_id: command.id,
                    result: PlatformCommandResult {
                        success: true,
                        error: None,
                        native_error_code: None,
                        data: None,
                    },
                },
                cx,
            )
        });
        let run = wait_for(cx, "saved native terminal", |cx| {
            cx.read(|cx| {
                fixture
                    .extensions
                    .read(cx)
                    .manual_run(id)
                    .filter(|run| !run.state.pending())
            })
        });
        assert_eq!(run.state, ManualState::Succeeded);
        assert!(
            fixture
                .endpoint
                .try_receive_command_for_contract_test()
                .is_err()
        );
        fixture.shutdown();
    }
}

#[gpui_kit::test]
fn committed_workflow_can_read_current_clipboard_without_acquiring_an_external_selection_target(
    cx: &mut TestAppContext,
) {
    use nxtools_extensions::workflow::{WorkflowRole, WorkflowTextSource};
    let mut registry = role_registry(
        WorkflowRole::ClipboardCommitted,
        &definition(vec![step(
            1,
            WorkflowAction::GetText {
                source: WorkflowTextSource::CurrentClipboard,
            },
        )]),
    );
    registry.packages[0].enabled_events.insert(HANDLER.into());
    let fixture = Fixture::new(cx, registry);
    fixture.source();
    let command = wait_for(cx, "automatic native clipboard read", |_| {
        fixture
            .endpoint
            .try_receive_command_for_contract_test()
            .ok()
    });
    assert!(matches!(
        command.message,
        Message::PlatformCommand(PlatformCommand::ReadClipboardText)
    ));
    fixture.extensions.update(cx, |app, cx| {
        app.handle_platform_notification(
            PlatformNotification::CommandResult {
                correlation_id: command.id,
                result: PlatformCommandResult {
                    success: true,
                    error: None,
                    native_error_code: None,
                    data: Some("owned native read fixture".into()),
                },
            },
            cx,
        )
    });
    let terminal = wait_for(cx, "automatic read terminal", |_| {
        fixture.service.events.latest(PACKAGE, HANDLER)
    });
    assert!(terminal.outcome.success());
    assert!(
        fixture
            .endpoint
            .try_receive_command_for_contract_test()
            .is_err()
    );
    fixture.shutdown();
}
