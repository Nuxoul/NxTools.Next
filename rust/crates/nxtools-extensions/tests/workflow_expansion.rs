use nxtools_extensions::workflow::{
    MAX_TEXT_BYTES, OutputMapping, StepState, TextBinding, TextComparison,
    WorkflowAction as Action, WorkflowActionKind, WorkflowDefinition, WorkflowDraft,
    WorkflowEffect, WorkflowEffectError, WorkflowEffectErrorCode, WorkflowEffectFuture,
    WorkflowEffects, WorkflowErrorCode, WorkflowOutput as Output, WorkflowReceipt,
    WorkflowRunResult, WorkflowRunStatus, WorkflowStep, WorkflowTextFuture, WorkflowTextResult,
    WorkflowTextSource as Source, WorkflowValue as Value, WorkflowValueType, WorkflowVariable,
};
use std::{sync::Mutex, time::Duration};
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn step(n: u128, action: Action, outputs: &[(Output, u128)]) -> WorkflowStep {
    WorkflowStep {
        id: id(n),
        name: format!("step {n}"),
        comment: String::new(),
        enabled: true,
        post_delay_ms: 0,
        action,
        failure_policy: Default::default(),
        outputs: outputs
            .iter()
            .map(|&(output, variable_id)| OutputMapping {
                output,
                variable_id: id(variable_id),
            })
            .collect(),
    }
}

fn variable(n: u128, name: &str, default: Value) -> WorkflowVariable {
    WorkflowVariable {
        id: id(n),
        name: name.into(),
        default,
    }
}

fn definition(steps: Vec<WorkflowStep>, variables: Vec<WorkflowVariable>) -> WorkflowDefinition {
    WorkflowDefinition {
        steps,
        variables,
        ..WorkflowDefinition::default()
    }
}

fn literal(value: &str) -> TextBinding {
    TextBinding::Literal {
        value: value.into(),
    }
}

fn output(n: u128) -> TextBinding {
    TextBinding::Step { step_id: id(n) }
}

fn binding(n: u128) -> TextBinding {
    TextBinding::Variable { variable_id: id(n) }
}

fn text(value: &str) -> Value {
    Value::Text(value.into())
}

struct NoEffects;
impl WorkflowEffects for NoEffects {
    fn apply(&self, _: WorkflowEffect) -> WorkflowEffectFuture<'_> {
        panic!("unexpected write effect")
    }
}

async fn run(
    def: &WorkflowDefinition,
    input: &str,
    effects: &dyn WorkflowEffects,
) -> WorkflowRunResult {
    def.compile()
        .expect("valid plan")
        .run(input, effects, watch::channel(false).1, |_| {})
        .await
}

#[test]
fn legacy_wire_bytes_are_unchanged_and_expansion_fields_are_strict() {
    let legacy = format!(
        r#"{{"version":1,"steps":[{{"id":"{}","name":"step 1","comment":"","enabled":true,"post_delay_ms":0,"action":{{"kind":"trim","text":{{"source":"input"}}}}}}]}}"#,
        id(1)
    );
    let decoded: WorkflowDefinition = serde_json::from_str(&legacy).expect("legacy wire");
    assert!(decoded.variables.is_empty() && decoded.steps[0].outputs.is_empty());
    assert_eq!(serde_json::to_string(&decoded).expect("serialize"), legacy);
    let mut additive = serde_json::to_value(&decoded).expect("json");
    additive["variables"] = serde_json::json!([]);
    additive["steps"][0]["outputs"] = serde_json::json!([]);
    let decoded: WorkflowDefinition =
        serde_json::from_value(additive).expect("explicit empty fields");
    assert_eq!(serde_json::to_string(&decoded).expect("serialize"), legacy);

    for bad in [
        serde_json::json!({"source":"input", "value":"unexpected"}),
        serde_json::json!({"source":"variable", "variable_id":id(1), "value":"unexpected"}),
    ] {
        assert!(serde_json::from_value::<TextBinding>(bad).is_err());
    }
    assert!(
        serde_json::from_value::<Action>(serde_json::json!({"kind":"else", "text":"unexpected"}))
            .is_err()
    );
    assert!(
        serde_json::from_value::<Value>(serde_json::json!({"type":"text", "value":"x", "extra":0}))
            .is_err()
    );
    assert_eq!(
        serde_json::to_value(text("雪")).expect("typed value"),
        serde_json::json!({"type":"text","value":"雪"})
    );
    assert_eq!(WorkflowActionKind::ALL.len(), 32);
}

#[test]
fn variable_edits_keep_ids_and_undo_even_with_unrelated_invalid_steps() {
    let mut draft = WorkflowDraft::new(definition(
        vec![step(
            1,
            Action::Concat {
                text: output(99),
                other: binding(10),
                separator: String::new(),
            },
            &[],
        )],
        vec![
            variable(10, "old", text("a")),
            variable(11, "other", Value::Number(1)),
        ],
    ));
    assert!(
        draft
            .upsert_variable(variable(10, " renamed ", text("a")))
            .expect("rename")
    );
    assert_eq!(draft.definition().variables[0].name, "renamed");
    assert!(draft.move_variable(id(10), 1).expect("reorder"));
    assert_eq!(draft.definition().variables[1].id, id(10));
    assert!(draft.delete_variable(id(10)).is_err());
    assert!(
        draft
            .upsert_variable(variable(10, "renamed", Value::Boolean(false)))
            .is_err()
    );
    assert!(
        draft
            .upsert_variable(variable(10, " other ", text("a")))
            .is_err()
    );
    assert_eq!(draft.revision(), 2);
    assert!(draft.undo() && draft.undo());
    assert_eq!(draft.definition().variables[0].name, "old");
    assert!(draft.redo() && draft.redo());
    assert!(
        draft
            .delete_variable(id(11))
            .expect("unreferenced variable")
    );
    assert!(draft.undo());
    assert_eq!(draft.definition().variables[0].id, id(11));
    assert_eq!(draft.definition().steps[0].action.bindings().count(), 2);
}

#[test]
fn copying_remaps_secondary_step_bindings_without_changing_variable_ids() {
    let mut draft = WorkflowDraft::new(definition(
        vec![
            step(1, Action::Trim { text: binding(10) }, &[]),
            step(
                2,
                Action::Concat {
                    text: binding(10),
                    other: output(1),
                    separator: ":".into(),
                },
                &[(Output::Content, 10)],
            ),
        ],
        vec![variable(10, "message", text("default"))],
    ));
    draft.set_selection(vec![id(1), id(2)]);
    let copied = draft.duplicate_selection().expect("copy both steps");
    assert_eq!(copied.len(), 2);
    let duplicate = &draft.definition().steps[3];
    assert_eq!(
        duplicate.action,
        Action::Concat {
            text: binding(10),
            other: TextBinding::Step { step_id: copied[0] },
            separator: ":".into(),
        }
    );
    assert_eq!(duplicate.outputs[0].variable_id, id(10));
    assert!(draft.definition().compile().is_ok());
}

#[test]
fn compiler_rejects_variable_types_duplicate_destinations_and_bounds() {
    let vars = vec![
        variable(10, "text", text("")),
        variable(11, "number", Value::Number(0)),
    ];
    assert_eq!(Output::Index.value_type(), WorkflowValueType::Number);
    assert_eq!(vars[0].default.value_type(), WorkflowValueType::Text);
    for invalid in [
        step(1, Action::Trim { text: binding(11) }, &[]),
        step(
            1,
            Action::Join {
                variable_id: id(10),
                separator: String::new(),
            },
            &[],
        ),
        step(
            1,
            Action::SetVariable {
                variable_id: id(11),
                value: text("wrong"),
            },
            &[],
        ),
        step(1, Action::Trim { text: binding(99) }, &[]),
        step(
            1,
            Action::Trim { text: literal("x") },
            &[(Output::Content, 11)],
        ),
        step(
            1,
            Action::Trim { text: literal("x") },
            &[(Output::SourceUrl, 10)],
        ),
        step(
            1,
            Action::Trim { text: literal("x") },
            &[(Output::Content, 10), (Output::ErrorMessage, 10)],
        ),
    ] {
        assert!(definition(vec![invalid], vars.clone()).compile().is_err());
    }
    for invalid in [
        vec![variable(1, " ", text(""))],
        vec![variable(1, &"界".repeat(86), text(""))],
        vec![
            variable(1, "name", text("")),
            variable(2, " name ", text("")),
        ],
        vec![
            variable(1, "name", text("")),
            variable(1, "other", text("")),
        ],
        vec![variable(
            1,
            "list",
            Value::TextList(vec![String::new(); 1025]),
        )],
        vec![variable(
            1,
            "list",
            Value::TextList(vec!["x".repeat(MAX_TEXT_BYTES), "y".into()]),
        )],
        (0..65)
            .map(|n| variable(n, &format!("var {n}"), text("")))
            .collect(),
    ] {
        assert!(definition(vec![], invalid).compile().is_err());
    }
}

#[tokio::test]
async fn text_actions_map_structured_outputs_and_preserve_unicode() {
    let vars = vec![
        variable(20, "items", Value::TextList(vec![])),
        variable(21, "count", Value::Number(0)),
        variable(22, "found", Value::Boolean(false)),
        variable(23, "index", Value::Number(-1)),
        variable(24, "extracted", text("")),
        variable(25, "matched", text("")),
    ];
    let def = definition(
        vec![
            step(
                1,
                Action::Concat {
                    text: literal("[🦀]"),
                    other: TextBinding::Input,
                    separator: "|".into(),
                },
                &[],
            ),
            step(
                2,
                Action::Split {
                    text: output(1),
                    separator: "|".into(),
                },
                &[(Output::Items, 20), (Output::Count, 21)],
            ),
            step(
                3,
                Action::Join {
                    variable_id: id(20),
                    separator: " + ".into(),
                },
                &[],
            ),
            step(
                4,
                Action::Find {
                    text: output(3),
                    find: "雪".into(),
                },
                &[(Output::Found, 22), (Output::Index, 23)],
            ),
            step(
                5,
                Action::Extract {
                    text: output(3),
                    start: "[".into(),
                    end: "]".into(),
                },
                &[(Output::Content, 24)],
            ),
            step(6, Action::UrlEncode { text: output(3) }, &[]),
            step(7, Action::UrlDecode { text: output(6) }, &[]),
            step(
                8,
                Action::UrlDecode {
                    text: literal("a+b%2Bc"),
                },
                &[],
            ),
            step(
                9,
                Action::Find {
                    text: output(7),
                    find: "absent".into(),
                },
                &[(Output::Content, 25)],
            ),
            step(
                10,
                Action::Extract {
                    text: output(7),
                    start: "[".into(),
                    end: "!".into(),
                },
                &[],
            ),
        ],
        vars,
    );
    let result = run(&def, "雪|", &NoEffects).await;
    assert_eq!(result.status, WorkflowRunStatus::Completed);
    assert_eq!(
        result.variables[&id(20)],
        Value::TextList(vec!["[🦀]".into(), "雪".into(), "".into()])
    );
    assert_eq!(result.variables[&id(21)], Value::Number(3));
    assert_eq!(result.variables[&id(22)], Value::Boolean(true));
    assert_eq!(result.variables[&id(23)], Value::Number(6));
    assert_eq!(result.variables[&id(24)], text("🦀"));
    assert_eq!(result.variables[&id(25)], text(""));
    assert!(!result.outputs.contains_key(&id(2)));
    assert_eq!(
        result.outputs[&id(6)],
        "%5B%F0%9F%A6%80%5D%20%2B%20%E9%9B%AA%20%2B%20"
    );
    assert_eq!(result.outputs[&id(7)], "[🦀] + 雪 + ");
    assert_eq!(result.outputs[&id(8)], "a+b+c");
    assert_eq!(result.outputs[&id(10)], "");
}

fn mapped_source(n: u128, source: Source) -> WorkflowStep {
    step(
        n,
        Action::GetText { source },
        &[
            (Output::Content, 20),
            (Output::Success, 21),
            (Output::ErrorMessage, 22),
            (Output::UrlEncodedContent, 23),
            (Output::SourceUrl, 24),
        ],
    )
}

fn source_variables() -> Vec<WorkflowVariable> {
    vec![
        variable(20, "content", text("default")),
        variable(21, "ok", Value::Boolean(true)),
        variable(22, "error", text("initial error")),
        variable(23, "encoded", text("initial encoded")),
        variable(24, "url", text("initial URL")),
    ]
}

struct ReadWithUrl;
impl WorkflowEffects for ReadWithUrl {
    fn apply(&self, _: WorkflowEffect) -> WorkflowEffectFuture<'_> {
        panic!("unexpected write effect")
    }

    fn read_text(&self, source: Source) -> WorkflowTextFuture<'_> {
        assert_eq!(source, Source::ForegroundSelection);
        Box::pin(async {
            Ok(WorkflowTextResult {
                text: "ﬁ 雪!?".into(),
                source_url: Some("https://example.invalid/origin".into()),
            })
        })
    }
}

#[tokio::test]
async fn sources_use_snapshot_or_terminal_host_value_and_map_failure_without_content() {
    let history = definition(
        vec![mapped_source(1, Source::InputHistory)],
        source_variables(),
    );
    let result = run(&history, "https://example.invalid/only-text", &NoEffects).await;
    assert_eq!(result.status, WorkflowRunStatus::Completed);
    assert_eq!(
        result.variables[&id(20)],
        text("https://example.invalid/only-text")
    );
    assert_eq!(result.variables[&id(21)], Value::Boolean(true));
    assert_eq!(result.variables[&id(22)], text(""));
    assert_eq!(result.variables[&id(24)], text(""));
    let result = run(&history, "new snapshot", &NoEffects).await;
    assert_eq!(result.variables[&id(20)], text("new snapshot"));

    let native = definition(
        vec![mapped_source(1, Source::ForegroundSelection)],
        source_variables(),
    );
    let result = run(&native, "ignored", &ReadWithUrl).await;
    assert_eq!(
        result.variables[&id(23)],
        text("%EF%AC%81%20%E9%9B%AA%21%3F")
    );
    assert_eq!(
        result.variables[&id(24)],
        text("https://example.invalid/origin")
    );
    assert!(!format!("{result:?}").contains("example.invalid"));

    let unavailable = definition(
        vec![mapped_source(1, Source::CurrentClipboard)],
        source_variables(),
    );
    let result = run(&unavailable, "not a fallback", &NoEffects).await;
    assert_eq!(result.status, WorkflowRunStatus::Failed);
    assert_eq!(
        result.error.expect("unavailable read").code.to_string(),
        "effect is unavailable"
    );
    assert_eq!(result.variables[&id(20)], text("default"));
    assert_eq!(result.variables[&id(21)], Value::Boolean(false));
    assert_ne!(result.variables[&id(22)], text("initial error"));
    assert_eq!(result.variables[&id(23)], text("initial encoded"));
    assert_eq!(result.variables[&id(24)], text("initial URL"));
}

struct FailingWrite;
impl WorkflowEffects for FailingWrite {
    fn apply(&self, _: WorkflowEffect) -> WorkflowEffectFuture<'_> {
        Box::pin(async {
            Err(WorkflowEffectError {
                code: WorkflowEffectErrorCode::NativeFailed,
                native_code: Some(7),
            })
        })
    }
}

#[tokio::test]
async fn operation_failures_map_only_status_and_error_and_keep_the_error_metadata() {
    for (action, input, effects, native_code) in [
        (
            Action::UrlDecode {
                text: TextBinding::Input,
            },
            "%ff",
            &NoEffects as &dyn WorkflowEffects,
            None,
        ),
        (
            Action::UrlDecode {
                text: TextBinding::Input,
            },
            "%2private",
            &NoEffects,
            None,
        ),
        (
            Action::Copy {
                text: TextBinding::Input,
            },
            "private copy",
            &FailingWrite,
            Some(7),
        ),
    ] {
        let def = definition(
            vec![step(
                1,
                action,
                &[
                    (Output::Content, 20),
                    (Output::Success, 21),
                    (Output::ErrorMessage, 22),
                ],
            )],
            source_variables(),
        );
        let result = run(&def, input, effects).await;
        assert_eq!(result.status, WorkflowRunStatus::Failed);
        assert_eq!(result.variables[&id(20)], text("default"));
        assert_eq!(result.variables[&id(21)], Value::Boolean(false));
        assert!(
            matches!(&result.variables[&id(22)], Value::Text(message) if !message.is_empty() && message != "initial error" && !message.contains(input))
        );
        assert_eq!(
            result.error.expect("terminal failure").native_code,
            native_code
        );
    }
}

#[tokio::test]
async fn nested_branches_repeat_and_defaults_are_fresh_for_each_run() {
    let vars = vec![
        variable(20, "accumulator", text("")),
        variable(21, "flag", Value::Boolean(false)),
    ];
    let def = definition(
        vec![
            step(1, Action::Repeat { count: 3 }, &[]),
            step(
                2,
                Action::IfVariable {
                    variable_id: id(21),
                    equals: Value::Boolean(true),
                },
                &[],
            ),
            step(
                3,
                Action::If {
                    text: TextBinding::Input,
                    comparison: TextComparison::Contains,
                    value: "yes".into(),
                },
                &[],
            ),
            step(
                4,
                Action::Concat {
                    text: binding(20),
                    other: literal("b"),
                    separator: String::new(),
                },
                &[(Output::Content, 20)],
            ),
            step(5, Action::EndIf {}, &[]),
            step(6, Action::Else {}, &[]),
            step(
                7,
                Action::SetVariable {
                    variable_id: id(20),
                    value: text("a"),
                },
                &[],
            ),
            step(
                8,
                Action::SetVariable {
                    variable_id: id(21),
                    value: Value::Boolean(true),
                },
                &[],
            ),
            step(9, Action::EndIf {}, &[]),
            step(10, Action::EndRepeat {}, &[]),
        ],
        vars,
    );
    let plan = def.compile().expect("nested plan");
    for (input, expected, state) in [
        ("say yes", "abb", StepState::Completed),
        ("no", "a", StepState::Skipped),
    ] {
        let result = plan
            .run(input, &NoEffects, watch::channel(false).1, |_| {})
            .await;
        assert_eq!(result.status, WorkflowRunStatus::Completed);
        assert_eq!(result.variables[&id(20)], text(expected));
        assert_eq!(result.steps[&id(4)], state);
        assert_eq!(result.steps[&id(7)], StepState::Skipped);
    }
}

#[tokio::test]
async fn a_skipped_producer_cannot_leak_output_from_the_previous_iteration() {
    let def = definition(
        vec![
            step(1, Action::Repeat { count: 2 }, &[]),
            step(
                2,
                Action::IfVariable {
                    variable_id: id(20),
                    equals: Value::Boolean(true),
                },
                &[],
            ),
            step(
                3,
                Action::Trim {
                    text: literal("secret old output"),
                },
                &[],
            ),
            step(4, Action::EndIf {}, &[]),
            step(5, Action::Trim { text: output(3) }, &[]),
            step(
                6,
                Action::SetVariable {
                    variable_id: id(20),
                    value: Value::Boolean(false),
                },
                &[],
            ),
            step(7, Action::EndRepeat {}, &[]),
        ],
        vec![variable(20, "run-once flag", Value::Boolean(true))],
    );
    let result = run(&def, "", &NoEffects).await;
    assert_eq!(result.status, WorkflowRunStatus::Failed);
    assert_eq!(result.steps[&id(3)], StepState::Skipped);
    let failure = result.error.expect("no producer");
    assert_eq!(failure.step_id, Some(id(5)));
    assert_eq!(failure.code, WorkflowErrorCode::ProducerNotExecuted);
    assert!(!result.outputs.contains_key(&id(3)) && !result.outputs.contains_key(&id(5)));
}

#[test]
fn compiler_rejects_invalid_structure_count_and_depth() {
    for actions in [
        vec![Action::EndIf {}],
        vec![Action::Repeat { count: 1 }, Action::EndIf {}],
        vec![Action::Repeat { count: 1 }],
        vec![Action::Repeat { count: 0 }, Action::EndRepeat {}],
        vec![Action::Repeat { count: 101 }, Action::EndRepeat {}],
        vec![
            Action::If {
                text: literal(""),
                comparison: TextComparison::IsEmpty,
                value: String::new(),
            },
            Action::Else {},
            Action::Else {},
            Action::EndIf {},
        ],
        [
            vec![Action::Repeat { count: 1 }; 9],
            vec![Action::EndRepeat {}; 9],
        ]
        .concat(),
    ] {
        let steps = actions
            .into_iter()
            .enumerate()
            .map(|(i, action)| step(i as u128, action, &[]))
            .collect();
        assert!(definition(steps, vec![]).compile().is_err());
    }
    let mut disabled = step(1, Action::EndRepeat {}, &[]);
    disabled.enabled = false;
    assert!(
        definition(
            vec![step(2, Action::Repeat { count: 1 }, &[]), disabled],
            vec![]
        )
        .compile()
        .is_err()
    );
}

#[tokio::test]
async fn total_visit_budget_terminates_empty_nested_loops() {
    let def = definition(
        vec![
            step(1, Action::Repeat { count: 100 }, &[]),
            step(2, Action::Repeat { count: 100 }, &[]),
            step(3, Action::EndRepeat {}, &[]),
            step(4, Action::EndRepeat {}, &[]),
        ],
        vec![],
    );
    let visits = std::sync::atomic::AtomicUsize::new(0);
    let result = def
        .compile()
        .expect("bounded counts")
        .run("", &NoEffects, watch::channel(false).1, |event| {
            if event.state == StepState::Running {
                visits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        })
        .await;
    assert_eq!(result.status, WorkflowRunStatus::Failed);
    assert_eq!(visits.into_inner(), 4096);
}

struct StalledRead {
    entered: Mutex<Option<oneshot::Sender<()>>>,
    finish: Mutex<Option<oneshot::Receiver<()>>>,
}
impl WorkflowEffects for StalledRead {
    fn apply(&self, _: WorkflowEffect) -> WorkflowEffectFuture<'_> {
        Box::pin(async { Ok(WorkflowReceipt::Committed { item_id: 42 }) })
    }

    fn read_text(&self, source: Source) -> WorkflowTextFuture<'_> {
        assert_eq!(source, Source::ForegroundSelection);
        let entered = self
            .entered
            .lock()
            .expect("entered")
            .take()
            .expect("one read");
        let finish = self
            .finish
            .lock()
            .expect("finish")
            .take()
            .expect("one read");
        Box::pin(async move {
            entered.send(()).expect("read started");
            finish.await.expect("read was released");
            Ok(WorkflowTextResult {
                text: "retired content".into(),
                source_url: None,
            })
        })
    }
}

#[tokio::test]
async fn stop_waits_for_read_cleanup_inside_loop_but_retires_its_output_and_keeps_receipts() {
    let (enter, entered) = oneshot::channel();
    let (finish, finished) = oneshot::channel();
    let (cleanup, cleaning) = oneshot::channel();
    let cleanup = Mutex::new(Some(cleanup));
    let effects = StalledRead {
        entered: Mutex::new(Some(enter)),
        finish: Mutex::new(Some(finished)),
    };
    let (stop, cancel) = watch::channel(false);
    let plan = definition(
        vec![
            step(1, Action::Repeat { count: 3 }, &[]),
            step(
                2,
                Action::DerivedHistory {
                    text: literal("committed text"),
                },
                &[],
            ),
            mapped_source(3, Source::ForegroundSelection),
            step(4, Action::EndRepeat {}, &[]),
        ],
        source_variables(),
    )
    .compile()
    .expect("loop plan");
    let running = plan.run("", &effects, cancel, |event| {
        if event.state == StepState::CleanupPending {
            cleanup
                .lock()
                .expect("cleanup")
                .take()
                .expect("one cleanup")
                .send(())
                .expect("cleanup waiter");
        }
    });
    let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(running, async {
            entered.await.expect("read entered");
            stop.send(true).expect("Stop");
            cleaning.await.expect("runner still owns read");
            finish.send(()).expect("read future retained");
        })
    })
    .await
    .expect("run finishes on native terminal");
    assert_eq!(result.status, WorkflowRunStatus::Cancelled);
    assert_eq!(result.steps[&id(3)], StepState::Cancelled);
    assert_eq!(result.steps[&id(4)], StepState::Pending);
    assert_eq!(result.receipts.len(), 1);
    assert_eq!(
        result.receipts[0].receipt,
        WorkflowReceipt::Committed { item_id: 42 }
    );
    assert_eq!(result.outputs[&id(2)], "committed text");
    assert!(!result.outputs.contains_key(&id(3)));
    assert_eq!(result.variables[&id(20)], text("default"));
    assert_eq!(result.variables[&id(22)], text("initial error"));
}

#[tokio::test]
async fn pure_repeat_yields_for_stop_on_the_same_executor() {
    let plan = definition(
        vec![
            step(1, Action::Repeat { count: 100 }, &[]),
            step(
                2,
                Action::Trim {
                    text: literal("body"),
                },
                &[],
            ),
            step(3, Action::EndRepeat {}, &[]),
        ],
        vec![],
    )
    .compile()
    .expect("repeat plan");
    let (first, started) = oneshot::channel();
    let first = Mutex::new(Some(first));
    let (stop, cancel) = watch::channel(false);
    let running = plan.run("", &NoEffects, cancel, |event| {
        if event.step_id == id(2)
            && event.state == StepState::Running
            && let Some(first) = first.lock().expect("first visit").take()
        {
            first.send(()).expect("Stop waiter");
        }
    });
    let (result, ()) = tokio::join!(running, async {
        started.await.expect("body started");
        stop.send(true).expect("runner yields to Stop");
    });
    assert_eq!(result.status, WorkflowRunStatus::Cancelled);
    assert!(result.error.is_none());
}

#[tokio::test]
async fn output_growth_is_bounded_before_success_mappings() {
    let def = definition(
        vec![mapped_source(1, Source::InputHistory)],
        source_variables(),
    );
    let result = run(&def, &" ".repeat(MAX_TEXT_BYTES / 3 + 1), &NoEffects).await;
    assert_eq!(result.status, WorkflowRunStatus::Failed);
    assert_eq!(
        result.error.expect("expanded URI is too large").code,
        WorkflowErrorCode::TextTooLarge
    );
    assert_eq!(result.variables[&id(20)], text("default"));
    assert_eq!(result.variables[&id(21)], Value::Boolean(false));
    assert_eq!(result.variables[&id(23)], text("initial encoded"));

    let def = definition(
        vec![step(
            1,
            Action::Split {
                text: TextBinding::Input,
                separator: ",".into(),
            },
            &[(Output::Items, 20)],
        )],
        vec![variable(
            20,
            "items",
            Value::TextList(vec!["original".into()]),
        )],
    );
    let result = run(&def, &",".repeat(1024), &NoEffects).await;
    assert_eq!(result.status, WorkflowRunStatus::Failed);
    assert_eq!(
        result.error.expect("oversized split").code,
        WorkflowErrorCode::TooManyListItems
    );
    assert_eq!(
        result.variables[&id(20)],
        Value::TextList(vec!["original".into()])
    );
}

#[test]
fn compiler_rejects_repeated_output_fields() {
    let def = definition(
        vec![step(
            1,
            Action::Trim {
                text: TextBinding::Input,
            },
            &[(Output::Content, 20), (Output::Content, 21)],
        )],
        vec![
            variable(20, "first", text("")),
            variable(21, "second", text("")),
        ],
    );
    assert_eq!(
        def.compile().expect_err("one destination per output").code,
        WorkflowErrorCode::DuplicateOutputDestination
    );
}
