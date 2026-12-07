use std::{cell::RefCell, rc::Rc, time::Duration};

use gpui_kit::{
    AppContext as _, Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext,
    VisualTestContext, WeakEntity, point, px, size,
};
use nxtools_core::AppConfig;

use super::{
    InspectorMode, WorkflowEditor,
    catalog::{Catalog as _, Kind},
    registration,
};
use crate::extensions::ExtensionApplication;

pub(super) fn mount(cx: &mut TestAppContext) -> (Entity<WorkflowEditor>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let application = cx.new(|_| {
        ExtensionApplication::new(
            AppConfig::default(),
            Default::default(),
            None,
            WeakEntity::new_invalid(),
        )
    });
    let capture = Rc::new(RefCell::new(None));
    let retained = capture.clone();
    let (_, window) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| WorkflowEditor::new(application, None, window, cx));
        *retained.borrow_mut() = Some(editor.clone());
        gpui_kit::base::Root::new(editor, window, cx)
    });
    window.simulate_resize(size(px(1040.), px(606.)));
    let editor = capture
        .borrow_mut()
        .take()
        .expect("mounted workflow editor");
    (editor, window)
}

fn frame(window: &mut VisualTestContext) {
    window.run_until_parked();
    window.update(|window, cx| window.draw(cx).clear(cx));
}

fn settle(window: &mut VisualTestContext) {
    frame(window);
    window.executor().advance_clock(Duration::from_millis(250));
    frame(window);
}

fn click(window: &mut VisualTestContext, selector: &'static str, modifiers: Modifiers) {
    frame(window);
    let target = window.debug_bounds(selector).expect(selector);
    window.simulate_click(target.center(), modifiers);
    settle(window);
}

#[gpui_kit::test]
fn workflow_description_keeps_two_lines_editable_at_minimum_width(cx: &mut TestAppContext) {
    let (editor, window) = mount(cx);
    window.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.description.update(cx, |input, cx| {
                input.set_value(
                    "清理首尾空白、移除重复行，生成历史结果并提示完成。",
                    window,
                    cx,
                )
            });
        });
    });
    frame(window);
    let bounds = window
        .debug_bounds("workflow-description")
        .expect("description field");
    assert!(
        bounds.size.height >= px(64.),
        "two text lines plus official padding must fit"
    );
    assert!(bounds.size.width >= px(280.));
    window.simulate_click(bounds.center(), Modifiers::default());
    window.simulate_keystrokes("ctrl-a");
    window.simulate_input("更新说明");
    frame(window);
    editor.update(window, |editor, cx| {
        assert_eq!(editor.description.read(cx).value().as_ref(), "更新说明");
        assert!(editor.definition().steps.is_empty());
    });
}

#[gpui_kit::test]
fn workflow_palette_keeps_its_full_height_beside_the_variable_pane(cx: &mut TestAppContext) {
    let (_, window) = mount(cx);
    window.simulate_resize(size(px(1280.), px(766.)));
    settle(window);
    let first = window
        .debug_bounds("workflow-action-trim")
        .expect("first action");
    let sixth = window
        .debug_bounds("workflow-action-concat")
        .expect("sixth action");
    let palette = window
        .debug_bounds("workflow-palette-list")
        .expect("palette viewport");
    assert!(
        sixth.bottom() <= palette.bottom() - px(8.),
        "six actions must be visible without scrolling"
    );
    assert!(sixth.top() > first.top());
    let inspector = window
        .debug_bounds("workflow-inspector")
        .expect("inspector pane");
    let procedure = window
        .debug_bounds("workflow-procedure")
        .expect("procedure");
    assert!(palette.right() <= procedure.left());
    assert!(procedure.right() <= inspector.left());
    let variables = window
        .debug_bounds("workflow-variables")
        .expect("always-visible Quicker variable pane");
    assert!(procedure.right() <= variables.left());
    assert!(variables.bottom() <= inspector.top() + px(2.));
}

#[gpui_kit::test]
fn workflow_three_panes_remain_visible_at_the_editor_minimum(cx: &mut TestAppContext) {
    let (_, window) = mount(cx);
    settle(window);
    let palette = window.debug_bounds("workflow-palette").expect("palette");
    let procedure = window
        .debug_bounds("workflow-procedure")
        .expect("procedure");
    let inspector = window
        .debug_bounds("workflow-inspector")
        .expect("inspector");
    let top_source = window
        .debug_bounds("workflow-top-source-badge")
        .expect("persistent top-bar input source badge");
    let source_banner = window
        .debug_bounds("workflow-source-banner")
        .expect("pinned canvas top input source banner");
    assert!(palette.size.width >= px(220.));
    assert!(procedure.size.width >= px(480.));
    assert!(inspector.size.width >= px(316.));
    assert!(palette.right() <= procedure.left());
    assert!(procedure.right() <= inspector.left());
    assert!(inspector.right() <= px(1040.));
    assert!(palette.size.height >= px(400.));
    assert!(top_source.bottom() <= source_banner.top());
}

#[gpui_kit::test]
fn palette_click_inserts_inline_without_modal_and_undo_restores(cx: &mut TestAppContext) {
    let (editor, window) = mount(cx);
    click(window, "workflow-action-trim", Modifiers::default());
    editor.update(window, |editor, _| {
        assert!(!editor.dialog_open, "palette click edits inline, not modal");
        assert_eq!(editor.definition().steps.len(), 1);
        assert_eq!(editor.draft.revision(), 1);
        assert!(editor.trial.is_none());
        assert_eq!(
            editor.inspector_mode,
            InspectorMode::Step(editor.definition().steps[0].id)
        );
    });
    assert!(window.debug_bounds("workflow-inline-step").is_some());
    click(window, "workflow-procedure", Modifiers::default());
    window.simulate_keystrokes("ctrl-z");
    settle(window);
    editor.update(window, |editor, _| {
        assert!(editor.definition().steps.is_empty());
    });
}

#[gpui_kit::test]
fn procedure_pointer_selection_and_edit_do_not_execute_and_shortcuts_are_scoped(
    cx: &mut TestAppContext,
) {
    let (editor, window) = mount(cx);
    let ids = editor.update(window, |editor, cx| {
        let mut ids = Vec::new();
        for kind in [Kind::Trim, Kind::UniqueLines, Kind::Copy] {
            let step = kind.fresh();
            ids.push(step.id);
            editor
                .draft
                .insert(editor.definition().steps.len(), step)
                .expect("insert fixture step");
        }
        editor.draft.set_selection(vec![]);
        cx.notify();
        ids
    });
    click(window, "workflow-step-0", Modifiers::default());
    click(
        window,
        "workflow-step-2",
        Modifiers {
            control: true,
            ..Default::default()
        },
    );
    editor.update(window, |editor, _| {
        assert_eq!(editor.draft.selection(), &[ids[0], ids[2]])
    });
    click(
        window,
        "workflow-step-0",
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    let point = window
        .debug_bounds("workflow-step-1")
        .expect("second step")
        .center();
    window.simulate_mouse_down(point, MouseButton::Right, Modifiers::default());
    settle(window);
    editor.update(window, |editor, _| {
        assert_eq!(editor.draft.selection(), &ids);
        assert!(editor.menu.is_some());
        assert!(editor.trial.is_none());
    });
    window.simulate_mouse_up(point, MouseButton::Right, Modifiers::default());
    window.simulate_keystrokes("escape");
    settle(window);
    let point = window
        .debug_bounds("workflow-step-1")
        .expect("second step")
        .center();
    window.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: point,
        modifiers: Modifiers::default(),
        click_count: 2,
        first_mouse: false,
    });
    window.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position: point,
        modifiers: Modifiers::default(),
        click_count: 2,
    });
    settle(window);
    editor.update(window, |editor, _| {
        assert!(
            editor.dialog_open,
            "double-click opens Quicker-style wide step parameter dialog"
        );
        assert_eq!(editor.inspector_mode, InspectorMode::Step(ids[1]));
        assert!(editor.trial.is_none());
        assert_eq!(editor.draft.revision(), 3);
    });
    window.simulate_keystrokes("escape");
    settle(window);
    editor.update(window, |editor, _| {
        assert!(!editor.dialog_open);
    });
    assert!(window.debug_bounds("workflow-inline-step").is_some());
    window.update(|window, cx| {
        let focus = gpui_kit::Focusable::focus_handle(editor.read(cx).search.read(cx), cx);
        focus.focus(window, cx);
    });
    frame(window);
    window.simulate_keystrokes("ctrl-a delete ctrl-z");
    editor.update(window, |editor, _| {
        assert_eq!(editor.definition().steps.len(), 3);
        assert_eq!(editor.draft.revision(), 3);
    });
    window.update(|window, cx| {
        let focus = editor.read(cx).focus.clone();
        focus.focus(window, cx);
    });
    frame(window);
    window.simulate_keystrokes("ctrl-a delete");
    editor.update(window, |editor, _| {
        assert!(editor.definition().steps.is_empty())
    });
    window.simulate_keystrokes("ctrl-z");
    editor.update(window, |editor, _| {
        assert_eq!(editor.draft.selection(), &ids)
    });
}

#[gpui_kit::test]
fn palette_drag_opens_parameters_at_drop_and_escape_never_inserts(cx: &mut TestAppContext) {
    let (editor, window) = mount(cx);
    frame(window);
    let from = window
        .debug_bounds("workflow-action-trim")
        .expect("palette drag source")
        .center();
    let to = window
        .debug_bounds("workflow-gap-0")
        .expect("first insertion gap")
        .center();
    let modifiers = Modifiers::default();
    window.simulate_mouse_down(from, MouseButton::Left, modifiers);
    window.simulate_mouse_move(from + point(px(10.), px(0.)), MouseButton::Left, modifiers);
    window.simulate_mouse_move(to, MouseButton::Left, modifiers);
    frame(window);
    window.simulate_keystrokes("escape");
    window.simulate_mouse_up(to, MouseButton::Left, modifiers);
    settle(window);
    editor.update(window, |editor, _| {
        assert!(!editor.dialog_open);
        assert!(editor.definition().steps.is_empty());
    });
    window.simulate_mouse_down(from, MouseButton::Left, modifiers);
    window.simulate_mouse_move(from + point(px(10.), px(0.)), MouseButton::Left, modifiers);
    window.simulate_mouse_move(to, MouseButton::Left, modifiers);
    frame(window);
    window.simulate_mouse_up(to, MouseButton::Left, modifiers);
    settle(window);
    editor.update(window, |editor, _| {
        assert!(
            !editor.dialog_open,
            "drag drop inserts inline without modal"
        );
        assert_eq!(editor.definition().steps.len(), 1);
        assert_eq!(
            editor.inspector_mode,
            InspectorMode::Step(editor.definition().steps[0].id)
        );
    });
    assert!(window.debug_bounds("workflow-inline-step").is_some());
}

#[gpui_kit::test]
fn step_drag_moves_the_selected_block_and_undo_restores_identities(cx: &mut TestAppContext) {
    let (editor, window) = mount(cx);
    let ids = editor.update(window, |editor, cx| {
        let ids: Vec<_> = [Kind::Trim, Kind::UniqueLines, Kind::Copy]
            .into_iter()
            .enumerate()
            .map(|(index, kind)| {
                let step = kind.fresh();
                let id = step.id;
                editor
                    .draft
                    .insert(index, step)
                    .expect("insert ordered fixture step");
                id
            })
            .collect();
        editor.draft.set_selection(ids[..2].to_vec());
        cx.notify();
        ids
    });
    frame(window);
    let from = window
        .debug_bounds("workflow-step-0")
        .expect("first step drag source")
        .center();
    let to = window
        .debug_bounds("workflow-gap-3")
        .expect("last insertion gap")
        .center();
    let modifiers = Modifiers::default();
    window.simulate_mouse_down(from, MouseButton::Left, modifiers);
    window.simulate_mouse_move(from + point(px(10.), px(0.)), MouseButton::Left, modifiers);
    window.simulate_mouse_move(to, MouseButton::Left, modifiers);
    frame(window);
    window.simulate_mouse_up(to, MouseButton::Left, modifiers);
    settle(window);
    editor.update(window, |editor, _| {
        let actual: Vec<_> = editor
            .definition()
            .steps
            .iter()
            .map(|step| step.id)
            .collect();
        assert_eq!(actual, [ids[2], ids[0], ids[1]]);
        assert_eq!(editor.draft.selection(), &ids[..2]);
    });
    window.simulate_keystrokes("ctrl-z");
    editor.update(window, |editor, _| {
        let actual: Vec<_> = editor
            .definition()
            .steps
            .iter()
            .map(|step| step.id)
            .collect();
        assert_eq!(actual, ids);
    });
}

#[gpui_kit::test]
fn single_step_trial_requires_override_and_emits_only_the_tested_copy(cx: &mut TestAppContext) {
    use super::EditorEvent;
    use nxtools_extensions::workflow::{
        TextBinding, WorkflowEffect, WorkflowEffectFuture, WorkflowEffects, WorkflowRunStatus,
    };

    struct NoEffects;
    impl WorkflowEffects for NoEffects {
        fn apply(&self, _: WorkflowEffect) -> WorkflowEffectFuture<'_> {
            panic!("single-step test must not execute its Copy producer");
        }
    }

    let (editor, window) = mount(cx);
    let received = Rc::new(RefCell::new(None));
    let observer = received.clone();
    let _subscription = window.update(|window, cx| {
        window.subscribe(&editor, cx, move |_, event: &EditorEvent, _, _| {
            if let EditorEvent::Run(request) = event {
                *observer.borrow_mut() = Some(request.clone());
            }
        })
    });
    let (producer, consumer) = window.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let source = Kind::Copy.fresh();
            let producer = source.id;
            let mut test = Kind::Trim.fresh();
            let consumer = test.id;
            *test.action.binding_mut().expect("consumer text binding") =
                TextBinding::Step { step_id: producer };
            editor.draft.insert(0, source).expect("insert producer");
            editor.draft.insert(1, test).expect("insert consumer");
            editor.open_test(Some(consumer), window, cx);
            (producer, consumer)
        })
    });
    settle(window);
    click(window, "workflow-test-start", Modifiers::default());
    assert!(received.borrow().is_none());
    click(window, "workflow-test-input", Modifiers::default());
    window.simulate_input("  sample  ");
    click(window, "workflow-test-start", Modifiers::default());
    let request = received
        .borrow_mut()
        .take()
        .expect("explicit test submission");
    assert_eq!(request.definition.steps.len(), 1);
    assert_eq!(request.definition.steps[0].id, consumer);
    assert_eq!(request.input.source_item_id(), None);
    assert_eq!(
        request.definition.steps[0]
            .action
            .binding()
            .expect("test text binding")
            .1,
        &TextBinding::Literal {
            value: "  sample  ".into()
        }
    );
    let (tx, rx) = tokio::sync::watch::channel(false);
    editor.update(window, |editor, cx| {
        assert_eq!(
            editor.definition().steps[1]
                .action
                .binding()
                .expect("saved consumer binding")
                .1,
            &TextBinding::Step { step_id: producer }
        );
        assert!(editor.running());
        editor.begin_run(tx, cx);
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("owned test runtime");
    let plan = request
        .definition
        .compile()
        .expect("isolated tested step compiles");
    let result = runtime.block_on(plan.run_with_context(&request.input, &NoEffects, rx, |_| {}));
    assert_eq!(result.status, WorkflowRunStatus::Completed);
    assert_eq!(
        result.outputs.get(&consumer).map(String::as_str),
        Some("sample")
    );
    editor.update(window, |editor, cx| {
        editor.finish_run(result, cx);
        assert!(!editor.running());
        assert_eq!(editor.draft.revision(), request.revision);
    });
}

#[gpui_kit::test]
fn derived_trial_requires_history_and_uses_the_confirmed_text_and_id(cx: &mut TestAppContext) {
    use super::EditorEvent;
    use crate::extensions::workflow_trials::WorkflowInputItem;

    let (editor, window) = mount(cx);
    let received = Rc::new(RefCell::new(None));
    let observer = received.clone();
    let _subscription = window.update(|window, cx| {
        window.subscribe(&editor, cx, move |_, event: &EditorEvent, _, _| {
            if let EditorEvent::Run(request) = event {
                *observer.borrow_mut() = Some(request.clone());
            }
        })
    });
    let picker = window.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .draft
                .insert(0, Kind::DerivedHistory.fresh())
                .expect("insert derived history step");
            editor
                .open_test_dialog(None, window, cx)
                .expect("derived history test dialog")
        })
    });
    settle(window);
    click(window, "workflow-test-start", Modifiers::default());
    assert!(received.borrow().is_none());
    editor.update(window, |editor, _| {
        assert!(editor.dialog_open && !editor.running())
    });

    window.update(|window, cx| {
        picker.apply_result(
            Ok(vec![WorkflowInputItem {
                item_id: 42,
                text: "  historical\ntext  ".into(),
            }]),
            window,
            cx,
        );
        picker.select_first(window, cx);
        picker.apply_result(Err("查询失败，请重试"), window, cx);
        assert_eq!(picker.selected(cx).expect("selected source").item_id, 42);
        picker.apply_result(Ok(vec![]), window, cx);
        assert_eq!(
            picker
                .selected(cx)
                .expect("selected source text")
                .text
                .as_ref(),
            "  historical\ntext  "
        );
    });
    frame(window);
    assert!(window.debug_bounds("workflow-history-choice").is_some());
    click(window, "workflow-test-start", Modifiers::default());
    let request = received
        .borrow_mut()
        .take()
        .expect("history-backed test submitted");
    assert_eq!(request.input.source_item_id(), Some(42));
    assert_eq!(request.input.text, "  historical\ntext  ");
}

#[gpui_kit::test]
fn cancelling_test_closes_the_picker_without_a_run(cx: &mut TestAppContext) {
    let (editor, window) = mount(cx);
    let picker = window.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .draft
                .insert(0, Kind::DerivedHistory.fresh())
                .expect("insert derived history step");
            editor
                .open_test_dialog(None, window, cx)
                .expect("derived history test dialog")
        })
    });
    settle(window);
    window.update(|window, cx| {
        picker.apply_result(
            Ok(vec![
                crate::extensions::workflow_trials::WorkflowInputItem {
                    item_id: 7,
                    text: "initial result".into(),
                },
            ]),
            window,
            cx,
        );
        picker.select_first(window, cx);
    });
    frame(window);
    window.simulate_keystrokes("escape");
    settle(window);
    editor.update(window, |editor, _| {
        assert!(!editor.dialog_open);
        assert!(editor.trial.is_none());
        assert_eq!(editor.draft.revision(), 1);
    });
    window.update(|window, cx| {
        picker.apply_result(
            Ok(vec![
                crate::extensions::workflow_trials::WorkflowInputItem {
                    item_id: 7,
                    text: "late result".into(),
                },
            ]),
            window,
            cx,
        );
        assert_eq!(
            picker
                .selected(cx)
                .expect("retained selection")
                .text
                .as_ref(),
            "initial result"
        );
    });
}

#[gpui_kit::test]
fn workflow_variable_dialog_cancel_save_and_undo_are_real_draft_edits(cx: &mut TestAppContext) {
    let (editor, window) = mount(cx);
    click(window, "workflow-variable-add", Modifiers::default());
    click(window, "workflow-variable-name", Modifiers::default());
    window.simulate_input("待读文本");
    click(window, "workflow-variable-cancel", Modifiers::default());
    editor.update(window, |editor, _| {
        assert!(editor.definition().variables.is_empty());
        assert_eq!(editor.draft.revision(), 0);
    });
    click(window, "workflow-variable-add", Modifiers::default());
    click(window, "workflow-variable-name", Modifiers::default());
    window.simulate_input("待读文本");
    click(window, "workflow-variable-save", Modifiers::default());
    let id = editor.update(window, |editor, _| {
        assert_eq!(editor.definition().variables.len(), 1);
        assert_eq!(editor.definition().variables[0].name, "待读文本");
        assert_eq!(editor.draft.revision(), 1);
        editor.definition().variables[0].id
    });
    click(window, "workflow-procedure", Modifiers::default());
    window.simulate_keystrokes("ctrl-z");
    settle(window);
    editor.update(window, |editor, _| {
        assert!(editor.definition().variables.is_empty());
        assert!(editor.variable_selection.is_none());
    });
    window.simulate_keystrokes("ctrl-y");
    settle(window);
    editor.update(window, |editor, _| {
        assert_eq!(editor.definition().variables[0].id, id)
    });
}

#[gpui_kit::test]
fn workflow_variable_rename_preserves_bound_ids_and_delete_rejects_live_references(
    cx: &mut TestAppContext,
) {
    use nxtools_extensions::workflow::{
        OutputMapping, TextBinding, WorkflowOutput, WorkflowValue, WorkflowVariable,
    };
    let (editor, window) = mount(cx);
    let id = uuid::Uuid::new_v4();
    editor.update(window, |editor, cx| {
        editor
            .commit_variable(
                WorkflowVariable {
                    id,
                    name: "待读文本".into(),
                    default: WorkflowValue::Text("default".into()),
                },
                cx,
            )
            .expect("create variable");
        let mut step = Kind::Trim.fresh();
        *step.action.binding_mut().expect("text binding") =
            TextBinding::Variable { variable_id: id };
        step.outputs.push(OutputMapping {
            output: WorkflowOutput::Content,
            variable_id: id,
        });
        editor.draft.insert(0, step).expect("insert bound step");
        editor
            .commit_variable(
                WorkflowVariable {
                    id,
                    name: "已重命名".into(),
                    default: WorkflowValue::Text("default".into()),
                },
                cx,
            )
            .expect("rename variable");
        editor.changed(cx);
    });
    click(window, "workflow-variable-delete", Modifiers::default());
    editor.update(window, |editor, _| {
        assert_eq!(editor.definition().variables[0].name, "已重命名");
        assert_eq!(
            editor.definition().steps[0]
                .action
                .binding()
                .expect("binding")
                .1,
            &TextBinding::Variable { variable_id: id }
        );
        assert_eq!(editor.definition().steps[0].outputs[0].variable_id, id);
        assert!(editor.operation_error.is_some());
        assert!(editor.definition().compile().is_ok());
    });
}

#[gpui_kit::test]
fn workflow_new_control_markers_can_be_authored_before_the_structure_is_complete(
    cx: &mut TestAppContext,
) {
    let (editor, window) = mount(cx);
    window.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_parameters(None, Kind::If, 0, window, cx)
        })
    });
    settle(window);
    click(window, "workflow-parameter-save", Modifiers::default());
    editor.update(window, |editor, _| {
        assert_eq!(editor.definition().steps.len(), 1);
        assert!(editor.validation_error.is_some());
    });
    window.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.open_parameters(None, Kind::EndIf, 1, window, cx)
        })
    });
    settle(window);
    click(window, "workflow-parameter-save", Modifiers::default());
    editor.update(window, |editor, _| {
        assert_eq!(editor.definition().steps.len(), 2);
        assert!(editor.definition().compile().is_ok());
    });
}

#[gpui_kit::test]
fn workflow_window_close_stops_then_waits_for_the_trial_terminal(cx: &mut TestAppContext) {
    use nxtools_extensions::workflow::{StepState, WorkflowRunResult, WorkflowRunStatus};
    let (editor, window) = mount(cx);
    let step = Kind::Delay.fresh();
    let id = step.id;
    window.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.draft.insert(0, step).expect("delay");
            editor.changed(cx);
            editor.open_test(None, window, cx);
        })
    });
    click(window, "workflow-test-start", Modifiers::default());
    let (cancel, receiver) = tokio::sync::watch::channel(false);
    window.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            assert!(editor.running());
            editor.begin_run(cancel, cx);
            editor.request_close(window, cx);
        })
    });
    click(window, "workflow-keep-running", Modifiers::default());
    assert!(!*receiver.borrow());
    window.update(|window, cx| editor.update(cx, |editor, cx| editor.request_close(window, cx)));
    click(window, "workflow-stop-close", Modifiers::default());
    assert!(*receiver.borrow());
    editor.update(window, |editor, _| {
        assert!(
            editor.running(),
            "the pending native/effect owner must survive cancellation"
        );
        assert!(editor.close_after_run.is_some());
        assert!(!editor.dialog_open);
    });
    assert!(window.debug_bounds("workflow-discard").is_none());
    editor.update(window, |editor, cx| {
        editor.finish_run(
            WorkflowRunResult {
                status: WorkflowRunStatus::Cancelled,
                outputs: Default::default(),
                variables: Default::default(),
                receipts: Vec::new(),
                steps: [(id, StepState::Cancelled)].into_iter().collect(),
                error: None,
                failures: Vec::new(),
                field_outputs: Default::default(),
                outcome: None,
            },
            cx,
        )
    });
    settle(window);
    assert!(
        window.debug_bounds("workflow-discard").is_some(),
        "only the terminal result can advance to unsaved-close confirmation"
    );
    editor.update(window, |editor, _| assert!(!editor.running()));
}

#[gpui_kit::test]
fn workflow_registration_switch_retains_steps_and_undo_restores_handler(cx: &mut TestAppContext) {
    use nxtools_extensions::workflow::WorkflowRole;
    let (editor, window) = mount(cx);
    window.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .draft
                .insert(0, Kind::Copy.fresh())
                .expect("insert copy");
            editor.changed(cx);
            let before = editor.snapshot(cx);
            let mut handler = editor.current_handler();
            handler.feature = "downloads".into();
            handler.entry = "resolve".into();
            editor.initialize_registration(handler, cx);
            assert_eq!(editor.role(), WorkflowRole::DownloadResolve);
            assert_eq!(editor.definition().steps, before.definition.steps);
            assert!(
                editor.validation_error.is_some(),
                "incompatible copy remains visible"
            );
            assert!(editor.dirty(cx));
            assert!(editor.history_edit(false, window, cx));
            assert!(editor.snapshot(cx) == before);
            assert!(editor.history_edit(true, window, cx));
            assert_eq!(editor.role(), WorkflowRole::DownloadResolve);
            assert_eq!(editor.definition().steps, before.definition.steps);
        })
    });
}

#[gpui_kit::test]
fn workflow_registration_dialog_cancel_keeps_saved_handler(cx: &mut TestAppContext) {
    let (editor, window) = mount(cx);
    let before = editor.update(window, |editor, cx| editor.snapshot(cx));
    click(window, "workflow-registration", Modifiers::default());
    assert!(
        window
            .debug_bounds("workflow-registration-cancel")
            .is_some()
    );
    click(window, "workflow-registration-cancel", Modifiers::default());
    editor.update(window, |editor, cx| {
        assert!(editor.snapshot(cx) == before);
        assert!(!editor.dirty(cx));
    });
}

#[gpui_kit::test]
fn workflow_calculation_palette_hides_effects_and_keeps_typed_operations(cx: &mut TestAppContext) {
    use nxtools_extensions::workflow::WorkflowRole;
    let (editor, window) = mount(cx);
    editor.update(window, |editor, cx| {
        editor.initialize_registration(
            super::registration::default_handler(WorkflowRole::QuickLaunchProvider),
            cx,
        )
    });
    frame(window);
    assert!(window.debug_bounds("workflow-action-copy").is_none());
    assert!(window.debug_bounds("workflow-action-open").is_none());
    assert!(window.debug_bounds("workflow-action-trim").is_some());
    click(window, "workflow-io-tab", Modifiers::default());
    assert!(window.debug_bounds("workflow-context").is_some());
}

#[gpui_kit::test]
fn workflow_context_metadata_keeps_readable_values_at_minimum_width(cx: &mut TestAppContext) {
    let (_, window) = mount(cx);
    click(window, "workflow-io-tab", Modifiers::default());
    let context = window
        .debug_bounds("workflow-context")
        .expect("input context");
    let value = window
        .debug_bounds("workflow-context-value-0")
        .expect("first context type and read time");
    assert!(
        context.size.height > px(64.),
        "metadata uses the inspector scroll body"
    );
    assert!(
        value.size.width >= px(240.),
        "context type and read time need a readable value cell: {value:?}"
    );
}

#[gpui_kit::test]
fn workflow_workbench_places_input_source_banner_above_steps_and_inline_step_inspector(
    cx: &mut TestAppContext,
) {
    let (editor, window) = mount(cx);
    window.simulate_resize(size(px(1280.), px(766.)));
    window.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.initialize_visual_scene("extensions-workflow-expanded", window, cx)
        });
    });
    settle(window);
    let top_badge = window
        .debug_bounds("workflow-top-source-badge")
        .expect("top toolbar input source badge");
    let banner = window
        .debug_bounds("workflow-source-banner")
        .expect("pinned canvas input source banner");
    let first = window.debug_bounds("workflow-step-0").expect("first step");
    let last = window
        .debug_bounds("workflow-step-8")
        .expect("all nine steps remain visible");
    let result_banner = window
        .debug_bounds("workflow-result-banner")
        .expect("bottom result anchor");
    let description = window
        .debug_bounds("workflow-description")
        .expect("real description editor in Entry inspector");
    assert!(top_badge.bottom() <= banner.top());
    assert!(
        banner.bottom() <= first.top(),
        "input source banner stays pinned above step 01"
    );
    assert!(last.bottom() <= result_banner.top());
    assert!(
        description.left() >= px(900.),
        "properties use the right inspector"
    );
    click(window, "workflow-step-0", Modifiers::default());
    assert!(
        window.debug_bounds("workflow-inline-step").is_some(),
        "single click opens inline step inspector"
    );
    editor.update(window, |editor, _| {
        assert!(!editor.dialog_open);
        assert_eq!(editor.definition().steps.len(), 9);
        assert_eq!(editor.definition().variables.len(), 6);
        assert!(editor.trial.is_none(), "layout never executes the workflow");
    });
}

#[gpui_kit::test]
fn workflow_workbench_panels_do_not_mutate_the_authoring_snapshot(cx: &mut TestAppContext) {
    let (editor, window) = mount(cx);
    let before = editor.update(window, |editor, cx| editor.snapshot(cx));
    click(window, "workflow-io-tab", Modifiers::default());
    assert!(window.debug_bounds("workflow-result-edit").is_some());
    assert!(window.debug_bounds("workflow-save").is_some());
    assert!(window.debug_bounds("workflow-variables").is_some());
    click(window, "workflow-properties-tab", Modifiers::default());
    click(window, "workflow-trial-toggle", Modifiers::default());
    assert!(window.debug_bounds("workflow-trial-dock").is_some());
    editor.update(window, |editor, cx| {
        assert!(editor.snapshot(cx) == before);
        assert!(!editor.dirty(cx));
        assert!(editor.trial.is_none(), "opening results never starts a run");
    });
}

#[gpui_kit::test]
fn workflow_input_source_banner_updates_live_and_control_blocks_auto_pair(cx: &mut TestAppContext) {
    use nxtools_extensions::workflow::WorkflowRole;
    let (editor, window) = mount(cx);
    assert!(window.debug_bounds("workflow-top-source-badge").is_some());
    assert!(window.debug_bounds("workflow-source-banner").is_some());
    editor.update(window, |editor, cx| {
        assert_eq!(editor.role(), WorkflowRole::ClipboardAction);
        let mut handler = registration::default_handler(WorkflowRole::QuickLaunchCommand);
        handler.keywords = vec!["fmt".into()];
        editor.initialize_registration(handler, cx);
    });
    settle(window);
    editor.update(window, |editor, _| {
        assert_eq!(editor.role(), WorkflowRole::QuickLaunchCommand);
        assert!(editor.trigger_summary().contains("fmt"));
    });
    assert!(window.debug_bounds("workflow-source-banner").is_some());

    // Filter to Flow category so control-flow items sit at the top of the palette,
    // then verify clicking a control block auto-pairs opening + closing markers cleanly.
    click(
        window,
        "workflow-palette-category-flow",
        Modifiers::default(),
    );
    click(window, "workflow-action-if", Modifiers::default());
    editor.update(window, |editor, _| {
        assert_eq!(editor.definition().steps.len(), 2);
        assert_eq!(editor.definition().steps[0].action.kind(), Kind::If);
        assert_eq!(editor.definition().steps[1].action.kind(), Kind::EndIf);
        assert!(
            editor.validation_error.is_none(),
            "auto-paired control block must be structurally valid immediately"
        );
        assert_eq!(
            editor.inspector_mode,
            InspectorMode::Step(editor.definition().steps[0].id)
        );
    });
    assert!(window.debug_bounds("workflow-inline-step").is_some());
    click(window, "workflow-procedure", Modifiers::default());
    window.simulate_keystrokes("ctrl-z");
    settle(window);
    editor.update(window, |editor, _| {
        assert!(
            editor.definition().steps.is_empty(),
            "undo removes auto-paired control block atomically"
        );
    });
}

#[gpui_kit::test]
fn workflow_collapsed_trial_retains_cancellation_and_reopens_on_failure(cx: &mut TestAppContext) {
    use nxtools_extensions::workflow::{WorkflowInput, WorkflowRole};
    let (editor, window) = mount(cx);
    let (cancel, receiver) = tokio::sync::watch::channel(false);
    editor.update(window, |editor, cx| {
        assert!(
            editor.request_run(
                super::EditorRunRequest {
                    definition: editor.definition().clone(),
                    input: WorkflowInput::from_host(
                        WorkflowRole::ToolsAction,
                        &serde_json::json!({"input":""})
                    )
                    .expect("manual sample"),
                    revision: editor.authoring_revision(),
                },
                cx
            )
        );
        editor.begin_run(cancel, cx);
    });
    click(window, "workflow-trial-toggle", Modifiers::default());
    assert!(window.debug_bounds("workflow-trial-dock").is_none());
    assert!(!*receiver.borrow(), "collapse must not send cancellation");
    editor.update(window, |editor, _| assert!(editor.running()));
    click(window, "workflow-stop", Modifiers::default());
    assert!(*receiver.borrow(), "Stop remains reachable while collapsed");
    editor.update(window, |editor, cx| {
        assert!(editor.running(), "await the original terminal owner");
        editor.reject_run("测试入口不可用".into(), cx);
    });
    settle(window);
    assert!(window.debug_bounds("workflow-trial-dock").is_some());
    editor.update(window, |editor, _| assert!(!editor.running()));
}

#[gpui_kit::test]
fn workflow_inline_step_edit_updates_draft_live_and_coalesces_undo(cx: &mut TestAppContext) {
    use nxtools_extensions::workflow::{WorkflowAction, WorkflowTextSource};
    let (editor, window) = mount(cx);
    click(window, "workflow-action-delay", Modifiers::default());
    editor.update(window, |editor, _| {
        assert_eq!(editor.definition().steps.len(), 1);
        assert!(matches!(
            editor.definition().steps[0].action,
            WorkflowAction::Delay { milliseconds: 1000 }
        ));
    });
    // Edit the step inline through the live form without opening a modal dialog.
    window.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let inline = editor.inline_step.as_ref().expect("inline delay step");
            inline.params.set_delay_for_test("250", window, cx);
        });
    });
    settle(window);
    editor.update(window, |editor, _| {
        assert!(matches!(
            editor.definition().steps[0].action,
            WorkflowAction::Delay { milliseconds: 250 }
        ));
        assert_eq!(
            editor
                .step_input_badge(&editor.definition().steps[0])
                .map(|(_, s)| s),
            Some("250 ms".to_owned())
        );
    });
    // A second edit to the same step coalesces into one undo checkpoint.
    window.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let inline = editor.inline_step.as_ref().expect("inline delay step");
            inline.params.set_delay_for_test("500", window, cx);
        });
    });
    settle(window);
    editor.update(window, |editor, _| {
        assert!(matches!(
            editor.definition().steps[0].action,
            WorkflowAction::Delay { milliseconds: 500 }
        ));
    });
    click(window, "workflow-procedure", Modifiers::default());
    window.simulate_keystrokes("ctrl-z");
    settle(window);
    editor.update(window, |editor, _| {
        assert!(
            matches!(
                editor.definition().steps[0].action,
                WorkflowAction::Delay { milliseconds: 1000 }
            ),
            "single undo reverts coalesced inline edits back to initial step value"
        );
    });
    // Changing GetText source updates step_input_badge immediately.
    let mut get_step = Kind::GetText.fresh();
    get_step.action = WorkflowAction::GetText {
        source: WorkflowTextSource::CurrentClipboard,
    };
    editor.update(window, |editor, _| {
        assert_eq!(
            editor.step_input_badge(&get_step).map(|(_, s)| s),
            Some("当前系统剪贴板".to_owned())
        );
    });
}

#[gpui_kit::test]
fn quicker_palette_search_crosses_categories_and_hides_raw_end_markers(cx: &mut TestAppContext) {
    let (editor, window) = mount(cx);
    click(
        window,
        "workflow-palette-category-flow",
        Modifiers::default(),
    );
    assert!(
        window.debug_bounds("workflow-action-end-if").is_none(),
        "raw EndIf marker must stay hidden from default palette browse"
    );
    assert!(
        window.debug_bounds("workflow-action-end-repeat").is_none(),
        "raw EndRepeat marker must stay hidden from default palette browse"
    );
    assert!(window.debug_bounds("workflow-action-trim").is_none());
    window.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor
                .search
                .update(cx, |input, cx| input.set_value("去除首尾空白", window, cx));
        });
    });
    settle(window);
    assert!(
        window.debug_bounds("workflow-action-trim").is_some(),
        "palette search must scan across all categories even when Flow category is selected"
    );
}

#[gpui_kit::test]
fn quicker_output_quick_create_binds_variable_and_variable_highlight_plus_clear_unused(
    cx: &mut TestAppContext,
) {
    use nxtools_extensions::workflow::{WorkflowOutput, WorkflowValue, WorkflowVariable};
    let (editor, window) = mount(cx);
    click(window, "workflow-action-trim", Modifiers::default());
    let step_id = editor.read_with(window, |editor, _| editor.definition().steps[0].id);
    editor.update(window, |editor, cx| {
        editor.quick_create_and_bind_output(step_id, WorkflowOutput::Content, cx);
        editor
            .commit_variable(
                WorkflowVariable {
                    id: uuid::Uuid::new_v4(),
                    name: "多余变量".into(),
                    default: WorkflowValue::Text(String::new()),
                },
                cx,
            )
            .expect("insert unused variable");
    });
    settle(window);
    let bound_var_id = editor.read_with(window, |editor, _| {
        assert_eq!(editor.definition().variables.len(), 2);
        let mapping = &editor.definition().steps[0].outputs[0];
        assert_eq!(mapping.output, WorkflowOutput::Content);
        mapping.variable_id
    });
    click(
        window,
        "workflow-variable-highlight-0",
        Modifiers::default(),
    );
    editor.read_with(window, |editor, _| {
        assert_eq!(editor.highlighted_variable, Some(bound_var_id));
        assert_eq!(editor.variable_usage_counts(bound_var_id), (0, 1));
    });
    click(
        window,
        "workflow-variable-clear-unused",
        Modifiers::default(),
    );
    editor.read_with(window, |editor, _| {
        assert_eq!(
            editor.definition().variables.len(),
            1,
            "clearing unused variables must remove only unreferenced variables"
        );
        assert_eq!(editor.definition().variables[0].id, bound_var_id);
    });
}

#[gpui_kit::test]
fn quicker_block_fold_alt_click_toggle_and_ctrl_i_wrap(cx: &mut TestAppContext) {
    let (editor, window) = mount(cx);
    click(window, "workflow-action-trim", Modifiers::default());
    // Alt+Click toggles disabled state immediately.
    click(
        window,
        "workflow-step-0",
        Modifiers {
            alt: true,
            ..Default::default()
        },
    );
    editor.read_with(window, |editor, _| {
        assert!(!editor.definition().steps[0].enabled);
    });
    // Ctrl+I wraps selected step into an If ... EndIf control block.
    click(window, "workflow-step-0", Modifiers::default());
    window.update(|window, cx| {
        let focus = editor.read(cx).focus.clone();
        focus.focus(window, cx);
    });
    frame(window);
    window.simulate_keystrokes("ctrl-i");
    settle(window);
    editor.read_with(window, |editor, _| {
        assert_eq!(editor.definition().steps.len(), 3);
        assert_eq!(editor.definition().steps[0].action.kind(), Kind::If);
        assert_eq!(editor.definition().steps[1].action.kind(), Kind::Trim);
        assert_eq!(editor.definition().steps[2].action.kind(), Kind::EndIf);
    });
    // Folding the If block hides the inner step while keeping the header visible.
    click(window, "workflow-fold-0", Modifiers::default());
    assert!(window.debug_bounds("workflow-step-0").is_some());
    assert!(
        window.debug_bounds("workflow-step-1").is_none(),
        "inner step must collapse when If block is folded"
    );
    assert!(window.debug_bounds("workflow-step-2").is_none());
}

#[gpui_kit::test]
fn switching_registration_role_resets_incompatible_result_without_error(cx: &mut TestAppContext) {
    use nxtools_extensions::workflow::WorkflowResultBinding;
    let (editor, window) = mount(cx);
    editor.update(window, |editor, cx| {
        assert_eq!(editor.definition().result, WorkflowResultBinding::Action);
        assert!(editor.validation_error.is_none());

        // Switch from ClipboardAction (Action) to DownloadResolve -> resets to NotHandled.
        let mut resolve_handler = editor.current_handler();
        resolve_handler.feature = "downloads".into();
        resolve_handler.entry = "resolve".into();
        resolve_handler.accepts = None;
        resolve_handler.keywords.clear();
        resolve_handler.url_matches = vec![nxtools_extensions::UrlMatch {
            host: "example.com".into(),
            include_subdomains: false,
            path: "*".into(),
            priority: 0,
        }];
        editor.apply_registration(resolve_handler, cx);
        assert_eq!(
            editor.definition().result,
            WorkflowResultBinding::NotHandled,
            "switching to DownloadResolve must reset incompatible Action result"
        );
        assert_eq!(
            editor.validation_error, None,
            "switching entry role must not immediately fail with IncompatibleResult"
        );

        // Switch to QuickLaunchCommand -> resets to Candidates.
        let mut ql_handler = editor.current_handler();
        ql_handler.feature = "quick_launch".into();
        ql_handler.entry = "command".into();
        ql_handler.url_matches.clear();
        ql_handler.keywords = vec!["wf".into()];
        editor.apply_registration(ql_handler, cx);
        assert_eq!(
            editor.definition().result,
            WorkflowResultBinding::Candidates { items: Vec::new() }
        );
        assert_eq!(editor.validation_error, None);

        // Switch back to ToolsAction -> resets to Action.
        let mut tools_handler = editor.current_handler();
        tools_handler.feature = "tools".into();
        tools_handler.entry = "action".into();
        tools_handler.keywords.clear();
        editor.apply_registration(tools_handler, cx);
        assert_eq!(editor.definition().result, WorkflowResultBinding::Action);
        assert_eq!(editor.validation_error, None);
    });
}

#[gpui_kit::test]
fn variable_referenced_only_by_result_survives_clear_unused_variables(cx: &mut TestAppContext) {
    use nxtools_extensions::workflow::{
        TextBinding, ValueBinding, WorkflowResultBinding, WorkflowValue, WorkflowVariable,
    };
    let (editor, window) = mount(cx);
    editor.update(window, |editor, cx| {
        let mut resolve_handler = editor.current_handler();
        resolve_handler.feature = "downloads".into();
        resolve_handler.entry = "resolve".into();
        resolve_handler.accepts = None;
        resolve_handler.url_matches = vec![nxtools_extensions::UrlMatch {
            host: "example.com".into(),
            include_subdomains: false,
            path: "*".into(),
            priority: 0,
        }];
        editor.apply_registration(resolve_handler, cx);

        let url_var = WorkflowVariable {
            id: uuid::Uuid::new_v4(),
            name: "result_url".into(),
            default: WorkflowValue::Text("https://example.com/file.bin".into()),
        };
        let handled_var = WorkflowVariable {
            id: uuid::Uuid::new_v4(),
            name: "result_handled".into(),
            default: WorkflowValue::Boolean(true),
        };
        let unused_var = WorkflowVariable {
            id: uuid::Uuid::new_v4(),
            name: "truly_unused".into(),
            default: WorkflowValue::Text("discard".into()),
        };
        editor
            .draft
            .upsert_variable(url_var.clone())
            .expect("add url var");
        editor
            .draft
            .upsert_variable(handled_var.clone())
            .expect("add handled var");
        editor
            .draft
            .upsert_variable(unused_var.clone())
            .expect("add unused var");
        editor.draft.set_result(WorkflowResultBinding::Resolve {
            url: TextBinding::Variable {
                variable_id: url_var.id,
            },
            handled: Some(ValueBinding::Variable {
                variable_id: handled_var.id,
            }),
            file_name: None,
            context: None,
            valid_for_ms: None,
        });

        assert!(
            editor.variable_usage_counts(url_var.id).0 >= 1,
            "variable bound in result text binding must have reads >= 1"
        );
        assert!(
            editor.variable_usage_counts(handled_var.id).0 >= 1,
            "variable bound in result value binding must have reads >= 1"
        );
        assert_eq!(editor.variable_usage_counts(unused_var.id), (0, 0));

        editor.clear_unused_variables(cx);
        let remaining: Vec<uuid::Uuid> =
            editor.definition().variables.iter().map(|v| v.id).collect();
        assert!(remaining.contains(&url_var.id));
        assert!(remaining.contains(&handled_var.id));
        assert!(!remaining.contains(&unused_var.id));
    });
}

#[gpui_kit::test]
fn palette_info_button_click_does_not_insert_step(cx: &mut TestAppContext) {
    let (editor, window) = mount(cx);
    assert!(
        editor.read_with(window, |editor, _| editor.definition().steps.is_empty()),
        "starts with zero steps"
    );
    let info_bounds = window
        .debug_bounds("workflow-palette-help-trim")
        .expect("step palette info icon button");
    window.simulate_click(info_bounds.center(), Modifiers::default());
    settle(window);
    assert!(
        editor.read_with(window, |editor, _| editor.definition().steps.is_empty()),
        "clicking palette (i) help button must not insert a workflow step"
    );
}

#[test]
fn workflow_effect_and_context_errors_map_to_chinese_without_raw_english() {
    use nxtools_extensions::workflow::{
        WorkflowDefinition, WorkflowEffectErrorCode as Effect, WorkflowError, WorkflowErrorCode,
        WorkflowRole,
    };
    let definition = WorkflowDefinition::default();
    let all_effects = [
        Effect::Unavailable,
        Effect::Busy,
        Effect::TimedOut,
        Effect::Cancelled,
        Effect::SourceUnavailable,
        Effect::EmptySelection,
        Effect::Rejected,
        Effect::NativeFailed,
        Effect::StorageFailed,
        Effect::Failed,
    ];
    for code in all_effects {
        let rendered = super::error_message(
            &definition,
            WorkflowError {
                code: WorkflowErrorCode::Effect(code),
                step_id: None,
                field: Some("action"),
                native_code: None,
            },
        );
        assert!(
            !rendered.contains("effect is unavailable") && !rendered.contains("effect "),
            "raw English effect error leaked for {code:?}: {rendered}"
        );
        assert!(
            rendered
                .chars()
                .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
            "effect error must be localized in Chinese: {rendered}"
        );
    }

    // Invalid context sample should map cleanly to Chinese instead of Rust Debug {:?}.
    let err = super::context_trial::input_from_fields(
        WorkflowRole::DownloadResolve,
        &std::collections::BTreeMap::new(),
    )
    .expect_err("empty DownloadResolve fields must fail");
    assert!(
        !err.contains("InvalidResult")
            && !err.contains("MissingContext")
            && !err.contains("IncompatibleContext"),
        "context trial error must not expose raw Rust enum Debug format: {err}"
    );

    // Trial step Output::ErrorMessage maps raw English code string to localized Chinese via
    // matching step failure while keeping underlying nxtools-extensions Display contract intact.
    let step_id = uuid::Uuid::new_v4();
    let raw_code = WorkflowErrorCode::Effect(Effect::TimedOut);
    let failure = WorkflowError {
        code: raw_code,
        step_id: Some(step_id),
        field: Some("action"),
        native_code: None,
    };
    let run_result = nxtools_extensions::workflow::WorkflowRunResult {
        status: nxtools_extensions::workflow::WorkflowRunStatus::Completed,
        outputs: std::collections::BTreeMap::new(),
        variables: std::collections::BTreeMap::new(),
        receipts: Vec::new(),
        steps: std::collections::BTreeMap::new(),
        error: None,
        failures: vec![failure],
        field_outputs: std::collections::BTreeMap::new(),
        outcome: None,
    };
    let localized = super::trial::trial_field_value_summary(
        step_id,
        nxtools_extensions::workflow::WorkflowOutput::ErrorMessage,
        &nxtools_extensions::workflow::WorkflowValue::Text(raw_code.to_string()),
        &run_result,
    );
    assert_eq!(localized, super::error_code_message(raw_code).as_ref());
    assert!(
        localized
            .chars()
            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
        "Output::ErrorMessage trial summary must render in Chinese: {localized}"
    );
    let empty_summary = super::trial::trial_field_value_summary(
        step_id,
        nxtools_extensions::workflow::WorkflowOutput::ErrorMessage,
        &nxtools_extensions::workflow::WorkflowValue::Text(String::new()),
        &run_result,
    );
    assert_eq!(
        empty_summary,
        super::variables::value_summary(&nxtools_extensions::workflow::WorkflowValue::Text(
            String::new()
        )),
        "empty ErrorMessage on a successful step must not be replaced with failure text"
    );
}
