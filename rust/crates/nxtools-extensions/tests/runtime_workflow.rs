use nxtools_extensions::{
    Causality, ExtensionRuntime, FeatureAdapter, HostContext, HostFuture, HostReply, ImportPreview,
    InvocationIdentity, InvokeRequest, PackageRegistry, RuntimeError, RuntimeIdentity,
    workflow::{
        NotificationLevel, StepState, TextBinding, WorkflowAction, WorkflowDefinition,
        WorkflowEffectErrorCode, WorkflowErrorCode, WorkflowReceipt, WorkflowRunStatus,
        WorkflowStep,
    },
};
use serde_json::{Value, json};
use std::{
    future::{Future, poll_fn},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    task::Poll,
    time::Duration,
};
use tokio::sync::{Notify, Semaphore, watch};
use uuid::Uuid;

const PACKAGE: &str = "fixture.workflow";
const SOURCE: &str = "  中文 Alpha  ";
const TRIMMED: &str = "中文 Alpha";

#[derive(Clone)]
struct Call {
    identity: InvocationIdentity,
    causality: Causality,
    cancellation: watch::Receiver<bool>,
    method: String,
    params: Value,
}

struct Adapter {
    calls: Mutex<Vec<Call>>,
    started: Notify,
    blocked: Option<&'static str>,
    release: Semaphore,
    source_available: bool,
}
impl Adapter {
    fn new(blocked: Option<&'static str>) -> Arc<Self> {
        Self::with_source(blocked, true)
    }

    fn with_source(blocked: Option<&'static str>, source_available: bool) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            started: Notify::new(),
            blocked,
            release: Semaphore::new(0),
            source_available,
        })
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().expect("owned calls").clone()
    }

    async fn wait_for_calls(&self, count: usize) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while self.calls.lock().expect("owned calls").len() < count {
                self.started.notified().await;
            }
        })
        .await
        .expect("adapter receives actual effects");
    }
}
impl FeatureAdapter for Adapter {
    fn describe(&self) -> Value {
        json!({"version":1})
    }

    fn call<'a>(
        &'a self,
        context: &'a HostContext,
        method: &'a str,
        params: Value,
    ) -> HostFuture<'a> {
        Box::pin(async move {
            assert_eq!(context.feature, "clipboard");
            assert_eq!(context.entry, "action");
            assert!(context.blobs.is_none());
            self.calls.lock().expect("owned calls").push(Call {
                identity: context.identity.clone(),
                causality: context.causality.clone(),
                cancellation: context.cancellation.clone(),
                method: method.into(),
                params,
            });
            self.started.notify_one();
            if self.blocked == Some(method) {
                self.release
                    .acquire()
                    .await
                    .expect("owned release")
                    .forget();
            }
            let value = match method {
                "clipboard.get" if self.source_available => {
                    json!({"item_id":41,"kind":"text","text":SOURCE})
                }
                "clipboard.get" => return HostReply::error("clipboard_unavailable"),
                "clipboard.create_derived" => json!({"item_id":92}),
                "common.copy" | "workflow.notify" => Value::Null,
                _ => panic!("unexpected workflow effect: {method}"),
            };
            HostReply {
                success: true,
                value,
            }
        })
    }
}

fn step(action: WorkflowAction) -> WorkflowStep {
    WorkflowStep {
        id: Uuid::new_v4(),
        name: "Fixture step".into(),
        comment: String::new(),
        enabled: true,
        post_delay_ms: 0,
        action,
        outputs: Vec::new(),
        failure_policy: Default::default(),
    }
}

fn workflow_preview(id: &str, steps: Vec<WorkflowStep>) -> ImportPreview {
    let definition = WorkflowDefinition {
        steps,
        ..WorkflowDefinition::default()
    };
    ImportPreview::from_json(
        &serde_json::to_vec(&json!({
            "schema_version": 1, "id": id, "name": "Fixture", "version": "1",
            "handlers": [{"id":"run", "title":"Run", "feature":"clipboard", "entry":"action",
                "action":{"type":"workflow", "definition": definition}}]
        }))
        .expect("manifest JSON"),
    )
    .expect("valid no-runtime preview")
}

fn install_workflow(registry: &mut PackageRegistry, id: &str, steps: Vec<WorkflowStep>) {
    registry
        .install(workflow_preview(id, steps), "fixture".into(), false)
        .expect("install definition");
}

fn request(id: &str, cancellation: watch::Receiver<bool>) -> InvokeRequest {
    let correlation_id = Uuid::new_v4();
    InvokeRequest {
        package_id: id.into(),
        handler_id: "run".into(),
        correlation_id,
        generation: 17,
        context: json!({"selection":{"kind":"text","item_id":41,"text":SOURCE}}),
        causality: Causality::root(correlation_id),
        cancellation,
        batches: None,
    }
}

#[tokio::test]
async fn enabled_saved_workflow_uses_only_typed_adapter_effects_and_bounded_receipts() {
    let mut registry = PackageRegistry::default();
    let trimmed = step(WorkflowAction::Trim {
        text: TextBinding::Input,
    });
    let output = TextBinding::Step {
        step_id: trimmed.id,
    };
    install_workflow(
        &mut registry,
        PACKAGE,
        vec![
            trimmed,
            step(WorkflowAction::DerivedHistory {
                text: TextBinding::Input,
            }),
            step(WorkflowAction::DerivedHistory {
                text: output.clone(),
            }),
            step(WorkflowAction::Copy {
                text: output.clone(),
            }),
            step(WorkflowAction::Notify {
                level: NotificationLevel::Success,
                title: "Done".into(),
                message: output,
            }),
        ],
    );
    let adapter = Adapter::new(None);
    let runtime = ExtensionRuntime::new(registry.clone(), PathBuf::new(), adapter.clone());
    let (_cancel, cancellation) = watch::channel(false);
    assert!(matches!(
        runtime.invoke(request(PACKAGE, cancellation.clone())).await,
        Err(RuntimeError::Untrusted)
    ));
    assert!(adapter.calls().is_empty());

    registry
        .set_enabled(PACKAGE, true, &[])
        .expect("enable without approval");
    let installed = &registry.packages[0];
    assert!(installed.trust.is_none() && installed.manifest.runtime.is_none());
    let expected_hash = installed.content_hash.clone();
    runtime.publish_registry(registry).expect("publish enable");
    for selection in [
        json!({"kind":"files","item_id":41,"text":"not a text selection"}),
        json!({"item_id":0,"text":SOURCE}),
        json!({"item_id":41,"text":" \t"}),
        json!({"item_id":41,"text":"has\u{0000}NUL"}),
        json!({"item_id":41,"text": "a".repeat(128 * 1024 + 1)}),
        json!({"item_id":41}),
    ] {
        let mut invalid = request(PACKAGE, cancellation.clone());
        invalid.context = json!({"selection":selection});
        assert!(matches!(
            runtime.invoke(invalid).await,
            Err(RuntimeError::HandlerUnavailable)
        ));
    }
    let mut wrong = request(PACKAGE, cancellation.clone());
    wrong.handler_id = "other".into();
    assert!(matches!(
        runtime.invoke(wrong).await,
        Err(RuntimeError::Untrusted)
    ));
    assert!(adapter.calls().is_empty());

    let request = request(PACKAGE, cancellation);
    let correlation = request.correlation_id;
    let outcome = runtime.invoke(request).await.expect("real saved workflow");
    assert_eq!(outcome.status, "success");
    assert_eq!(outcome.identity.correlation_id, correlation);
    assert_eq!(outcome.identity.generation, 17);
    assert_eq!(outcome.identity.content_hash, expected_hash);
    assert_eq!(outcome.value["success"], true);
    assert_eq!(outcome.value["handled"], true);
    assert_eq!(outcome.value["applied_count"], 2);
    assert_eq!(outcome.value["committed_count"], 1);
    assert_eq!(outcome.value["no_change_count"], 1);
    assert_eq!(outcome.value["committed_item_ids"], json!([92]));
    assert!(!outcome.value.to_string().contains(TRIMMED));

    let calls = adapter.calls();
    assert_eq!(
        calls.len(),
        5,
        "one source read per derived step and no replay"
    );
    for call in &calls[..2] {
        assert_eq!(call.method, "clipboard.get");
        assert_eq!(call.params, json!({"item_id":41}));
    }
    assert_eq!(calls[2].method, "clipboard.create_derived");
    assert_eq!(calls[2].params, json!({"source_item_id":41,"text":TRIMMED}));
    assert_eq!(calls[3].method, "common.copy");
    assert_eq!(calls[3].params, json!({"text":TRIMMED}));
    assert_eq!(calls[4].method, "workflow.notify");
    assert_eq!(
        calls[4].params,
        json!({"level":"success","title":"Done","message":TRIMMED})
    );
    for call in calls {
        assert_eq!(call.identity, outcome.identity);
        assert_eq!(call.causality.root_id, correlation);
        assert_eq!(call.causality.origin_plugin.as_deref(), Some(PACKAGE));
        assert_eq!(call.causality.handlers, [format!("{PACKAGE}/run")]);
    }
    assert!(runtime.workflow_progress(correlation).is_none());
}

#[tokio::test]
async fn caller_cancel_and_registry_replacement_retain_inflight_receipt_without_running_next_effect()
 {
    for publish_replacement in [false, true] {
        let mut registry = PackageRegistry::default();
        let derived = step(WorkflowAction::DerivedHistory {
            text: TextBinding::Literal {
                value: "after".into(),
            },
        });
        let derived_id = derived.id;
        install_workflow(
            &mut registry,
            PACKAGE,
            vec![
                derived,
                step(WorkflowAction::Copy {
                    text: TextBinding::Input,
                }),
            ],
        );
        registry
            .set_enabled(PACKAGE, true, &[])
            .expect("enable initial definition");
        let old_hash = registry.packages[0].content_hash.clone();
        let adapter = Adapter::new(Some("clipboard.create_derived"));
        let runtime = ExtensionRuntime::new(registry.clone(), PathBuf::new(), adapter.clone());
        let (cancel, cancellation) = watch::channel(false);
        let request = request(PACKAGE, cancellation.clone());
        let correlation = request.correlation_id;
        let invocation_runtime = runtime.clone();
        let run = tokio::spawn(async move { invocation_runtime.invoke(request).await });
        adapter.wait_for_calls(2).await;
        let (identity, progress) = runtime
            .workflow_progress(correlation)
            .expect("running step");
        assert_eq!(identity.content_hash, old_hash);
        assert_eq!(progress.step_id, derived_id);
        assert_eq!(progress.state, StepState::Running);
        assert_eq!(adapter.calls()[1].method, "clipboard.create_derived");
        let mut effect_cancellation = adapter.calls()[1].cancellation.clone();

        if publish_replacement {
            let replacement = workflow_preview(
                PACKAGE,
                vec![step(WorkflowAction::Copy {
                    text: TextBinding::Input,
                })],
            );
            registry
                .install(replacement, "replacement".into(), true)
                .expect("replace definition");
            registry
                .set_enabled(PACKAGE, true, &[])
                .expect("enable replacement");
            runtime
                .publish_registry(registry)
                .expect("publish new definition");
            assert!(runtime.workflow_progress(correlation).is_none());
            assert!(matches!(
                runtime
                    .invoke_current_workflow(self::request(PACKAGE, cancellation), &old_hash)
                    .await,
                Err(RuntimeError::Stale)
            ));
        } else {
            cancel.send(true).expect("cancel caller");
        }
        tokio::time::timeout(
            Duration::from_secs(5),
            effect_cancellation.wait_for(|cancel| *cancel),
        )
        .await
        .expect("cancellation reaches in-flight adapter")
        .expect("active cleanup owns channel");
        assert!(
            !run.is_finished(),
            "return must wait for the in-flight effect's receipt"
        );
        adapter.release.add_permits(1);
        let outcome = tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .expect("bounded fixture cleanup")
            .expect("invocation task")
            .expect("cancelled with known effects");
        assert_eq!(outcome.identity, identity);
        assert_eq!(outcome.status, "cancelled");
        assert_eq!(outcome.value["success"], false);
        assert_eq!(outcome.value["committed_item_ids"], json!([92]));
        assert_eq!(
            adapter.calls().len(),
            2,
            "no subsequent effect after cancellation"
        );
        assert!(runtime.workflow_progress(correlation).is_none());
    }
}

#[tokio::test]
async fn abandoned_caller_requests_stop_but_runtime_owns_effect_cleanup() {
    let mut registry = PackageRegistry::default();
    install_workflow(
        &mut registry,
        PACKAGE,
        vec![step(WorkflowAction::Copy {
            text: TextBinding::Input,
        })],
    );
    registry
        .set_enabled(PACKAGE, true, &[])
        .expect("enable workflow");
    let adapter = Adapter::new(Some("common.copy"));
    let runtime = ExtensionRuntime::new(registry, PathBuf::new(), adapter.clone());
    let mut progress = runtime.subscribe_workflow_progress();
    let (_cancel, cancellation) = watch::channel(false);
    let active_request = request(PACKAGE, cancellation.clone());
    let correlation = active_request.correlation_id;
    let active_runtime = runtime.clone();
    let caller = tokio::spawn(async move { active_runtime.invoke(active_request).await });
    adapter.wait_for_calls(1).await;
    caller.abort();
    assert!(matches!(caller.await, Err(error) if error.is_cancelled()));

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (_, step) = runtime
                .workflow_progress(correlation)
                .expect("real effect remains active");
            if step.state == StepState::CleanupPending {
                break;
            }
            progress.changed().await.expect("workflow progress owner");
        }
    })
    .await
    .expect("abandoned caller propagates cancellation");
    adapter.release.add_permits(1);
    let next_runtime = runtime.clone();
    let next =
        tokio::spawn(async move { next_runtime.invoke(request(PACKAGE, cancellation)).await });
    adapter.wait_for_calls(2).await;
    assert!(runtime.workflow_progress(correlation).is_none());
    adapter.release.add_permits(1);
    let outcome = tokio::time::timeout(Duration::from_secs(5), next)
        .await
        .expect("cleanup released original package slot")
        .expect("next invocation task")
        .expect("next workflow succeeds");
    assert_eq!(outcome.status, "success");
    assert_eq!(outcome.value["applied_count"], 1);
}

#[tokio::test]
async fn saved_workflows_keep_global_per_package_and_pending_limits() {
    let mut registry = PackageRegistry::default();
    let ids = [
        PACKAGE,
        "fixture.two",
        "fixture.three",
        "fixture.four",
        "fixture.five",
    ];
    for id in ids {
        install_workflow(
            &mut registry,
            id,
            vec![step(WorkflowAction::Copy {
                text: TextBinding::Input,
            })],
        );
        registry.set_enabled(id, true, &[]).expect("enable");
    }
    let adapter = Adapter::new(Some("common.copy"));
    let runtime = ExtensionRuntime::new(registry, PathBuf::new(), adapter.clone());
    let (cancel, cancellation) = watch::channel(false);
    let first_runtime = runtime.clone();
    let first = request(PACKAGE, cancellation.clone());
    let mut running = vec![tokio::spawn(
        async move { first_runtime.invoke(first).await },
    )];
    adapter.wait_for_calls(1).await;
    let mut queued = Vec::new();
    for _ in 0..32 {
        let mut run = Box::pin(runtime.invoke(request(PACKAGE, cancellation.clone())));
        poll_fn(|cx| {
            assert!(run.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        queued.push(run);
    }
    let base = runtime.snapshot().expect("registry").packages[0].clone();
    let draft_copy = definition(vec![step(WorkflowAction::Copy {
        text: TextBinding::Input,
    })]);
    let based = tokio::time::timeout(
        Duration::from_secs(5),
        runtime.run_workflow_draft(
            draft_identity(),
            draft_copy.clone(),
            SOURCE.into(),
            None,
            Some(base),
            cancellation.clone(),
            |_| {},
        ),
    )
    .await
    .expect("bounded draft queue admission");
    assert!(
        matches!(based, Err(RuntimeError::QueueFull)),
        "based draft shares the active package slot"
    );
    for (index, id) in ids[1..4].iter().enumerate() {
        let runtime = runtime.clone();
        let request = request(id, cancellation.clone());
        running.push(tokio::spawn(async move { runtime.invoke(request).await }));
        adapter.wait_for_calls(index + 2).await;
        assert_eq!(adapter.calls()[index + 1].identity.package_id.as_str(), *id);
    }
    for id in [PACKAGE, ids[4]] {
        assert!(matches!(
            runtime.invoke(request(id, cancellation.clone())).await,
            Err(RuntimeError::QueueFull)
        ));
    }
    let fresh = tokio::time::timeout(
        Duration::from_secs(5),
        runtime.run_workflow_draft(
            draft_identity(),
            draft_copy,
            SOURCE.into(),
            None,
            None,
            cancellation.clone(),
            |_| {},
        ),
    )
    .await
    .expect("bounded draft queue admission");
    assert!(
        matches!(fresh, Err(RuntimeError::QueueFull)),
        "fresh draft shares the four globally active slots"
    );
    assert_eq!(adapter.calls().len(), 4);
    cancel
        .send(true)
        .expect("cancel all queue waiters and running owners");
    for run in queued {
        assert!(matches!(run.await, Err(RuntimeError::Cancelled)));
    }
    adapter.release.add_permits(4);
    for task in running {
        let outcome = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("bounded fixture cleanup")
            .expect("task")
            .expect("applied copy receipt");
        assert_eq!(outcome.status, "cancelled");
        assert_eq!(outcome.value["applied_count"], 1);
    }
}

fn stage_script(root: &Path) -> ImportPreview {
    let source = root.join("source");
    std::fs::create_dir(&source).expect("owned source");
    std::fs::write(
        source.join("extension.json"),
        serde_json::to_vec(&json!({
            "schema_version":1,"id":"fixture.script","name":"Script","version":"1",
            "runtime":{"program":"python"},"files":["entry.py"],
            "handlers":[{"id":"run","title":"Run","feature":"clipboard","entry":"action",
                "action":{"type":"script","entry_file":"entry.py"}}]
        }))
        .expect("manifest"),
    )
    .expect("write owned manifest");
    std::fs::write(source.join("entry.py"), b"synthetic bytes never executed")
        .expect("owned script");
    ImportPreview::from_directory(&source)
        .expect("read owned manifest")
        .stage_into(&root.join("package"))
        .expect("stage owned scripts")
}

#[tokio::test]
async fn workflow_admission_does_not_bypass_script_trust_or_staged_content_check() {
    let root = tempfile::tempdir().expect("owned fixture");
    let preview = stage_script(root.path());
    let hash = preview.content_hash.clone();
    let staged = preview
        .code_directory
        .clone()
        .expect("staged path")
        .join("entry.py");
    let interpreter = root.path().join("synthetic.exe");
    std::fs::write(&interpreter, b"synthetic interpreter bytes never executed")
        .expect("owned executable identity");
    let mut registry = PackageRegistry::default();
    registry
        .install(preview, "fixture".into(), false)
        .expect("install script");
    let adapter = Adapter::new(None);
    registry.packages[0].enabled = true; // Invalid script state must fail before dispatch.
    let broker = root.path().join("never-present-broker.exe");
    let (_cancel, cancellation) = watch::channel(false);
    let runtime = ExtensionRuntime::new(registry.clone(), broker.clone(), adapter.clone());
    assert!(matches!(
        runtime
            .invoke(request("fixture.script", cancellation.clone()))
            .await,
        Err(RuntimeError::Untrusted)
    ));

    registry.packages[0].enabled = false;
    registry
        .approve(
            "fixture.script",
            &hash,
            RuntimeIdentity::inspect(&interpreter).expect("inspect fixture bytes"),
        )
        .expect("explicit trust");
    registry
        .set_enabled("fixture.script", true, &[])
        .expect("enable trusted script");
    std::fs::write(staged, b"changed synthetic bytes").expect("tamper owned stage");
    let runtime = ExtensionRuntime::new(registry, broker, adapter.clone());
    assert!(matches!(
        runtime
            .invoke(request("fixture.script", cancellation))
            .await,
        Err(RuntimeError::Untrusted)
    ));
    assert!(adapter.calls().is_empty());
}

fn draft_identity() -> InvocationIdentity {
    let correlation_id = Uuid::new_v4();
    InvocationIdentity {
        run_id: Uuid::new_v4(),
        correlation_id,
        generation: 4,
        package_id: format!("draft.{}", correlation_id.simple()),
        handler_id: "trial".into(),
        content_hash: "draft-revision-4".into(),
    }
}

fn definition(steps: Vec<WorkflowStep>) -> WorkflowDefinition {
    WorkflowDefinition {
        steps,
        ..WorkflowDefinition::default()
    }
}

#[tokio::test]
async fn draft_pure_steps_accept_optional_source_and_disabled_base_without_registry_changes() {
    let mut registry = PackageRegistry::default();
    install_workflow(
        &mut registry,
        PACKAGE,
        vec![step(WorkflowAction::Trim {
            text: TextBinding::Input,
        })],
    );
    let base = registry.packages[0].clone();
    assert!(!base.enabled && base.trust.is_none());
    let adapter = Adapter::new(None);
    let runtime = ExtensionRuntime::new(registry.clone(), PathBuf::new(), adapter.clone());
    let (_cancel, cancellation) = watch::channel(false);
    for (input, base) in [("", None), (" \t ", Some(base))] {
        let trim = step(WorkflowAction::Trim {
            text: TextBinding::Input,
        });
        let step_id = trim.id;
        let updates = Arc::new(Mutex::new(Vec::new()));
        let progress = updates.clone();
        let result = runtime
            .run_workflow_draft(
                draft_identity(),
                definition(vec![trim]),
                input.into(),
                None,
                base,
                cancellation.clone(),
                move |step| progress.lock().expect("progress").push(step.state),
            )
            .await
            .expect("draft admission");
        assert_eq!(result.status, WorkflowRunStatus::Completed);
        assert_eq!(result.outputs[&step_id], "");
        assert_eq!(result.steps[&step_id], StepState::Completed);
        assert_eq!(
            *updates.lock().expect("owned transitions"),
            [StepState::Running, StepState::Completed]
        );
        assert!(result.receipts.is_empty());
    }
    assert_eq!(runtime.snapshot().expect("registry"), registry);
    assert!(adapter.calls().is_empty());
}

#[tokio::test]
async fn replacing_disabled_base_cancels_trial_delay_and_rejects_new_stale_trial() {
    let mut registry = PackageRegistry::default();
    install_workflow(
        &mut registry,
        PACKAGE,
        vec![step(WorkflowAction::Trim {
            text: TextBinding::Input,
        })],
    );
    let base = registry.packages[0].clone();
    let adapter = Adapter::new(None);
    let runtime = ExtensionRuntime::new(registry.clone(), PathBuf::new(), adapter.clone());
    let (progress, mut updates) = tokio::sync::mpsc::channel(8);
    let (_cancel, cancellation) = watch::channel(false);
    let delay = step(WorkflowAction::Delay {
        milliseconds: 60_000,
    });
    let delay_id = delay.id;
    let copy = step(WorkflowAction::Copy {
        text: TextBinding::Input,
    });
    let copy_id = copy.id;
    let active_runtime = runtime.clone();
    let active_base = base.clone();
    let active_cancel = cancellation.clone();
    let task = tokio::spawn(async move {
        active_runtime
            .run_workflow_draft(
                draft_identity(),
                definition(vec![delay, copy]),
                SOURCE.into(),
                None,
                Some(active_base),
                active_cancel,
                move |step| {
                    let _ = progress.try_send(step);
                },
            )
            .await
    });
    let first = tokio::time::timeout(Duration::from_secs(5), updates.recv())
        .await
        .expect("trial enters actual delay")
        .expect("step update");
    assert_eq!((first.step_id, first.state), (delay_id, StepState::Running));
    runtime
        .publish_registry(registry.clone())
        .expect("publish same definition");
    assert!(!task.is_finished());
    registry
        .install(
            workflow_preview(
                PACKAGE,
                vec![step(WorkflowAction::Uppercase {
                    text: TextBinding::Input,
                })],
            ),
            "replacement".into(),
            true,
        )
        .expect("replace disabled base");
    runtime
        .publish_registry(registry.clone())
        .expect("publish replacement");
    let result = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("replacement cancels waiting step")
        .expect("trial task")
        .expect("result");
    assert_eq!(result.status, WorkflowRunStatus::Cancelled);
    assert_eq!(result.steps[&delay_id], StepState::Cancelled);
    assert_eq!(result.steps[&copy_id], StepState::Pending);
    assert!(matches!(
        runtime
            .run_workflow_draft(
                draft_identity(),
                definition(vec![step(WorkflowAction::Copy {
                    text: TextBinding::Input
                })]),
                SOURCE.into(),
                None,
                Some(base),
                cancellation,
                |_| {},
            )
            .await,
        Err(RuntimeError::Stale)
    ));
    assert!(adapter.calls().is_empty());
    assert_eq!(runtime.snapshot().expect("registry"), registry);
}

#[tokio::test]
async fn draft_derived_requires_source_and_compares_against_live_text_not_override() {
    let adapter = Adapter::new(None);
    let runtime =
        ExtensionRuntime::new(PackageRegistry::default(), PathBuf::new(), adapter.clone());
    let (_cancel, cancellation) = watch::channel(false);
    let derive = step(WorkflowAction::DerivedHistory {
        text: TextBinding::Input,
    });
    let result = runtime
        .run_workflow_draft(
            draft_identity(),
            definition(vec![derive.clone()]),
            TRIMMED.into(),
            None,
            None,
            cancellation.clone(),
            |_| {},
        )
        .await
        .expect("runtime reports effect failure");
    assert_eq!(result.status, WorkflowRunStatus::Failed);
    assert_eq!(
        result.error.expect("effect error").code,
        WorkflowErrorCode::Effect(WorkflowEffectErrorCode::SourceUnavailable)
    );
    assert!(result.receipts.is_empty() && adapter.calls().is_empty());

    let trial = draft_identity();
    let result = runtime
        .run_workflow_draft(
            trial.clone(),
            definition(vec![derive]),
            TRIMMED.into(),
            Some(41),
            None,
            cancellation.clone(),
            |_| {},
        )
        .await
        .expect("trial with an override");
    assert_eq!(result.status, WorkflowRunStatus::Completed);
    assert_eq!(
        result.receipts[0].receipt,
        WorkflowReceipt::Committed { item_id: 92 }
    );
    let unchanged = step(WorkflowAction::DerivedHistory {
        text: TextBinding::Literal {
            value: SOURCE.into(),
        },
    });
    let result = runtime
        .run_workflow_draft(
            trial.clone(),
            definition(vec![unchanged]),
            TRIMMED.into(),
            Some(41),
            None,
            cancellation,
            |_| {},
        )
        .await
        .expect("trial whose output equals the actual source");
    assert_eq!(result.status, WorkflowRunStatus::Completed);
    assert_eq!(result.receipts[0].receipt, WorkflowReceipt::NoChange);
    let calls = adapter.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].method, "clipboard.get");
    assert_eq!(calls[1].method, "clipboard.create_derived");
    assert_eq!(calls[1].params, json!({"source_item_id":41,"text":TRIMMED}));
    assert_eq!(calls[2].method, "clipboard.get");
    for call in calls {
        assert_eq!(call.identity, trial);
        assert_eq!(call.causality.root_id, trial.correlation_id);
        assert_eq!(
            call.causality.handlers,
            [format!("{}/trial", trial.package_id)]
        );
    }
    assert!(runtime.snapshot().expect("registry").packages.is_empty());
}

#[tokio::test]
async fn deleted_saved_source_never_returns_no_change_even_when_text_matches_input() {
    let mut registry = PackageRegistry::default();
    install_workflow(
        &mut registry,
        PACKAGE,
        vec![step(WorkflowAction::DerivedHistory {
            text: TextBinding::Input,
        })],
    );
    registry
        .set_enabled(PACKAGE, true, &[])
        .expect("enable workflow");
    let adapter = Adapter::with_source(None, false);
    let runtime = ExtensionRuntime::new(registry, PathBuf::new(), adapter.clone());
    let (_cancel, cancellation) = watch::channel(false);
    let outcome = runtime
        .invoke(request(PACKAGE, cancellation))
        .await
        .expect("effect failure outcome");
    assert_eq!(outcome.status, "error");
    assert_eq!(outcome.value["no_change_count"], 0);
    assert_eq!(outcome.value["committed_item_ids"], json!([]));
    assert!(
        outcome.value["message"]
            .as_str()
            .expect("failure text")
            .contains("source item is no longer available")
    );
    let calls = adapter.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].method, "clipboard.get");
}

#[tokio::test]
async fn draft_stop_and_shutdown_preserve_native_receipt_and_skip_following_step() {
    for shutdown in [false, true] {
        let adapter = Adapter::new(Some("common.copy"));
        let runtime =
            ExtensionRuntime::new(PackageRegistry::default(), PathBuf::new(), adapter.clone());
        let (cancel, cancellation) = watch::channel(false);
        let copy = step(WorkflowAction::Copy {
            text: TextBinding::Input,
        });
        let copy_id = copy.id;
        let next = step(WorkflowAction::Notify {
            level: NotificationLevel::Info,
            title: "Done".into(),
            message: TextBinding::Input,
        });
        let next_id = next.id;
        let (progress, mut updates) = tokio::sync::mpsc::channel(8);
        let active_runtime = runtime.clone();
        let task = tokio::spawn(async move {
            active_runtime
                .run_workflow_draft(
                    draft_identity(),
                    definition(vec![copy, next]),
                    SOURCE.into(),
                    None,
                    None,
                    cancellation,
                    move |step| {
                        let _ = progress.try_send(step);
                    },
                )
                .await
        });
        adapter.wait_for_calls(1).await;
        if shutdown {
            runtime.shutdown();
        } else {
            cancel.send(true).expect("stop trial");
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let step = updates.recv().await.expect("in-flight progress");
                assert_eq!(step.step_id, copy_id);
                if step.state == StepState::CleanupPending {
                    break;
                }
            }
        })
        .await
        .expect("trial still owns native effect cleanup");
        assert!(!task.is_finished());
        adapter.release.add_permits(1);
        let result = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("native fixture completes")
            .expect("trial task")
            .expect("full result");
        assert_eq!(result.status, WorkflowRunStatus::Cancelled);
        assert_eq!(result.receipts.len(), 1);
        assert_eq!(result.receipts[0].step_id, copy_id);
        assert_eq!(result.receipts[0].receipt, WorkflowReceipt::Applied);
        assert_eq!(result.outputs[&copy_id], SOURCE);
        assert_eq!(result.steps[&next_id], StepState::Pending);
        assert_eq!(adapter.calls().len(), 1);
    }
}

#[test]
fn tools_workflow_is_admitted_without_a_script_runtime() {
    let preview = ImportPreview::from_json(
        &serde_json::to_vec(&json!({
            "schema_version":1,"id":"fixture.tools","name":"Tools","version":"1",
            "handlers":[{"id":"run","title":"Run","feature":"tools","entry":"action",
                "action":{"type":"workflow","definition":WorkflowDefinition::default()}}]
        }))
        .expect("manifest bytes"),
    );
    assert!(
        preview.is_ok(),
        "tools/action must admit a built-in workflow: {preview:?}"
    );
}

#[tokio::test]
async fn typed_host_queries_operations_and_native_failures_share_saved_runtime_identity() {
    use nxtools_extensions::workflow::{
        FailurePolicy, WorkflowDownloadOperation, WorkflowInput, WorkflowOutput, WorkflowRole,
    };
    struct TypedAdapter {
        calls: Mutex<Vec<(String, Value)>>,
        bad_receipt: bool,
    }
    impl FeatureAdapter for TypedAdapter {
        fn describe(&self) -> Value {
            json!({})
        }
        fn call<'a>(
            &'a self,
            context: &'a HostContext,
            method: &'a str,
            params: Value,
        ) -> HostFuture<'a> {
            Box::pin(async move {
                assert_eq!((&*context.feature, &*context.entry), ("tools", "action"));
                assert_eq!(context.causality.handlers, ["fixture.typed/run"]);
                self.calls
                    .lock()
                    .expect("calls")
                    .push((method.into(), params.clone()));
                let value = match method {
                    "downloads.get" => {
                        json!({"task_id":Uuid::from_u128(9),"status":"paused","request":{"source_url":"https://fixture.test","save_directory":"fixture","file_name":null}})
                    }
                    "downloads.pause" => {
                        if self.bad_receipt {
                            json!({"outcome":"rejected"})
                        } else {
                            json!({"request_id":context.identity.correlation_id,"outcome":"accepted","data":{"task_id":Uuid::from_u128(9)}})
                        }
                    }
                    "common.copy" => {
                        return HostReply {
                            success: false,
                            value: json!({"code":"native_failed","native_error_code":5}),
                        };
                    }
                    "common.open" | "common.program" => Value::Null,
                    _ => panic!("unexpected typed host call"),
                };
                HostReply {
                    success: true,
                    value,
                }
            })
        }
    }
    for bad_receipt in [false, true] {
        let task = TextBinding::Literal {
            value: Uuid::from_u128(9).to_string(),
        };
        let read = step(WorkflowAction::ReadDownload {
            task_id: task.clone(),
        });
        let mut native = step(WorkflowAction::Copy {
            text: TextBinding::Literal {
                value: "fixture".into(),
            },
        });
        native.failure_policy = FailurePolicy::Continue;
        let definition = WorkflowDefinition {
            steps: vec![
                read.clone(),
                step(WorkflowAction::DownloadOperation {
                    task_id: task,
                    operation: WorkflowDownloadOperation::Pause,
                }),
                step(WorkflowAction::Open {
                    target: TextBinding::StepOutput {
                        step_id: read.id,
                        output: WorkflowOutput::SourceUrl,
                    },
                }),
                native,
                step(WorkflowAction::Program {
                    executable: TextBinding::Literal {
                        value: "fixture.exe".into(),
                    },
                    arguments: vec!["arg".into()],
                    working_directory: String::new(),
                }),
            ],
            ..Default::default()
        };
        let preview=ImportPreview::from_json(&serde_json::to_vec(&json!({"schema_version":1,"id":"fixture.typed","name":"Typed","version":"1","handlers":[{"id":"run","title":"Run","feature":"tools","entry":"action","action":{"type":"workflow","definition":definition}}]})).expect("manifest")).expect("valid manifest");
        let mut registry = PackageRegistry::default();
        registry
            .install(preview, "fixture".into(), false)
            .expect("install");
        registry
            .set_enabled("fixture.typed", true, &[])
            .expect("enable");
        let hash = registry.packages[0].content_hash.clone();
        let adapter = Arc::new(TypedAdapter {
            calls: Mutex::new(vec![]),
            bad_receipt,
        });
        let runtime = ExtensionRuntime::new(registry, PathBuf::new(), adapter.clone());
        let root = Uuid::new_v4();
        let request = InvokeRequest {
            package_id: "fixture.typed".into(),
            handler_id: "run".into(),
            correlation_id: root,
            generation: 1,
            context: Value::Null,
            causality: Causality::root(root),
            cancellation: watch::channel(false).1,
            batches: None,
        };
        let outcome = runtime
            .invoke_current_workflow_with_context(
                request,
                &hash,
                WorkflowInput::from_host(WorkflowRole::ToolsAction, &json!({"input":"fixture"}))
                    .expect("input"),
            )
            .await
            .expect("typed invocation");
        assert_eq!(outcome.status, "error");
        assert_eq!(outcome.value["success"], false);
        let calls = adapter.calls.lock().expect("calls");
        assert_eq!(calls[0].0, "downloads.get");
        assert_eq!(calls[0].1, json!({"task_id":Uuid::from_u128(9)}));
        if bad_receipt {
            assert_eq!(calls.len(), 2);
            assert_eq!(outcome.value["accepted_count"], 0);
            assert_eq!(outcome.value["completed_with_failures"], false);
        } else {
            assert_eq!(calls.len(), 5);
            assert_eq!(outcome.value["accepted_count"], 1);
            assert_eq!(outcome.value["applied_count"], 2);
            assert_eq!(outcome.value["completed_with_failures"], true);
            assert_eq!(outcome.value["native_error_code"], 5);
            assert_eq!(calls[2].1, json!({"target":"https://fixture.test"}));
        }
    }
}

#[tokio::test]
async fn stopped_typed_query_keeps_native_failure_metadata_without_publishing_read_output() {
    use nxtools_extensions::workflow::{FailurePolicy, WorkflowInput, WorkflowRole};
    struct FailedRead {
        started: Notify,
        release: Semaphore,
    }
    impl FeatureAdapter for FailedRead {
        fn describe(&self) -> Value {
            json!({})
        }
        fn call<'a>(&'a self, _: &'a HostContext, method: &'a str, _: Value) -> HostFuture<'a> {
            Box::pin(async move {
                assert_eq!(method, "downloads.get");
                self.started.notify_one();
                self.release.acquire().await.expect("release").forget();
                HostReply {
                    success: false,
                    value: json!({"code":"native_failed","native_error_code":5}),
                }
            })
        }
    }
    let adapter = Arc::new(FailedRead {
        started: Notify::new(),
        release: Semaphore::new(0),
    });
    let runtime =
        ExtensionRuntime::new(PackageRegistry::default(), PathBuf::new(), adapter.clone());
    let mut read = step(WorkflowAction::ReadDownload {
        task_id: TextBinding::Literal {
            value: Uuid::from_u128(9).to_string(),
        },
    });
    read.failure_policy = FailurePolicy::Continue;
    let read_id = read.id;
    let (stop, cancel) = watch::channel(false);
    let input = WorkflowInput::from_host(WorkflowRole::ToolsAction, &json!({"input":"fixture"}))
        .expect("input");
    let run = tokio::spawn(async move {
        runtime
            .run_workflow_draft_with_context(
                draft_identity(),
                definition(vec![read]),
                input,
                None,
                cancel,
                |_| {},
            )
            .await
    });
    adapter.started.notified().await;
    stop.send(true).expect("stop");
    adapter.release.add_permits(1);
    let result = run.await.expect("task").expect("result");
    assert_eq!(result.status, WorkflowRunStatus::Cancelled);
    assert_eq!(
        result.error.expect("native failure preserved").native_code,
        Some(5)
    );
    assert!(!result.field_outputs.contains_key(&read_id));
}
