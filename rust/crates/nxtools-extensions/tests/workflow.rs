use nxtools_extensions::workflow::{
    MAX_STEPS, MAX_TEXT_BYTES, NotificationLevel, StepProgress, StepState, TextBinding,
    WORKFLOW_VERSION, WorkflowAction, WorkflowDefinition, WorkflowDraft, WorkflowEffect,
    WorkflowEffectError, WorkflowEffectErrorCode, WorkflowEffectFuture, WorkflowEffects,
    WorkflowErrorCode, WorkflowReceipt, WorkflowRunStatus, WorkflowStep,
};
use std::sync::Mutex;
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

fn definition(steps: Vec<WorkflowStep>) -> WorkflowDefinition {
    WorkflowDefinition {
        version: WORKFLOW_VERSION,
        steps,
        variables: Vec::new(),
        ..WorkflowDefinition::default()
    }
}

fn id(value: u128) -> Uuid {
    Uuid::from_u128(value)
}

fn step(value: u128, action: WorkflowAction) -> WorkflowStep {
    WorkflowStep {
        id: id(value),
        name: format!("step {value}"),
        comment: String::new(),
        enabled: true,
        post_delay_ms: 0,
        action,
        outputs: Vec::new(),
        failure_policy: Default::default(),
    }
}

fn literal(value: &str) -> TextBinding {
    TextBinding::Literal {
        value: value.into(),
    }
}

fn output(value: u128) -> TextBinding {
    TextBinding::Step { step_id: id(value) }
}

#[derive(Default)]
struct FakeEffects(Mutex<Vec<WorkflowEffect>>);

impl WorkflowEffects for FakeEffects {
    fn apply(&self, effect: WorkflowEffect) -> WorkflowEffectFuture<'_> {
        let receipt = match &effect {
            WorkflowEffect::DerivedHistory { .. } => WorkflowReceipt::Committed { item_id: 77 },
            _ => WorkflowReceipt::Applied,
        };
        self.0.lock().expect("effect calls").push(effect);
        Box::pin(async move { Ok(receipt) })
    }
}

#[test]
fn strict_wire_format_and_step_defaults() {
    let wire = serde_json::json!({
        "version": 1,
        "steps": [{
            "id": id(1), "name": "trim", "comment": "",
            "action": {"kind": "trim", "text": {"source": "input"}}
        }]
    });
    let decoded: WorkflowDefinition = serde_json::from_value(wire.clone()).expect("definition");
    assert_eq!(decoded, definition(vec![step_with_name()]));
    let roundtrip = serde_json::to_value(&decoded).expect("encode definition");
    assert_eq!(
        serde_json::from_value::<WorkflowDefinition>(roundtrip).expect("roundtrip"),
        decoded
    );
    for path in ["/steps/0/action/text", "/steps/0/action", "/steps/0", ""] {
        let mut bad = wire.clone();
        bad.pointer_mut(path).expect("test path")["unexpected"] = true.into();
        assert!(
            serde_json::from_value::<WorkflowDefinition>(bad).is_err(),
            "{path}"
        );
    }
    let mut bad = wire;
    bad["steps"][0]["action"]["kind"] = "script".into();
    assert!(serde_json::from_value::<WorkflowDefinition>(bad).is_err());

    fn step_with_name() -> WorkflowStep {
        let mut result = step(
            1,
            WorkflowAction::Trim {
                text: TextBinding::Input,
            },
        );
        result.name = "trim".into();
        result
    }
}

#[test]
fn enabled_references_get_precise_errors_without_rebinding() {
    let producer = step(
        1,
        WorkflowAction::Trim {
            text: TextBinding::Input,
        },
    );
    let consumer = step(2, WorkflowAction::Copy { text: output(1) });
    let mut disabled = producer.clone();
    disabled.enabled = false;
    for (steps, code) in [
        (vec![consumer.clone()], WorkflowErrorCode::MissingProducer),
        (
            vec![consumer.clone(), producer.clone()],
            WorkflowErrorCode::ForwardProducer,
        ),
        (
            vec![disabled, consumer.clone()],
            WorkflowErrorCode::DisabledProducer,
        ),
        (
            vec![step(1, WorkflowAction::Delay { milliseconds: 0 }), consumer],
            WorkflowErrorCode::NonTextProducer,
        ),
    ] {
        let error = definition(steps).compile().expect_err("invalid dependency");
        assert_eq!(
            (error.code, error.step_id, error.field),
            (code, Some(id(2)), Some("text"))
        );
    }
    let mut draft_only = step(
        3,
        WorkflowAction::Replace {
            text: output(99),
            find: String::new(),
            replace: "private text".into(),
        },
    );
    draft_only.enabled = false;
    definition(vec![draft_only.clone()])
        .compile()
        .expect("disabled data is retained");
    draft_only.enabled = true;
    let error = definition(vec![draft_only])
        .compile()
        .expect_err("enabled invalid data");
    assert!(!error.to_string().contains("private text"));
    let duplicate = definition(vec![producer.clone(), producer]);
    assert_eq!(
        duplicate.compile().expect_err("duplicate").code,
        WorkflowErrorCode::DuplicateStepId
    );
}

#[test]
fn definition_bounds_and_literal_destination_errors() {
    let step_at = |n| step(n, WorkflowAction::Delay { milliseconds: 0 });
    let many = definition((1..=MAX_STEPS as u128 + 1).map(step_at).collect());
    assert_eq!(
        many.compile().expect_err("too many steps").code,
        WorkflowErrorCode::TooManySteps
    );
    let mut unsupported = definition(vec![]);
    unsupported.version += 1;
    assert_eq!(
        unsupported.compile().expect_err("wrong version").field,
        Some("version")
    );
    for (action, field, code) in [
        (
            WorkflowAction::Copy {
                text: literal("\u{2003}\n"),
            },
            "text",
            WorkflowErrorCode::BlankText,
        ),
        (
            WorkflowAction::DerivedHistory {
                text: literal("a\0b"),
            },
            "text",
            WorkflowErrorCode::NulText,
        ),
        (
            WorkflowAction::Notify {
                level: NotificationLevel::Error,
                title: "界".repeat(86),
                message: literal("message"),
            },
            "title",
            WorkflowErrorCode::TextTooLarge,
        ),
        (
            WorkflowAction::Notify {
                level: NotificationLevel::Info,
                title: "title".into(),
                message: literal(&"x".repeat(4097)),
            },
            "message",
            WorkflowErrorCode::TextTooLarge,
        ),
        (
            WorkflowAction::Replace {
                text: TextBinding::Input,
                find: String::new(),
                replace: "x".into(),
            },
            "find",
            WorkflowErrorCode::EmptyFind,
        ),
    ] {
        let error = definition(vec![step(1, action)])
            .compile()
            .expect_err("invalid parameter");
        assert_eq!(
            (error.code, error.step_id, error.field),
            (code, Some(id(1)), Some(field))
        );
    }
}

#[tokio::test]
async fn exact_text_and_real_effect_outputs_follow_order() {
    let plan = definition(vec![
        step(
            1,
            WorkflowAction::Trim {
                text: TextBinding::Input,
            },
        ),
        step(2, WorkflowAction::UniqueLines { text: output(1) }),
        step(
            3,
            WorkflowAction::Replace {
                text: output(2),
                find: "[á]".into(),
                replace: "$0雪".into(),
            },
        ),
        step(4, WorkflowAction::Uppercase { text: output(3) }),
        step(
            5,
            WorkflowAction::Lowercase {
                text: literal("ΟΣ"),
            },
        ),
        step(6, WorkflowAction::DerivedHistory { text: output(4) }),
        step(7, WorkflowAction::Copy { text: output(6) }),
        step(
            8,
            WorkflowAction::Notify {
                level: NotificationLevel::Success,
                title: "Ready".into(),
                message: output(5),
            },
        ),
        step(9, WorkflowAction::Delay { milliseconds: 0 }),
    ])
    .compile()
    .expect("plan");
    let effects = FakeEffects::default();
    let (_, cancel) = watch::channel(false);
    let progress = Mutex::new(Vec::new());
    let source = "  \t[á]\r\n子\r\n[á]\r\nß \t";
    let result = plan
        .run(source, &effects, cancel, |event: StepProgress| {
            progress
                .lock()
                .expect("progress")
                .push((event.step_id, event.state));
        })
        .await;
    assert_eq!(result.status, WorkflowRunStatus::Completed);
    assert_eq!(result.outputs[&id(2)], "[á]\n子\nß");
    assert_eq!(result.outputs[&id(3)], "$0雪\n子\nß");
    assert_eq!(result.outputs[&id(4)], "$0雪\n子\nSS");
    assert_eq!(result.outputs[&id(5)], "ος");
    assert_eq!(result.outputs[&id(6)], result.outputs[&id(7)]);
    assert!(!result.outputs.contains_key(&id(8)) && !result.outputs.contains_key(&id(9)));
    assert_eq!(
        *effects.0.lock().expect("calls"),
        vec![
            WorkflowEffect::DerivedHistory {
                text: "$0雪\n子\nSS".into()
            },
            WorkflowEffect::Copy {
                text: "$0雪\n子\nSS".into()
            },
            WorkflowEffect::Notify {
                level: NotificationLevel::Success,
                title: "Ready".into(),
                message: "ος".into()
            },
        ]
    );
    assert_eq!(result.receipts[0].step_id, id(6));
    assert_eq!(
        result.receipts[0].receipt,
        WorkflowReceipt::Committed { item_id: 77 }
    );
    assert_eq!(result.receipts.len(), 3);
    assert_eq!(
        progress.into_inner().expect("progress"),
        (1..=9)
            .flat_map(|n| [(id(n), StepState::Running), (id(n), StepState::Completed)])
            .collect::<Vec<_>>()
    );
    assert_eq!(source, "  \t[á]\r\n子\r\n[á]\r\nß \t");
}

#[tokio::test]
async fn oversized_runtime_text_never_reaches_a_destination() {
    let effects = FakeEffects::default();
    for (source, code) in [
        ("a".repeat(MAX_TEXT_BYTES), WorkflowErrorCode::TextTooLarge),
        ("".into(), WorkflowErrorCode::BlankText),
    ] {
        let (_, cancel) = watch::channel(false);
        let plan = definition(vec![
            step(
                1,
                WorkflowAction::Replace {
                    text: TextBinding::Input,
                    find: "a".into(),
                    replace: "界".repeat(1024),
                },
            ),
            step(2, WorkflowAction::Copy { text: output(1) }),
        ])
        .compile()
        .expect("plan");
        let result = plan.run(&source, &effects, cancel, |_| {}).await;
        assert_eq!(result.status, WorkflowRunStatus::Failed);
        assert_eq!(result.error.expect("error").code, code);
        assert!(effects.0.lock().expect("calls").is_empty());
    }
}

#[tokio::test]
async fn disabled_step_does_not_wait_and_running_delay_is_interruptible() {
    let mut disabled = step(
        1,
        WorkflowAction::Copy {
            text: literal("not copied"),
        },
    );
    disabled.enabled = false;
    disabled.post_delay_ms = u64::MAX;
    let plan = definition(vec![
        disabled,
        step(
            2,
            WorkflowAction::Delay {
                milliseconds: u64::MAX,
            },
        ),
        step(
            3,
            WorkflowAction::Copy {
                text: literal("not reached"),
            },
        ),
    ])
    .compile()
    .expect("plan");
    let effects = FakeEffects::default();
    let (stop, cancel) = watch::channel(false);
    let (started, reached) = oneshot::channel();
    let started = Mutex::new(Some(started));
    let run = plan.run("", &effects, cancel, |event| {
        if event.step_id == id(2)
            && event.state == StepState::Running
            && let Some(tx) = started.lock().expect("started").take()
        {
            tx.send(()).expect("delay waiter");
        }
    });
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::join!(run, async {
            reached.await.expect("delay started");
            stop.send(true).expect("cancel");
        })
    })
    .await
    .expect("disabled delay skipped and active delay cancelled");
    assert_eq!(result.status, WorkflowRunStatus::Cancelled);
    assert_eq!(result.steps[&id(1)], StepState::Skipped);
    assert_eq!(result.steps[&id(2)], StepState::Cancelled);
    assert_eq!(result.steps[&id(3)], StepState::Pending);
    assert!(effects.0.lock().expect("effects").is_empty());
}

struct PendingCommit {
    entered: Mutex<Option<oneshot::Sender<()>>>,
    finish: Mutex<Option<oneshot::Receiver<()>>>,
}

impl WorkflowEffects for PendingCommit {
    fn apply(&self, effect: WorkflowEffect) -> WorkflowEffectFuture<'_> {
        assert_eq!(
            effect,
            WorkflowEffect::DerivedHistory {
                text: "new payload".into()
            }
        );
        let entered = self.entered.lock().expect("entered").take().expect("once");
        let finish = self.finish.lock().expect("finish").take().expect("once");
        Box::pin(async move {
            entered.send(()).expect("fixture owns entry");
            finish.await.expect("finish sent");
            Ok(WorkflowReceipt::Committed { item_id: 42 })
        })
    }
}

#[tokio::test]
async fn cancellation_awaits_in_flight_commit_then_preserves_receipt() {
    let (enter, entered) = oneshot::channel();
    let (finish, completed) = oneshot::channel();
    let effects = PendingCommit {
        entered: Mutex::new(Some(enter)),
        finish: Mutex::new(Some(completed)),
    };
    let (stop, cancel) = watch::channel(false);
    let (cleanup, cleaning) = oneshot::channel();
    let cleanup = Mutex::new(Some(cleanup));
    let plan = definition(vec![
        step(
            1,
            WorkflowAction::DerivedHistory {
                text: literal("new payload"),
            },
        ),
        step(2, WorkflowAction::Copy { text: output(1) }),
    ])
    .compile()
    .expect("plan");
    let run = plan.run("source", &effects, cancel, |event| {
        if event.state == StepState::CleanupPending {
            cleanup
                .lock()
                .expect("cleanup")
                .take()
                .expect("once")
                .send(())
                .expect("cleanup waiter");
        }
    });
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::join!(run, async {
            entered.await.expect("effect started");
            stop.send(true).expect("cancel");
            cleaning.await.expect("runner waits for in-flight effect");
            finish.send(()).expect("effect future was retained");
        })
    })
    .await
    .expect("workflow finished after commit");
    assert_eq!(result.status, WorkflowRunStatus::Cancelled);
    assert_eq!(result.steps[&id(1)], StepState::Cancelled);
    assert_eq!(result.steps[&id(2)], StepState::Pending);
    assert_eq!(
        result.receipts[0].receipt,
        WorkflowReceipt::Committed { item_id: 42 }
    );
    assert_eq!(result.outputs[&id(1)], "new payload");
}

#[tokio::test]
async fn effect_failure_keeps_earlier_no_change_without_replay() {
    struct FailCopy;
    impl WorkflowEffects for FailCopy {
        fn apply(&self, effect: WorkflowEffect) -> WorkflowEffectFuture<'_> {
            Box::pin(async move {
                match effect {
                    WorkflowEffect::DerivedHistory { .. } => Ok(WorkflowReceipt::NoChange),
                    WorkflowEffect::Copy { .. } => Err(WorkflowEffectError {
                        code: WorkflowEffectErrorCode::NativeFailed,
                        native_code: Some(5),
                    }),
                    _ => panic!("must stop after failed copy"),
                }
            })
        }
    }
    let plan = definition(vec![
        step(
            1,
            WorkflowAction::DerivedHistory {
                text: TextBinding::Input,
            },
        ),
        step(2, WorkflowAction::Copy { text: output(1) }),
        step(
            3,
            WorkflowAction::Notify {
                level: NotificationLevel::Info,
                title: "unused".into(),
                message: output(2),
            },
        ),
    ])
    .compile()
    .expect("plan");
    let (_, cancel) = watch::channel(false);
    let result = plan.run("input", &FailCopy, cancel, |_| {}).await;
    assert_eq!(result.status, WorkflowRunStatus::Failed);
    assert_eq!(result.receipts.len(), 1);
    assert_eq!(result.receipts[0].receipt, WorkflowReceipt::NoChange);
    assert_eq!(result.error.expect("native failure").native_code, Some(5));
    assert_eq!(result.steps[&id(3)], StepState::Pending);
}

#[test]
fn editor_move_delete_and_undo_keep_stable_references() {
    let original = definition(vec![
        step(
            1,
            WorkflowAction::Trim {
                text: TextBinding::Input,
            },
        ),
        step(2, WorkflowAction::Copy { text: output(1) }),
        step(3, WorkflowAction::Delay { milliseconds: 1 }),
    ]);
    let mut draft = WorkflowDraft::new(original.clone());
    draft.set_selection(vec![id(2)]);
    assert!(draft.move_selection(0).expect("reorder"));
    assert_eq!(
        draft.definition().compile().expect_err("forward").code,
        WorkflowErrorCode::ForwardProducer
    );
    let revision = draft.revision();
    assert!(draft.undo());
    assert!(draft.revision() > revision);
    assert_eq!(draft.definition(), &original);
    assert_eq!(draft.selection(), &[id(2)]);
    assert!(draft.redo());
    assert_eq!(draft.definition().steps[0].id, id(2));
    draft.set_selection(vec![id(1)]);
    assert!(draft.delete_selection());
    assert_eq!(
        draft
            .definition()
            .compile()
            .expect_err("deleted producer")
            .code,
        WorkflowErrorCode::MissingProducer
    );
    assert!(!draft.can_redo());
}

#[test]
fn editor_clipboard_preserves_cut_once_and_copies_remap_only_internal_ids() {
    let original = definition(vec![
        step(
            1,
            WorkflowAction::Trim {
                text: TextBinding::Input,
            },
        ),
        step(2, WorkflowAction::Uppercase { text: output(1) }),
        step(3, WorkflowAction::Copy { text: output(2) }),
    ]);
    let mut draft = WorkflowDraft::new(original.clone());
    draft.set_selection(vec![id(3), id(2)]);
    let mut clipboard = draft.cut_selection().expect("selection");
    assert_eq!(draft.definition().steps.len(), 1);
    assert_eq!(
        draft.paste(1, &mut clipboard).expect("cut paste"),
        vec![id(2), id(3)]
    );
    assert_eq!(draft.definition(), &original);
    let ids = draft.paste(3, &mut clipboard).expect("repeat paste copies");
    assert_ne!(ids, vec![id(2), id(3)]);
    let steps = &draft.definition().steps;
    assert_eq!(
        steps[3].action,
        WorkflowAction::Uppercase { text: output(1) }
    );
    assert_eq!(
        steps[4].action,
        WorkflowAction::Copy {
            text: TextBinding::Step { step_id: ids[0] }
        }
    );
    draft.definition().compile().expect("internal remap");
    assert!(draft.undo());
    assert_eq!(draft.definition(), &original);
    draft.set_selection(vec![id(2), id(3)]);
    let mut clipboard = draft.copy_selection().expect("selection");
    let mut foreign = WorkflowDraft::new(definition(vec![]));
    let ids = foreign
        .paste(0, &mut clipboard)
        .expect("paste retains unresolved external reference");
    let error = foreign
        .definition()
        .compile()
        .expect_err("foreign dependency");
    assert_eq!(
        (error.step_id, error.code),
        (Some(ids[0]), WorkflowErrorCode::MissingProducer)
    );
}

#[test]
fn editor_preserves_atomicity_on_rejected_edits() {
    let original = definition(vec![step(1, WorkflowAction::Delay { milliseconds: 1 })]);
    let mut draft = WorkflowDraft::new(original.clone());
    draft.set_selection(vec![id(1)]);
    assert!(draft.insert(1, original.steps[0].clone()).is_err());
    assert!(draft.move_selection(2).is_err());
    assert_eq!(draft.revision(), 0);
    assert_eq!(draft.definition(), &original);
    assert_eq!(draft.selection(), &[id(1)]);
    assert!(!draft.can_undo());
    assert!(draft.toggle_selection());
    assert!(!draft.definition().steps[0].enabled);
    let mut edited = draft.definition().steps[0].clone();
    edited.comment = "edited while disabled".into();
    assert!(draft.update(edited).expect("edit disabled row"));
    let duplicate = draft.duplicate_selection().expect("duplicate");
    assert_ne!(duplicate, vec![id(1)]);
    assert_eq!(draft.definition().steps[1].comment, "edited while disabled");
    assert!(draft.undo());
    assert_eq!(draft.definition().steps.len(), 1);
}

#[test]
fn editor_retains_only_the_configured_number_of_undo_transactions() {
    use nxtools_extensions::workflow::MAX_UNDO_EDITS;

    let original = definition(vec![step(1, WorkflowAction::Delay { milliseconds: 0 })]);
    let mut draft = WorkflowDraft::new(original);
    for milliseconds in 1..=MAX_UNDO_EDITS as u64 + 1 {
        assert!(
            draft
                .update(step(1, WorkflowAction::Delay { milliseconds }))
                .expect("update")
        );
    }
    for _ in 0..MAX_UNDO_EDITS {
        assert!(draft.undo());
    }
    assert!(!draft.undo());
    assert_eq!(
        draft.definition().steps[0].action,
        WorkflowAction::Delay { milliseconds: 1 }
    );
    for _ in 0..MAX_UNDO_EDITS {
        assert!(draft.redo());
    }
    assert!(!draft.redo());
}

#[tokio::test]
async fn stop_during_post_delay_retains_already_applied_copy() {
    struct SignalCopy(Mutex<Option<oneshot::Sender<()>>>);
    impl WorkflowEffects for SignalCopy {
        fn apply(&self, effect: WorkflowEffect) -> WorkflowEffectFuture<'_> {
            assert_eq!(
                effect,
                WorkflowEffect::Copy {
                    text: "applied".into()
                }
            );
            let sent = self.0.lock().expect("effect slot").take().expect("once");
            Box::pin(async {
                sent.send(()).expect("application observed");
                Ok(WorkflowReceipt::Applied)
            })
        }
    }
    let mut copy = step(
        1,
        WorkflowAction::Copy {
            text: literal("applied"),
        },
    );
    copy.post_delay_ms = u64::MAX;
    let plan = definition(vec![
        copy,
        step(2, WorkflowAction::Trim { text: output(1) }),
    ])
    .compile()
    .expect("plan");
    let (applied, observed) = oneshot::channel();
    let effect = SignalCopy(Mutex::new(Some(applied)));
    let (stop, cancel) = watch::channel(false);
    let run = plan.run("", &effect, cancel, |_| {});
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::join!(run, async {
            observed.await.expect("copy applied");
            stop.send(true).expect("run is still awaiting post-delay");
        })
    })
    .await
    .expect("post-delay interrupted");
    assert_eq!(result.status, WorkflowRunStatus::Cancelled);
    assert_eq!(result.outputs[&id(1)], "applied");
    assert_eq!(result.receipts[0].receipt, WorkflowReceipt::Applied);
    assert_eq!(result.steps[&id(2)], StepState::Pending);
}
