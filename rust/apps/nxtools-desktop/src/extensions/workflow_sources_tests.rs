//! Workflow source contract through the production runtime, adapter, and UI host.
use crate::extensions::{
    ExtensionApplication,
    feature_adapters::FeatureAdapters,
    manual_runs::ManualState,
    register_global,
    service::ExtensionService,
    ui_host::start_ui_host,
    workflow_trials::{TrialEvent, TrialHandle},
};
use gpui_kit::{AppContext, Entity, TestAppContext, WeakEntity};
use nxtools_core::AppConfig;
use nxtools_download::DownloadEngine;
use nxtools_extensions::{
    Causality, FeatureAdapter, HostContext, ImportPreview, InvocationIdentity, RuntimeIdentity,
    TrustApproval,
    workflow::{
        MAX_TEXT_BYTES, OutputMapping, StepState, TextBinding, WorkflowAction, WorkflowDefinition,
        WorkflowEffectErrorCode as EffectCode, WorkflowErrorCode, WorkflowOutput,
        WorkflowRunResult, WorkflowRunStatus, WorkflowStep, WorkflowTextSource as Source,
        WorkflowValue, WorkflowVariable,
    },
};
use nxtools_ipc::{PlatformNotification, PlatformServerEndpoint, platform_bridge, unix_time_ms};
use nxtools_protocol::{
    ClipboardPanelRequest, Envelope, ForegroundContext, Message, PlatformCommand,
    PlatformCommandResult, PlatformEvent,
};
use serde_json::json;
use std::{
    rc::Rc,
    time::{Duration, Instant},
};
use uuid::Uuid;

const STEP: Uuid = Uuid::from_u128(1);
const CONTENT: Uuid = Uuid::from_u128(2);
const SUCCESS: Uuid = Uuid::from_u128(3);
const ERROR: Uuid = Uuid::from_u128(4);
const URL: Uuid = Uuid::from_u128(5);
const WAIT: Duration = Duration::from_secs(6);

struct Fixture {
    owner: Entity<ExtensionApplication>,
    service: ExtensionService,
    endpoint: PlatformServerEndpoint,
    engine: DownloadEngine,
    root: tempfile::TempDir,
}

impl Fixture {
    fn new(cx: &mut TestAppContext, config: AppConfig) -> Self {
        let root = tempfile::tempdir().expect("owned workflow source fixtures");
        let engine = DownloadEngine::open(root.path().join("downloads.db")).expect("owned engine");
        let (service, receiver) =
            ExtensionService::new(&engine, config.extensions.clone(), None, true)
                .expect("production extension service");
        let (platform, endpoint) = platform_bridge(8);
        endpoint.set_connected_for_contract_test(true);
        cx.executor().allow_parking();
        let owner = cx.new(|_| {
            let mut app = ExtensionApplication::new(
                config,
                root.path().join("unused.json"),
                Some(Rc::new(platform)),
                WeakEntity::new_invalid(),
            );
            app.service = Some(service.clone());
            app
        });
        cx.update(|cx| {
            register_global(&owner, cx);
            start_ui_host(receiver.expect("production UI host receiver"), cx);
        });
        Self {
            owner,
            service,
            endpoint,
            engine,
            root,
        }
    }

    fn start_trial(&self, cx: &mut TestAppContext, source: Source) -> TrialHandle {
        self.start_defined_trial(cx, definition(source))
    }

    fn start_defined_trial(
        &self,
        cx: &mut TestAppContext,
        definition: WorkflowDefinition,
    ) -> TrialHandle {
        self.owner.update(cx, |app, cx| {
            app.start_workflow_trial(definition, "history snow 雪".into(), None, 7, None, cx)
                .expect("trial admitted")
        })
    }

    fn notify(&self, cx: &mut TestAppContext, notification: PlatformNotification) {
        self.owner.update(cx, |app, cx| {
            app.handle_platform_notification(notification, cx)
        });
    }

    fn foreground(&self, cx: &mut TestAppContext, window: i64, pid: u32, name: &str) {
        self.notify(
            cx,
            PlatformNotification::Event(PlatformEvent::ForegroundChanged(foreground(
                window, pid, name,
            ))),
        );
    }

    fn ack(&self, cx: &mut TestAppContext, id: Uuid, result: PlatformCommandResult) {
        self.notify(
            cx,
            PlatformNotification::CommandResult {
                correlation_id: id,
                result,
            },
        );
    }

    fn command(&self, cx: &mut TestAppContext) -> Envelope {
        wait_for(cx, |_| {
            self.endpoint.try_receive_command_for_contract_test().ok()
        })
    }

    fn assert_no_command(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        assert!(
            self.endpoint
                .try_receive_command_for_contract_test()
                .is_err()
        );
    }

    fn shutdown(self) {
        self.service
            .shutdown_and_wait()
            .expect("source fixture service shut down");
    }
}

fn definition(source: Source) -> WorkflowDefinition {
    let defaults = [
        (
            WorkflowOutput::Content,
            CONTENT,
            WorkflowValue::Text("prior".into()),
        ),
        (
            WorkflowOutput::Success,
            SUCCESS,
            WorkflowValue::Boolean(true),
        ),
        (
            WorkflowOutput::ErrorMessage,
            ERROR,
            WorkflowValue::Text("not attempted".into()),
        ),
        (
            WorkflowOutput::SourceUrl,
            URL,
            WorkflowValue::Text("prior url".into()),
        ),
    ];
    WorkflowDefinition {
        steps: vec![WorkflowStep {
            id: STEP,
            name: "Text source".into(),
            comment: String::new(),
            enabled: true,
            post_delay_ms: 0,
            failure_policy: Default::default(),
            action: WorkflowAction::GetText { source },
            outputs: defaults
                .iter()
                .map(|(output, variable_id, _)| OutputMapping {
                    output: *output,
                    variable_id: *variable_id,
                })
                .collect(),
        }],
        variables: defaults
            .into_iter()
            .map(|(_, id, default)| WorkflowVariable {
                id,
                name: format!("Variable {id}"),
                default,
            })
            .collect(),
        ..WorkflowDefinition::default()
    }
}

fn foreground(window: i64, process_id: u32, process_name: &str) -> ForegroundContext {
    ForegroundContext {
        window_handle: window,
        focus_window_handle: window + 1,
        process_id,
        process_name: process_name.into(),
        window_title: "fixture foreground".into(),
    }
}

fn read_success(data: impl Into<String>) -> PlatformCommandResult {
    PlatformCommandResult {
        success: true,
        error: None,
        native_error_code: None,
        data: Some(data.into()),
    }
}

fn wait_for<T>(
    cx: &mut TestAppContext,
    mut check: impl FnMut(&mut TestAppContext) -> Option<T>,
) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        cx.run_until_parked();
        if let Some(result) = check(cx) {
            return result;
        }
        assert!(
            Instant::now() < deadline,
            "workflow source did not reach the expected boundary"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn terminal(cx: &mut TestAppContext, trial: &TrialHandle) -> WorkflowRunResult {
    wait_for(cx, |_| {
        loop {
            match trial.events.try_recv() {
                Ok(TrialEvent::Finished(result)) => return Some(*result),
                Ok(TrialEvent::Step(_)) => {}
                Err(async_channel::TryRecvError::Empty) => return None,
                Err(async_channel::TryRecvError::Closed) => panic!("missing trial terminal"),
            }
        }
    })
}

#[gpui_kit::test]
fn workflow_source_receipt_matches_command_and_keeps_clipboard_data_raw(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, AppConfig::default());
    let trial = fixture.start_trial(cx, Source::CurrentClipboard);
    let command = fixture.command(cx);
    assert!(matches!(
        command.message,
        Message::PlatformCommand(PlatformCommand::ReadClipboardText)
    ));
    assert!(
        command
            .correlation_id
            .is_some_and(|root| root != command.id)
    );
    let raw = r#"{"text":"this is raw clipboard text 雪","source_url":null}"#;
    fixture.ack(cx, Uuid::new_v4(), read_success("unexpected"));
    cx.run_until_parked();
    // The only receipt consuming this step may be the pending command ID.
    fixture.ack(cx, command.id, read_success(raw));
    let result = terminal(cx, &trial);
    assert_eq!(result.status, WorkflowRunStatus::Completed);
    assert_eq!(result.outputs[&STEP], raw);
    assert_eq!(result.variables[&CONTENT], WorkflowValue::Text(raw.into()));
    assert_eq!(result.variables[&URL], WorkflowValue::Text(String::new()));

    let history = fixture.start_trial(cx, Source::InputHistory);
    assert_eq!(terminal(cx, &history).outputs[&STEP], "history snow 雪");
    fixture.assert_no_command(cx);
    fixture.shutdown();
}

#[gpui_kit::test]
fn workflow_selection_uses_frozen_clipboard_summon_and_parses_native_json(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, AppConfig::default());
    let external_process = if std::process::id() == 65 { 66 } else { 65 };
    fixture.foreground(cx, 10, external_process, "editor.exe");
    fixture.notify(
        cx,
        PlatformNotification::Event(PlatformEvent::ClipboardPanelRequested(
            ClipboardPanelRequest {
                target: foreground(20, external_process, "editor.exe"),
                cursor_x: 0,
                cursor_y: 0,
                cursor_display_index: 0,
                cursor_monitor_dpi: 96,
                cursor_monitor: None,
                requested_at_unix_ms: unix_time_ms(),
                event_sequence: 1,
            },
        )),
    );
    fixture.foreground(cx, 30, std::process::id(), "NxTools.exe");
    fixture.foreground(cx, 40, external_process, r"C:\Windows\TextInputHost.exe");
    fixture.foreground(cx, 0, external_process, "editor.exe");
    let trial = fixture.start_trial(cx, Source::ForegroundSelection);
    fixture.foreground(cx, 50, external_process, "new-editor.exe");
    let command = fixture.command(cx);
    assert!(
        matches!(command.message, Message::PlatformCommand(PlatformCommand::ReadSelectedText {
        target_window: 20, focus_window: 21, target_process_id,
    }) if target_process_id == external_process)
    );
    fixture.ack(
        cx,
        command.id,
        read_success(r#"{"text":"selected 雪","source_url":null}"#),
    );
    let result = terminal(cx, &trial);
    assert_eq!(result.status, WorkflowRunStatus::Completed);
    assert_eq!(result.outputs[&STEP], "selected 雪");
    assert_eq!(result.variables[&URL], WorkflowValue::Text(String::new()));
    fixture.shutdown();
}

#[gpui_kit::test]
fn workflow_source_errors_keep_defaults_and_sanitized_native_code(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, AppConfig::default());
    let unavailable = fixture.start_trial(cx, Source::ForegroundSelection);
    let failure = terminal(cx, &unavailable)
        .error
        .expect("no eligible target");
    assert_eq!(
        failure.code,
        WorkflowErrorCode::Effect(EffectCode::SourceUnavailable)
    );
    fixture.assert_no_command(cx);

    let clipboard = fixture.start_trial(cx, Source::CurrentClipboard);
    let command = fixture.command(cx);
    fixture.ack(
        cx,
        command.id,
        PlatformCommandResult {
            success: false,
            error: Some("raw fixture provider error".into()),
            native_error_code: Some(-42),
            data: Some("untrusted fixture result".into()),
        },
    );
    let result = terminal(cx, &clipboard);
    assert_eq!(result.status, WorkflowRunStatus::Failed);
    assert_eq!(
        result.variables[&CONTENT],
        WorkflowValue::Text("prior".into())
    );
    assert_eq!(result.variables[&SUCCESS], WorkflowValue::Boolean(false));
    let failure = result.error.expect("native failure");
    assert_eq!(
        failure.code,
        WorkflowErrorCode::Effect(EffectCode::NativeFailed)
    );
    assert_eq!(
        result.variables[&ERROR],
        WorkflowValue::Text(failure.code.to_string())
    );
    assert_eq!(failure.native_code, Some(-42));

    let oversized = fixture.start_trial(cx, Source::CurrentClipboard);
    let command = fixture.command(cx);
    fixture.ack(
        cx,
        command.id,
        read_success("雪".repeat(MAX_TEXT_BYTES / 3 + 1)),
    );
    let result = terminal(cx, &oversized);
    assert_eq!(result.status, WorkflowRunStatus::Failed);
    assert!(!result.outputs.contains_key(&STEP));

    let external = if std::process::id() == 65 { 66 } else { 65 };
    fixture.foreground(cx, 20, external, "fixture.exe");
    for (native, expected) in [
        ("selection_empty", EffectCode::EmptySelection),
        ("selection_unsupported", EffectCode::Unavailable),
        ("target_unavailable", EffectCode::SourceUnavailable),
        ("selection_busy", EffectCode::Busy),
        ("selection_timed_out", EffectCode::TimedOut),
        ("selection_failed", EffectCode::NativeFailed),
    ] {
        let selection = fixture.start_trial(cx, Source::ForegroundSelection);
        let command = fixture.command(cx);
        fixture.ack(
            cx,
            command.id,
            PlatformCommandResult {
                success: false,
                error: Some(native.into()),
                native_error_code: Some(-42),
                data: None,
            },
        );
        let error = terminal(cx, &selection)
            .error
            .expect("typed selection failure");
        assert_eq!(error.code, WorkflowErrorCode::Effect(expected));
        assert_eq!(error.native_code, Some(-42));
    }

    let selection = fixture.start_trial(cx, Source::ForegroundSelection);
    let command = fixture.command(cx);
    fixture.ack(
        cx,
        command.id,
        read_success(
            json!({
                "text":"owned selection", "source_url":"雪".repeat(MAX_TEXT_BYTES / 3 + 1),
            })
            .to_string(),
        ),
    );
    let result = terminal(cx, &selection);
    assert_eq!(result.status, WorkflowRunStatus::Failed);
    assert!(result.outputs.is_empty());
    fixture.shutdown();
}

#[gpui_kit::test]
fn workflow_source_stop_waits_for_receipt_and_disconnect_rejects_late_values(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx, AppConfig::default());
    let trial = fixture.start_trial(cx, Source::CurrentClipboard);
    let command = fixture.command(cx);
    trial
        .cancel
        .send(true)
        .expect("request Stop during native read");
    wait_for(cx, |_| {
        loop {
            match trial.events.try_recv() {
                Ok(TrialEvent::Step(step)) if step.state == StepState::CleanupPending => {
                    return Some(());
                }
                Ok(TrialEvent::Step(_)) => {}
                Ok(TrialEvent::Finished(_)) => {
                    panic!("Stop finished before the native read terminal")
                }
                Err(async_channel::TryRecvError::Empty) => return None,
                Err(async_channel::TryRecvError::Closed) => {
                    panic!("stopped before native read terminal")
                }
            }
        }
    });
    fixture.ack(cx, command.id, read_success("stopped payload"));
    let stopped = terminal(cx, &trial);
    assert_eq!(stopped.status, WorkflowRunStatus::Cancelled);
    assert!(stopped.outputs.is_empty());
    assert_eq!(
        stopped.variables[&CONTENT],
        WorkflowValue::Text("prior".into())
    );
    assert_eq!(
        stopped.variables[&ERROR],
        WorkflowValue::Text("not attempted".into())
    );

    let trial = fixture.start_trial(cx, Source::CurrentClipboard);
    let retired = fixture.command(cx).id;
    fixture.endpoint.set_connected_for_contract_test(false);
    fixture.notify(
        cx,
        PlatformNotification::Disconnected {
            generation: 1,
            pending_command_ids: vec![retired],
        },
    );
    let disconnected = terminal(cx, &trial);
    assert_eq!(disconnected.status, WorkflowRunStatus::Failed);
    assert_eq!(
        disconnected.error.expect("read disconnected").code,
        WorkflowErrorCode::Effect(EffectCode::Unavailable)
    );
    assert!(disconnected.outputs.is_empty());
    fixture.endpoint.set_connected_for_contract_test(true);
    fixture.notify(cx, PlatformNotification::Connected);
    let trial = fixture.start_trial(cx, Source::CurrentClipboard);
    let current = fixture.command(cx).id;
    fixture.ack(cx, retired, read_success("retired payload"));
    fixture.ack(cx, current, read_success("current result"));
    assert_eq!(terminal(cx, &trial).outputs[&STEP], "current result");
    fixture.shutdown();
}

#[gpui_kit::test]
fn workflow_source_deadline_retires_unanswered_command(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, AppConfig::default());
    let trial = fixture.start_trial(cx, Source::CurrentClipboard);
    let command = fixture.command(cx);
    cx.run_until_parked();
    cx.executor().advance_clock(super::READ_DEADLINE);
    let result = terminal(cx, &trial);
    assert_eq!(result.status, WorkflowRunStatus::Failed);
    assert_eq!(
        result.error.expect("read timed out").code,
        WorkflowErrorCode::Effect(EffectCode::TimedOut)
    );
    fixture.ack(cx, command.id, read_success("after receipt deadline"));
    cx.read(|cx| assert!(fixture.owner.read(cx).workflow_sources.pending.is_empty()));
    fixture.shutdown();
}

#[gpui_kit::test]
fn workflow_source_is_not_a_trusted_script_host_method(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, AppConfig::default());
    let source = fixture.root.path().join("source");
    std::fs::create_dir(&source).expect("owned Script declaration root");
    let manifest = json!({"schema_version":1,"id":"fixture.script","name":"Script","version":"1",
        "runtime":{"program":"python"},"files":["entry.py"],"handlers":[{"id":"run","title":"Run",
        "feature":"clipboard","entry":"action","action":{"type":"script","entry_file":"entry.py"}}]});
    std::fs::write(source.join("extension.json"), manifest.to_string()).expect("fixture manifest");
    std::fs::write(
        source.join("entry.py"),
        "# Fixture declaration; never executed\n",
    )
    .expect("fixture source");
    let preview = ImportPreview::from_directory(&source)
        .expect("Script preview")
        .stage_into(&fixture.root.path().join("packages"))
        .expect("stage fixture declaration");
    let hash = preview.content_hash.clone();
    fixture.owner.update(cx, |app, _| {
        app.packages
            .install(preview, "fixture".into(), false)
            .expect("fixture package");
        let package = &mut app.packages.packages[0];
        // Simulate a trusted Script at the host boundary without starting a broker or interpreter.
        package.enabled = true;
        package.trust = Some(TrustApproval {
            content_hash: hash.clone(),
            runtime: RuntimeIdentity {
                executable: source.join("never-executed.exe"),
                sha256: "a".repeat(64),
            },
        });
    });
    let (send, recv) = async_channel::bounded(4);
    cx.update(|cx| start_ui_host(recv, cx));
    let adapter = FeatureAdapters::new(fixture.engine.clone(), None, Some(send));
    assert!(
        !adapter.describe()["methods"]
            .as_array()
            .expect("public method catalog")
            .iter()
            .any(|entry| entry["method"] == "workflow.read_text")
    );
    let id = Uuid::new_v4();
    let (_cancel, cancellation) = tokio::sync::watch::channel(false);
    let context = HostContext {
        identity: InvocationIdentity {
            run_id: Uuid::new_v4(),
            correlation_id: id,
            generation: 0,
            package_id: "fixture.script".into(),
            handler_id: "run".into(),
            content_hash: hash,
        },
        feature: "clipboard".into(),
        entry: "action".into(),
        causality: Causality::root(id),
        cancellation,
        blobs: None,
    };
    let (reply, result) = async_channel::bounded(1);
    fixture.service.executor().spawn(async move {
        let result = adapter
            .call(
                &context,
                "workflow.read_text",
                json!({"source":"current_clipboard"}),
            )
            .await;
        let _ = reply.try_send(result);
    });
    let reply = wait_for(cx, |_| result.try_recv().ok());
    assert!(!reply.success);
    assert_eq!(reply.value["code"], "unsupported");
    fixture.assert_no_command(cx);
    fixture.shutdown();
}

#[gpui_kit::test]
fn saved_workflow_source_uses_admitted_target_and_retires_it_at_terminal(cx: &mut TestAppContext) {
    let mut config = AppConfig::default();
    let manifest = json!({"schema_version":1,"id":"fixture.saved","name":"Saved","version":"1",
        "handlers":[{"id":"run","title":"Run","feature":"clipboard","entry":"action",
        "action":{"type":"workflow","definition":definition(Source::ForegroundSelection)}}]});
    config
        .extensions
        .install(
            ImportPreview::from_json(manifest.to_string().as_bytes()).expect("built-in preview"),
            "fixture".into(),
            false,
        )
        .expect("fixture package");
    config
        .extensions
        .set_enabled("fixture.saved", true, &[])
        .expect("enable built-in");
    let fixture = Fixture::new(cx, config);
    let external = if std::process::id() == 65 { 66 } else { 65 };
    fixture.foreground(cx, 15, external, "before.exe");
    let id = fixture.owner.update(cx, |app, cx| {
        app.start_manual(
            "fixture.saved".into(),
            "run".into(),
            "clipboard",
            json!({"selection":{"kind":"text","item_id":17,"text":"owned immutable history"}}),
            cx,
        )
        .expect("saved workflow admitted")
    });
    fixture.foreground(cx, 18, external, "after.exe");
    let command = fixture.command(cx);
    assert_eq!(command.correlation_id, Some(id));
    assert!(
        matches!(command.message, Message::PlatformCommand(PlatformCommand::ReadSelectedText {
        target_window: 15, focus_window: 16, target_process_id,
    }) if target_process_id == external)
    );
    fixture.ack(
        cx,
        command.id,
        read_success(r#"{"text":"owned selection","source_url":null}"#),
    );
    let state = wait_for(cx, |cx| {
        cx.read(|cx| {
            fixture
                .owner
                .read(cx)
                .manual_run(id)
                .filter(|run| !run.state.pending())
                .map(|run| run.state)
        })
    });
    assert_eq!(state, ManualState::Succeeded);
    cx.read(|cx| {
        assert!(
            !fixture
                .owner
                .read(cx)
                .workflow_sources
                .targets
                .contains_key(&id)
        )
    });
    fixture.shutdown();
}

#[gpui_kit::test]
fn workflow_trial_terminal_fits_when_loop_progress_fills_the_queue(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx, AppConfig::default());
    let definition = WorkflowDefinition {
        steps: [
            WorkflowAction::Repeat { count: 100 },
            WorkflowAction::Trim {
                text: TextBinding::Input,
            },
            WorkflowAction::EndRepeat {},
        ]
        .into_iter()
        .enumerate()
        .map(|(index, action)| WorkflowStep {
            id: Uuid::from_u128(index as u128 + 1),
            name: format!("Loop step {index}"),
            comment: String::new(),
            enabled: true,
            post_delay_ms: 0,
            failure_policy: Default::default(),
            action,
            outputs: Vec::new(),
        })
        .collect(),
        ..WorkflowDefinition::default()
    };
    let trial = fixture.start_defined_trial(cx, definition);
    wait_for(cx, |_| trial.events.is_closed().then_some(()));
    assert_eq!(trial.events.len(), 256);
    let result = terminal(cx, &trial);
    assert_eq!(result.status, WorkflowRunStatus::Completed);
    assert_eq!(result.steps[&Uuid::from_u128(3)], StepState::Completed);
    fixture.assert_no_command(cx);
    fixture.shutdown();
}
