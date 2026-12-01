use nxtools_extensions::{workflow::*, *};
use serde_json::json;
use std::{collections::BTreeMap, path::PathBuf, sync::Mutex};
use tokio::sync::watch;
use uuid::Uuid;

fn step(action: WorkflowAction) -> WorkflowStep {
    WorkflowStep {
        id: Uuid::new_v4(),
        name: "Step".into(),
        comment: String::new(),
        enabled: true,
        post_delay_ms: 0,
        action,
        outputs: vec![],
        failure_policy: FailurePolicy::Stop,
    }
}
fn literal(value: &str) -> TextBinding {
    TextBinding::Literal {
        value: value.into(),
    }
}
fn definition(steps: Vec<WorkflowStep>) -> WorkflowDefinition {
    WorkflowDefinition {
        steps,
        ..Default::default()
    }
}
fn sample(role: WorkflowRole) -> serde_json::Value {
    match role {
        WorkflowRole::ClipboardAction => {
            json!({"selection":{"item_id":41,"kind":"text","text":"  private-input  "}})
        }
        WorkflowRole::ClipboardCommitted => json!({"item_id":41,"kind":"text"}),
        WorkflowRole::DownloadResolve => {
            json!({"original_url":"https://origin.test/a","stage":0,"request":{"source_url":"https://current.test/a","save_directory":"fixture","headers":[{"name":"X-Token","value":"secret-value"}],"cookie":"secret-cookie","source_page":{"url":"https://page.test","title":"source title"}}})
        }
        WorkflowRole::DownloadAction => json!({"task_ids":[Uuid::from_u128(9)]}),
        WorkflowRole::DownloadCreated
        | WorkflowRole::DownloadCompleted
        | WorkflowRole::DownloadFailed => {
            json!({"task_id":Uuid::from_u128(9),"status":"completed","generation":5,"sequence":12})
        }
        WorkflowRole::QuickLaunchCommand | WorkflowRole::QuickLaunchProvider => {
            json!({"query":"private-query","keyword":true})
        }
        WorkflowRole::ToolsAction => json!({"input":"manual-text"}),
    }
}
fn role_definition(role: WorkflowRole) -> WorkflowDefinition {
    let result = match role {
        WorkflowRole::DownloadResolve => WorkflowResultBinding::Resolve {
            handled: None,
            url: TextBinding::Context {
                field: ContextField::DownloadCurrentUrl,
            },
            file_name: None,
            context: None,
            valid_for_ms: None,
        },
        WorkflowRole::QuickLaunchCommand | WorkflowRole::QuickLaunchProvider => {
            WorkflowResultBinding::Candidates {
                items: vec![WorkflowCandidate {
                    when: None,
                    id: "candidate".into(),
                    title: TextBinding::Context {
                        field: ContextField::Query,
                    },
                    subtitle: literal("subtitle"),
                    action: WorkflowCandidateAction::Open {
                        target: literal("https://example.test"),
                    },
                }],
            }
        }
        _ => WorkflowResultBinding::Action,
    };
    WorkflowDefinition {
        result,
        ..Default::default()
    }
}
#[derive(Default)]
struct Effects {
    effects: Mutex<Vec<WorkflowEffect>>,
    operations: Mutex<Vec<WorkflowHostOperation>>,
}
impl WorkflowEffects for Effects {
    fn apply(&self, effect: WorkflowEffect) -> WorkflowEffectFuture<'_> {
        Box::pin(async move {
            self.effects.lock().expect("effects").push(effect);
            Ok(WorkflowReceipt::Applied)
        })
    }
    fn read_clipboard_item(&self, item_id: i64) -> WorkflowHostFuture<'_, WorkflowClipboardItem> {
        Box::pin(async move {
            Ok(WorkflowClipboardItem {
                item_id,
                content: WorkflowClipboardContent::Text {
                    text: "live-record".into(),
                },
            })
        })
    }
    fn read_download_task(&self, task_id: Uuid) -> WorkflowHostFuture<'_, WorkflowDownloadTask> {
        Box::pin(async move {
            Ok(WorkflowDownloadTask {
                task_id,
                status: "paused".into(),
                source_url: "https://request.test".into(),
                file_name: None,
                save_directory: "fixture".into(),
            })
        })
    }
    fn operate(&self, operation: WorkflowHostOperation) -> WorkflowEffectFuture<'_> {
        Box::pin(async move {
            self.operations.lock().expect("operations").push(operation);
            Ok(WorkflowReceipt::Accepted)
        })
    }
}
async fn run(
    definition: &WorkflowDefinition,
    role: WorkflowRole,
    effects: &dyn WorkflowEffects,
) -> WorkflowRunResult {
    definition
        .compile_for(role)
        .expect("compile")
        .run_with_context(
            &WorkflowInput::from_host(role, &sample(role)).expect("input"),
            effects,
            watch::channel(false).1,
            |_| {},
        )
        .await
}

#[tokio::test]
async fn all_ten_roles_compile_import_and_run_through_existing_runtime_without_script_identity() {
    struct NoCalls;
    impl FeatureAdapter for NoCalls {
        fn describe(&self) -> serde_json::Value {
            json!({})
        }
        fn call<'a>(
            &'a self,
            _: &'a HostContext,
            _: &'a str,
            _: serde_json::Value,
        ) -> HostFuture<'a> {
            Box::pin(async { panic!("calculation must not call the host") })
        }
    }
    for role in WorkflowRole::ALL {
        let (feature, entry) = role.entry();
        let definition = role_definition(role);
        let preview=ImportPreview::from_json(&serde_json::to_vec(&json!({"schema_version":1,"id":"fixture.roles","name":"Roles","version":"1","handlers":[{"id":"run","title":"Run","feature":feature,"entry":entry,"keywords":if role==WorkflowRole::QuickLaunchCommand {vec!["fixture"]} else {vec![]},"action":{"type":"workflow","definition":definition}}]})).expect("manifest")).expect("role admitted");
        let mut registry = PackageRegistry::default();
        registry
            .install(preview, "fixture".into(), false)
            .expect("install");
        registry
            .set_enabled("fixture.roles", true, &[])
            .expect("enable");
        let hash = registry.packages[0].content_hash.clone();
        let runtime = ExtensionRuntime::new(registry, PathBuf::new(), std::sync::Arc::new(NoCalls));
        let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
        let root = Uuid::new_v4();
        let result = runtime
            .invoke_current_workflow_with_context(
                InvokeRequest {
                    package_id: "fixture.roles".into(),
                    handler_id: "run".into(),
                    correlation_id: root,
                    generation: 7,
                    context: serde_json::Value::Null,
                    causality: Causality::root(root),
                    cancellation: watch::channel(false).1,
                    batches: Some(sender),
                },
                &hash,
                WorkflowInput::from_host(role, &sample(role)).expect("typed input"),
            )
            .await
            .expect("no-runtime invocation");
        assert_eq!(result.identity.content_hash, hash);
        if role == WorkflowRole::DownloadResolve {
            assert_eq!(result.status, "handled");
            assert_eq!(result.value["url"], "https://current.test/a");
            assert!(result.value.get("context").is_none());
        } else {
            assert_eq!(result.status, "success");
        }
        if matches!(
            role,
            WorkflowRole::QuickLaunchCommand | WorkflowRole::QuickLaunchProvider
        ) {
            let (identity, notice) = receiver.recv().await.expect("candidate batch");
            assert_eq!(identity, result.identity);
            let InvocationNotice::ResultBatch { items, .. } = notice else {
                panic!("typed batch")
            };
            assert_eq!(items[0].title, "private-query");
            assert!(matches!(&items[0].action, ExtensionEffect::Open { .. }));
        }
    }
}

#[test]
fn schema_and_compile_reject_cross_role_and_wrong_types_without_rewriting_definition() {
    let definition = definition(vec![step(WorkflowAction::Trim {
        text: TextBinding::Context {
            field: ContextField::Query,
        },
    })]);
    let original = definition.clone();
    assert_eq!(
        definition.compile().expect_err("wrong role").code,
        WorkflowErrorCode::IncompatibleContext
    );
    assert_eq!(definition, original);
    let wrong = definition.clone();
    let mut wrong = WorkflowDefinition {
        result: WorkflowResultBinding::Candidates { items: vec![] },
        ..wrong
    };
    wrong.steps[0].action = WorkflowAction::Trim {
        text: TextBinding::Context {
            field: ContextField::KeywordMode,
        },
    };
    assert_eq!(
        wrong
            .compile_for(WorkflowRole::QuickLaunchProvider)
            .expect_err("wrong type")
            .code,
        WorkflowErrorCode::VariableTypeMismatch
    );
    for role in [
        WorkflowRole::DownloadResolve,
        WorkflowRole::QuickLaunchCommand,
        WorkflowRole::QuickLaunchProvider,
    ] {
        let mut bad = role_definition(role);
        bad.steps.push(step(WorkflowAction::Copy {
            text: literal("not during calculation"),
        }));
        assert_eq!(
            bad.compile_for(role).expect_err("effects forbidden").code,
            WorkflowErrorCode::IncompatibleAction
        );
    }
    assert_eq!(context_schema(WorkflowRole::ClipboardCommitted).len(), 2);
    assert!(
        !context_schema(WorkflowRole::DownloadCompleted)
            .iter()
            .any(|field| field.field == ContextField::DownloadCurrentUrl)
    );
}

#[tokio::test]
async fn direct_typed_step_fields_and_missing_optional_are_truthful() {
    let read = step(WorkflowAction::ReadDownload {
        task_id: TextBinding::Context {
            field: ContextField::DownloadTaskId,
        },
    });
    let mut consumer = step(WorkflowAction::Trim {
        text: TextBinding::StepOutput {
            step_id: read.id,
            output: WorkflowOutput::FileName,
        },
    });
    consumer.failure_policy = FailurePolicy::Continue;
    let result = run(
        &definition(vec![read, consumer.clone()]),
        WorkflowRole::DownloadCompleted,
        &Effects::default(),
    )
    .await;
    assert_eq!(result.status, WorkflowRunStatus::CompletedWithFailures);
    assert_eq!(result.failures[0].code, WorkflowErrorCode::MissingOutput);
    assert_eq!(result.steps[&consumer.id], StepState::Failed);
    let missing = definition(vec![step(WorkflowAction::Trim {
        text: TextBinding::Context {
            field: ContextField::DownloadFileName,
        },
    })]);
    // Optional absent is not an empty text fallback.
    let mut missing = missing;
    missing.result = WorkflowResultBinding::NotHandled;
    assert_eq!(
        run(&missing, WorkflowRole::DownloadResolve, &Effects::default())
            .await
            .error
            .expect("missing")
            .code,
        WorkflowErrorCode::MissingContext
    );
}

#[tokio::test]
async fn continued_failures_publish_false_and_error_without_stale_content_and_default_stop_stops() {
    let failing = step(WorkflowAction::UrlDecode {
        text: literal("%XY"),
    });
    let after = step(WorkflowAction::Trim {
        text: TextBinding::StepOutput {
            step_id: failing.id,
            output: WorkflowOutput::ErrorMessage,
        },
    });
    let mut definition = definition(vec![failing.clone(), after.clone()]);
    let stopped = definition
        .compile()
        .expect("compile")
        .run(
            "input",
            &Effects::default(),
            watch::channel(false).1,
            |_| {},
        )
        .await;
    assert_eq!(stopped.status, WorkflowRunStatus::Failed);
    assert_eq!(stopped.steps[&after.id], StepState::Pending);
    definition.steps[0].failure_policy = FailurePolicy::Continue;
    let flag = step(WorkflowAction::IfValue {
        binding: ValueBinding::StepOutput {
            step_id: failing.id,
            output: WorkflowOutput::Success,
        },
        equals: WorkflowValue::Boolean(false),
    });
    definition.steps.insert(1, flag);
    definition.steps.push(step(WorkflowAction::EndIf {}));
    let result = definition
        .compile()
        .expect("compile")
        .run(
            "input",
            &Effects::default(),
            watch::channel(false).1,
            |_| {},
        )
        .await;
    assert_eq!(result.status, WorkflowRunStatus::CompletedWithFailures);
    assert_eq!(result.steps[&after.id], StepState::Completed);
    assert_eq!(
        result.field_outputs[&failing.id][&WorkflowOutput::Success],
        WorkflowValue::Boolean(false)
    );
    assert!(!result.field_outputs[&failing.id].contains_key(&WorkflowOutput::Content));
    assert_eq!(result.failures.len(), 1);
}

#[tokio::test]
async fn direct_lists_and_host_reads_use_exact_snapshot_ids_and_real_acceptance_receipts() {
    let read = step(WorkflowAction::ReadClipboard {
        item_id: ValueBinding::Context {
            field: ContextField::ClipboardItemId,
        },
    });
    let copy = step(WorkflowAction::Copy {
        text: TextBinding::StepOutput {
            step_id: read.id,
            output: WorkflowOutput::Content,
        },
    });
    let effects = Effects::default();
    let result = run(
        &definition(vec![read, copy]),
        WorkflowRole::ClipboardCommitted,
        &effects,
    )
    .await;
    assert_eq!(result.status, WorkflowRunStatus::Completed);
    assert_eq!(
        effects.effects.lock().expect("effects")[0],
        WorkflowEffect::Copy {
            text: "live-record".into()
        }
    );
    let joined = step(WorkflowAction::JoinValues {
        items: ValueBinding::Context {
            field: ContextField::DownloadTaskIds,
        },
        separator: ",".into(),
    });
    let operation = step(WorkflowAction::DownloadOperation {
        task_id: TextBinding::StepOutput {
            step_id: joined.id,
            output: WorkflowOutput::Content,
        },
        operation: WorkflowDownloadOperation::Pause,
    });
    let result = run(
        &definition(vec![joined, operation]),
        WorkflowRole::DownloadAction,
        &effects,
    )
    .await;
    assert_eq!(result.status, WorkflowRunStatus::Completed);
    assert_eq!(result.receipts[0].receipt, WorkflowReceipt::Accepted);
    assert_eq!(
        effects.operations.lock().expect("operations")[0],
        WorkflowHostOperation::Download {
            task_id: Uuid::from_u128(9),
            operation: WorkflowDownloadOperation::Pause
        }
    );
}

#[tokio::test]
async fn branch_skips_and_loop_reentry_clear_specific_step_outputs_and_each_run_reinitializes() {
    let gate = Uuid::new_v4();
    let producer = step(WorkflowAction::Trim {
        text: literal("only first iteration"),
    });
    let consumer = step(WorkflowAction::Trim {
        text: TextBinding::StepOutput {
            step_id: producer.id,
            output: WorkflowOutput::Content,
        },
    });
    let mut definition = definition(vec![
        step(WorkflowAction::Repeat { count: 2 }),
        step(WorkflowAction::IfVariable {
            variable_id: gate,
            equals: WorkflowValue::Boolean(true),
        }),
        producer.clone(),
        step(WorkflowAction::EndIf {}),
        step(WorkflowAction::SetVariable {
            variable_id: gate,
            value: WorkflowValue::Boolean(false),
        }),
        consumer.clone(),
        step(WorkflowAction::EndRepeat {}),
    ]);
    definition.variables.push(WorkflowVariable {
        id: gate,
        name: "gate".into(),
        default: WorkflowValue::Boolean(true),
    });
    let plan = definition.compile().expect("compile");
    for _ in 0..2 {
        let result = plan
            .run(
                "input",
                &Effects::default(),
                watch::channel(false).1,
                |_| {},
            )
            .await;
        assert_eq!(
            result.error.expect("no stale output").code,
            WorkflowErrorCode::ProducerNotExecuted
        );
        assert!(!result.field_outputs.contains_key(&producer.id));
    }
}

#[test]
fn direct_output_copy_remaps_text_and_typed_bindings_and_result_edits_undo() {
    let producer = step(WorkflowAction::Split {
        text: literal("a,b"),
        separator: ",".into(),
    });
    let text = step(WorkflowAction::Trim {
        text: TextBinding::StepOutput {
            step_id: producer.id,
            output: WorkflowOutput::ErrorMessage,
        },
    });
    let items = step(WorkflowAction::JoinValues {
        items: ValueBinding::StepOutput {
            step_id: producer.id,
            output: WorkflowOutput::Items,
        },
        separator: "-".into(),
    });
    let mut draft = WorkflowDraft::new(definition(vec![
        producer.clone(),
        text.clone(),
        items.clone(),
    ]));
    draft.set_selection(vec![producer.id, text.id, items.id]);
    let ids = draft.duplicate_selection().expect("duplicate");
    assert!(
        matches!(draft.definition().steps[4].action.binding().expect("text").1,TextBinding::StepOutput {step_id,..} if *step_id==ids[0])
    );
    assert!(
        matches!(draft.definition().steps[5].action.value_binding(),Some(ValueBinding::StepOutput {step_id,..}) if *step_id==ids[0])
    );
    assert!(draft.set_result(WorkflowResultBinding::NotHandled));
    assert!(draft.undo());
    assert!(draft.definition().result.is_action());
    assert!(draft.redo());
    assert_eq!(draft.definition().result, WorkflowResultBinding::NotHandled);
}

#[test]
fn old_wire_is_exact_and_all_new_public_payload_debug_is_redacted() {
    let old = json!({"version":1,"steps":[{"id":Uuid::from_u128(1),"name":"secret-name","comment":"secret-comment","enabled":true,"post_delay_ms":0,"action":{"kind":"trim","text":{"source":"input"}}}]});
    let definition: WorkflowDefinition = serde_json::from_value(old.clone()).expect("legacy");
    assert_eq!(serde_json::to_value(&definition).expect("roundtrip"), old);
    let input = WorkflowInput::from_host(
        WorkflowRole::DownloadResolve,
        &sample(WorkflowRole::DownloadResolve),
    )
    .expect("context");
    let values = [
        format!("{definition:?}"),
        format!("{:?}", WorkflowValue::Text("secret-value".into())),
        format!("{input:?}"),
        format!(
            "{:?}",
            WorkflowEffect::Copy {
                text: "secret-value".into()
            }
        ),
        format!(
            "{:?}",
            role_definition(WorkflowRole::QuickLaunchProvider).result
        ),
    ];
    for debug in values {
        for secret in [
            "secret-name",
            "secret-comment",
            "secret-value",
            "secret-cookie",
            "current.test",
            "private-query",
        ] {
            assert!(!debug.contains(secret), "payload leak: {debug}");
        }
    }
}

#[tokio::test]
async fn invalid_resolver_output_is_not_handled_and_never_runs_effects() {
    let mut definition = role_definition(WorkflowRole::DownloadResolve);
    definition.result = WorkflowResultBinding::Resolve {
        handled: None,
        url: literal("file:///fixture"),
        file_name: None,
        context: None,
        valid_for_ms: None,
    };
    let effects = Effects::default();
    let result = run(&definition, WorkflowRole::DownloadResolve, &effects).await;
    assert_eq!(result.status, WorkflowRunStatus::Failed);
    assert!(result.outcome.is_none());
    assert!(effects.effects.lock().expect("effects").is_empty());
    definition.result = WorkflowResultBinding::NotHandled;
    assert_eq!(
        run(&definition, WorkflowRole::DownloadResolve, &effects)
            .await
            .outcome,
        Some(WorkflowOutcome::NotHandled)
    );
}

#[test]
fn typed_input_rejects_mistyped_optional_and_incompatible_fields() {
    let mut context = sample(WorkflowRole::DownloadResolve);
    context["request"]["file_name"] = json!(42);
    assert!(WorkflowInput::from_host(WorkflowRole::DownloadResolve, &context).is_err());
    let mut input = WorkflowInput::legacy("input", None);
    input.fields.insert(
        ContextField::Query,
        WorkflowValue::Text("other entry".into()),
    );
    assert_eq!(
        input.validate().expect_err("incompatible").code,
        WorkflowErrorCode::IncompatibleContext
    );
    let input = WorkflowInput {
        role: WorkflowRole::ToolsAction,
        source: WorkflowInputSource::Manual,
        text: "input".into(),
        fields: BTreeMap::new(),
    };
    assert_eq!(
        input.validate().expect_err("missing").code,
        WorkflowErrorCode::MissingContext
    );
}

#[tokio::test]
async fn resolver_can_explicitly_decline_without_reading_a_missing_url_binding() {
    let definition:WorkflowDefinition=serde_json::from_value(json!({"version":1,"steps":[],"result":{"kind":"resolve","handled":{"source":"literal","value":{"type":"boolean","value":false}},"url":{"source":"context","field":"download_file_name"}}})).expect("typed conditional resolver");
    let result = run(
        &definition,
        WorkflowRole::DownloadResolve,
        &Effects::default(),
    )
    .await;
    assert_eq!(result.status, WorkflowRunStatus::Completed);
    assert_eq!(result.outcome, Some(WorkflowOutcome::NotHandled));
}

#[tokio::test]
async fn typed_draft_stop_retires_late_read_even_with_continue_and_preserves_applied_write() {
    use std::sync::Arc;
    use tokio::sync::{Notify, Semaphore};
    struct Blocked {
        started: Notify,
        release: Semaphore,
    }
    impl WorkflowEffects for Blocked {
        fn apply(&self, _: WorkflowEffect) -> WorkflowEffectFuture<'_> {
            Box::pin(async { Ok(WorkflowReceipt::Applied) })
        }
        fn read_download_task(
            &self,
            task_id: Uuid,
        ) -> WorkflowHostFuture<'_, WorkflowDownloadTask> {
            Box::pin(async move {
                self.started.notify_one();
                self.release.acquire().await.expect("release").forget();
                Ok(WorkflowDownloadTask {
                    task_id,
                    status: "completed".into(),
                    source_url: "https://late.test".into(),
                    file_name: None,
                    save_directory: "fixture".into(),
                })
            })
        }
    }
    let effects = Arc::new(Blocked {
        started: Notify::new(),
        release: Semaphore::new(0),
    });
    let write = step(WorkflowAction::Copy {
        text: literal("already applied"),
    });
    let mut read = step(WorkflowAction::ReadDownload {
        task_id: TextBinding::Context {
            field: ContextField::DownloadTaskId,
        },
    });
    read.failure_policy = FailurePolicy::Continue;
    let read_id = read.id;
    let plan = definition(vec![
        write,
        read,
        step(WorkflowAction::Copy {
            text: literal("must not execute"),
        }),
    ])
    .compile_for(WorkflowRole::DownloadCompleted)
    .expect("plan");
    let input = WorkflowInput::from_host(
        WorkflowRole::DownloadCompleted,
        &sample(WorkflowRole::DownloadCompleted),
    )
    .expect("input");
    let (stop, cancel) = watch::channel(false);
    let active = effects.clone();
    let run = tokio::spawn(async move {
        plan.run_with_context(&input, active.as_ref(), cancel, |_| {})
            .await
    });
    effects.started.notified().await;
    stop.send(true).expect("Stop");
    assert!(!run.is_finished());
    effects.release.add_permits(1);
    let result = run.await.expect("run");
    assert_eq!(result.status, WorkflowRunStatus::Cancelled);
    assert!(!result.field_outputs.contains_key(&read_id));
    assert!(result.outcome.is_none());
    assert_eq!(result.receipts.len(), 1);
    assert_eq!(result.receipts[0].receipt, WorkflowReceipt::Applied);
}

#[tokio::test]
async fn continued_native_failure_retains_native_code_and_runs_following_step() {
    struct NativeFailure;
    impl WorkflowEffects for NativeFailure {
        fn apply(&self, effect: WorkflowEffect) -> WorkflowEffectFuture<'_> {
            Box::pin(async move {
                if matches!(effect, WorkflowEffect::Copy { .. }) {
                    Err(WorkflowEffectError {
                        code: WorkflowEffectErrorCode::NativeFailed,
                        native_code: Some(5),
                    })
                } else {
                    Ok(WorkflowReceipt::Applied)
                }
            })
        }
    }
    let mut failing = step(WorkflowAction::Copy {
        text: literal("fixture"),
    });
    failing.failure_policy = FailurePolicy::Continue;
    let after = step(WorkflowAction::Notify {
        level: NotificationLevel::Error,
        title: "Failure".into(),
        message: TextBinding::StepOutput {
            step_id: failing.id,
            output: WorkflowOutput::ErrorMessage,
        },
    });
    let result = definition(vec![failing, after.clone()])
        .compile()
        .expect("plan")
        .run("input", &NativeFailure, watch::channel(false).1, |_| {})
        .await;
    assert_eq!(result.status, WorkflowRunStatus::CompletedWithFailures);
    assert_eq!(result.failures[0].native_code, Some(5));
    assert_eq!(result.steps[&after.id], StepState::Completed);
    assert_eq!(result.receipts.len(), 1);
}

#[tokio::test]
async fn false_candidate_condition_skips_payload_bindings_and_preserves_activation_separation() {
    let producer = step(WorkflowAction::Trim {
        text: literal("not published"),
    });
    let mut definition = role_definition(WorkflowRole::QuickLaunchProvider);
    definition.steps = vec![
        step(WorkflowAction::If {
            text: literal("a"),
            comparison: TextComparison::Equals,
            value: "b".into(),
        }),
        producer.clone(),
        step(WorkflowAction::EndIf {}),
    ];
    let WorkflowResultBinding::Candidates { items } = &mut definition.result else {
        panic!("candidates")
    };
    items[0].when = Some(ValueBinding::Literal {
        value: WorkflowValue::Boolean(false),
    });
    items[0].title = TextBinding::StepOutput {
        step_id: producer.id,
        output: WorkflowOutput::Content,
    };
    let effects = Effects::default();
    let result = run(&definition, WorkflowRole::QuickLaunchProvider, &effects).await;
    assert_eq!(result.status, WorkflowRunStatus::Completed);
    assert_eq!(result.outcome, Some(WorkflowOutcome::Candidates(vec![])));
    assert!(effects.effects.lock().expect("effects").is_empty());
}
