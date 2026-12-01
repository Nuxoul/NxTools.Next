use super::*;
use gpui_kit::component::input::{EditorState, RopeExt as _};
use gpui_kit::{Modifiers, TestAppContext, VisualTestContext};
use std::cell::RefCell;

fn settle(surface: &mut VisualTestContext) {
    for _ in 0..4 {
        surface.refresh().expect("reader source layout");
        surface.run_until_parked();
    }
}

fn mount(cx: &mut TestAppContext) -> (Entity<Reader>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    let slot = Rc::new(RefCell::new(None));
    let reader_slot = slot.clone();
    let (_, surface) = cx.add_window_view(move |window, cx| {
        let reader = cx.new(|cx| Reader::new(None, window, cx));
        *reader_slot.borrow_mut() = Some(reader.clone());
        gpui_kit::base::Root::new(reader, window, cx)
    });
    let reader = slot.borrow().clone().expect("production reader Root");
    surface.simulate_resize(size(px(1020.), px(720.)));
    (reader, surface)
}

fn click_link(surface: &mut VisualTestContext, label: &str) {
    let bounds = surface.update(|window, _| {
        gpui_kit::base::test_support::texts(window)
            .into_iter()
            .find(|text| text.visible() && text.text() == label)
            .expect("rendered source link")
            .bounds()
    });
    surface.simulate_click(
        gpui_kit::point(bounds.left() + px(8.), bounds.center().y),
        Modifiers::default(),
    );
    settle(surface);
}

fn source_at(
    surface: &mut VisualTestContext,
    reader: &Entity<Reader>,
    line: usize,
) -> Entity<EditorState> {
    let editor = surface.read(|cx| {
        reader
            .read(cx)
            .active_tab()
            .expect("source tab")
            .source_preview
            .as_ref()
            .expect("source preview")
            .editor
            .clone()
    });
    let target = surface.read(|cx| {
        let state = editor.read(cx);
        assert_eq!(state.cursor_position().line as usize, line - 1);
        assert!(
            state
                .visible_row_range()
                .expect("committed source viewport")
                .contains(&(line - 1)),
            "target source row must actually be visible"
        );
        let start = state.text().line_start_offset(line - 1);
        state
            .range_to_bounds(&(start..start + 2))
            .expect("actual target text bounds")
    });
    let pane = surface
        .debug_bounds("reader-source-preview")
        .expect("source preview pane");
    assert!(
        pane.contains(&target.center()),
        "target text must be inside source pane: {target:?} {pane:?}"
    );
    editor
}

#[cfg(windows)]
#[gpui_kit::test]
fn reader_source_link_opens_readonly_at_line_and_preserves_markdown_draft(cx: &mut TestAppContext) {
    let (reader, surface) = mount(cx);
    let directory = tempfile::tempdir().expect("owned source preview files");
    let source = directory.path().join("BattleUnit.cs");
    let original = (1..=2500)
        .map(|line| format!("// source line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&source, &original).expect("synthetic source");
    let markdown = directory.path().join("选招.md");
    let link = source.to_string_lossy().replace('\\', "/");
    std::fs::write(
        &markdown,
        format!(
            "[选招]({link}:2427)\n\n[重定位](./BattleUnit.cs:17)\n\n[末行](./BattleUnit.cs:99999)\n"
        ),
    )
    .expect("source-location links");
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.open_paths(vec![markdown.clone()], None, Uuid::new_v4(), window, cx);
        })
    });
    surface.run_until_parked();
    super::tests::choose_mode(surface, 1);
    surface.simulate_keystrokes("ctrl-end");
    surface.simulate_input("\nUnsaved note");
    settle(surface);
    let (draft, editor_id) = surface.read(|cx| {
        let tab = reader.read(cx).active_tab().expect("original Markdown");
        assert!(tab.draft.dirty());
        (
            tab.draft.text(&tab.document.text).to_owned(),
            tab.draft.source().expect("source editor").entity_id(),
        )
    });
    click_link(surface, "选招");
    assert!(
        surface.debug_bounds("reader-source-preview").is_some(),
        "source-location link must open an in-reader source preview"
    );
    assert!(
        surface.debug_bounds("markdown-mode-selector").is_none(),
        "source preview cannot expose edit modes"
    );
    let code = source_at(surface, &reader, 2427);
    assert_eq!(surface.read(|cx| code.read(cx).language_name()), "csharp");
    surface.simulate_input("Must not edit source");
    surface.simulate_keystrokes("ctrl-s");
    settle(surface);
    assert_eq!(
        surface.read(|cx| code.read(cx).value().to_string()),
        original
    );
    assert_eq!(
        std::fs::read_to_string(&source).expect("source after attempted edit"),
        original
    );
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.set_mode(edit::Mode::Code, window, cx);
            reader.save(window, cx);
            assert!(reader.saving.is_none());
            assert!(
                reader
                    .active_tab()
                    .expect("source tab")
                    .draft
                    .source()
                    .is_none()
            );
        })
    });
    for (label, line) in [("重定位", 17), ("末行", 2500)] {
        let first = surface
            .debug_bounds("markdown-close-tab-0")
            .expect("original tab close slot");
        surface.simulate_click(
            gpui_kit::point(first.left() - px(25.), first.center().y),
            Modifiers::default(),
        );
        settle(surface);
        click_link(surface, label);
        assert_eq!(
            source_at(surface, &reader, line),
            code,
            "same canonical source reuses its editor"
        );
        surface.read(|cx| {
            let reader = reader.read(cx);
            assert_eq!(reader.tabs.len(), 2);
            assert_eq!(
                reader.active_tab().expect("source tab").document.path,
                std::fs::canonicalize(&source).expect("source identity")
            );
            let tab = &reader.tabs[0];
            assert_eq!(tab.draft.text(&tab.document.text), draft);
            assert_eq!(
                tab.draft
                    .source()
                    .expect("original editor retained")
                    .entity_id(),
                editor_id
            );
        });
    }
    let close = surface
        .debug_bounds("markdown-close-tab-1")
        .expect("source tab close");
    surface.simulate_click(close.center(), Modifiers::default());
    settle(surface);
    surface.read(|cx| {
        let reader = reader.read(cx);
        assert_eq!(reader.tabs.len(), 1);
        assert_eq!(
            reader
                .active_tab()
                .expect("original draft")
                .draft
                .text(&reader.tabs[0].document.text),
            draft
        );
        assert!(!reader.tabs[0].document.text.contains("Unsaved note"));
    });
    assert_eq!(surface.opened_url(), None);
}

#[gpui_kit::test]
fn reader_source_failed_read_and_retired_origin_keep_existing_tabs(cx: &mut TestAppContext) {
    let (reader, surface) = mount(cx);
    let directory = tempfile::tempdir().expect("owned source cancellation fixture");
    let first = directory.path().join("first.md");
    let second = directory.path().join("second.md");
    let source = directory.path().join("sample.cs");
    std::fs::write(&first, "# First").expect("first document");
    std::fs::write(&second, "# Second").expect("second document");
    std::fs::write(&source, "class Sample {}\n").expect("source document");
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.open_paths(vec![first, second], None, Uuid::new_v4(), window, cx)
        })
    });
    surface.run_until_parked();
    settle(surface);
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            let origin = reader.active_tab().expect("second origin").id;
            reader.open_source_link(source.clone(), 1, origin, window, cx);
            reader.activate(0, cx);
        })
    });
    settle(surface);
    surface.read(|cx| {
        let reader = reader.read(cx);
        assert_eq!(reader.tabs.len(), 2);
        assert_eq!(
            reader.active, 0,
            "late source cannot reactivate its old origin"
        );
        assert!(reader.tabs.iter().all(|tab| tab.source_preview.is_none()));
        assert!(reader.load.is_none());
    });
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            let origin = reader.active_tab().expect("first origin").id;
            reader.open_source_link(directory.path().join("missing.cs"), 10, origin, window, cx);
        })
    });
    settle(surface);
    surface.read(|cx| {
        let reader = reader.read(cx);
        assert_eq!(reader.tabs.len(), 2);
        assert_eq!(reader.active, 0);
        assert!(
            reader.problem.is_some(),
            "missing source must have visible failure state"
        );
        assert!(reader.load.is_none());
    });
    let queued = directory.path().join("queued.md");
    std::fs::write(&queued, "# Queued Markdown\n").expect("owned queued document");
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            let origin = reader.active_tab().expect("current origin").id;
            reader.open_source_link(source.clone(), 1, origin, window, cx);
            reader
                .pending_opens
                .push_back((queued.clone(), Uuid::new_v4()));
        })
    });
    settle(surface);
    surface.read(|cx| {
        let reader = reader.read(cx);
        assert_eq!(reader.tabs.len(), 4);
        assert_eq!(
            reader
                .active_tab()
                .expect("queued Markdown must continue")
                .document
                .path,
            std::fs::canonicalize(&queued).expect("queued identity")
        );
        assert!(reader.pending_opens.is_empty() && reader.load.is_none());
    });
}
