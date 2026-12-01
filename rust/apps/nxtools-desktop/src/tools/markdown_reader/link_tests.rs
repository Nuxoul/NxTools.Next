use super::*;
use gpui_kit::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point};
use std::cell::RefCell;

fn settle(surface: &mut VisualTestContext) {
    for _ in 0..3 {
        surface.refresh().expect("render reader links");
        surface.run_until_parked();
    }
}

#[gpui_kit::test]
fn markdown_reader_plain_click_opens_web_link_in_preview_and_split(cx: &mut TestAppContext) {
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
    let directory = tempfile::tempdir().expect("owned hyperlink fixture");
    let path = directory.path().join("links.md");
    let source = "[Open documentation](https://example.invalid/reader)\n";
    std::fs::write(&path, source).expect("write synthetic link document");
    surface.simulate_resize(size(px(1020.), px(720.)));
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.open_paths(vec![path.clone()], None, Uuid::new_v4(), window, cx);
        });
    });
    surface.run_until_parked();
    settle(surface);
    for (mode, destination) in [
        (2, "https://example.invalid/reader"),
        (1, "https://example.invalid/split"),
    ] {
        if mode == 1 {
            let next = "[Open documentation](https://example.invalid/split)\n";
            surface.update(|_, cx| {
                reader.update(cx, |reader, cx| {
                    reader
                        .active_tab()
                        .expect("link tab")
                        .view
                        .clone()
                        .update(cx, |view, cx| view.set_text(next, cx));
                })
            });
        }
        super::tests::choose_mode(surface, mode);
        settle(surface);
        let text = surface.update(|window, _| {
            gpui_kit::base::test_support::texts(window)
                .into_iter()
                .find(|text| text.visible() && text.text() == "Open documentation")
                .expect("actual rendered hyperlink label")
                .bounds()
        });
        let hit = point(text.left() + px(8.), text.center().y);
        let before = surface.opened_url();
        surface.simulate_mouse_move(hit, None, Modifiers::default());
        surface.simulate_mouse_down(hit, MouseButton::Right, Modifiers::default());
        surface.simulate_mouse_up(hit, MouseButton::Right, Modifiers::default());
        settle(surface);
        assert_eq!(
            surface.opened_url(),
            before,
            "right click must not navigate"
        );
        surface.simulate_mouse_down(hit, MouseButton::Left, Modifiers::default());
        surface.simulate_mouse_move(
            hit + point(px(50.), px(0.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        surface.simulate_mouse_up(
            hit + point(px(50.), px(0.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        settle(surface);
        assert_eq!(
            surface.opened_url(),
            before,
            "text selection must not navigate"
        );
        surface.simulate_click(hit, Modifiers::default());
        settle(surface);
        assert_eq!(
            surface.opened_url().as_deref(),
            Some(destination),
            "plain hyperlink click must reach the existing URL opener in mode {mode}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(path).expect("unchanged source"),
        source
    );
    assert!(!surface.read(|cx| reader.read(cx).active_tab().expect("tab").draft.dirty()));
}

#[cfg(windows)]
#[gpui_kit::test]
fn markdown_reader_click_opens_absolute_drive_document_links(cx: &mut TestAppContext) {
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
    let directory = tempfile::tempdir().expect("owned absolute document links");
    let source_path = directory.path().join("技能总卷.md");
    let upper = directory.path().join("08-技能扩展-上.md");
    let lower = directory.path().join("09-技能扩展 下.md");
    std::fs::write(&upper, "# 扩展上卷\n\n合成正文\n").expect("upper fixture");
    std::fs::write(&lower, "# 扩展下卷\n\n合成正文\n").expect("lower fixture");
    let drive_link = |path: &std::path::Path| {
        path.to_string_lossy()
            .replace('\\', "/")
            .replace(' ', "%20")
    };
    let source = format!(
        "[扩展上卷]({})\n\n[扩展下卷]({})\n",
        drive_link(&upper),
        drive_link(&lower)
    );
    std::fs::write(&source_path, &source).expect("synthetic absolute links");
    surface.simulate_resize(size(px(1020.), px(720.)));
    for (mode, label, target) in [
        (2, "扩展上卷", &upper),
        (1, "扩展下卷", &lower),
        (2, "扩展上卷", &upper),
    ] {
        surface.update(|window, cx| {
            reader.update(cx, |reader, cx| {
                reader.open_paths(vec![source_path.clone()], None, Uuid::new_v4(), window, cx);
            })
        });
        surface.run_until_parked();
        super::tests::choose_mode(surface, mode);
        settle(surface);
        let bounds = surface.update(|window, _| {
            gpui_kit::base::test_support::texts(window)
                .into_iter()
                .find(|text| text.visible() && text.text() == label)
                .expect("rendered absolute document link")
                .bounds()
        });
        surface.simulate_click(
            point(bounds.left() + px(8.), bounds.center().y),
            Modifiers::default(),
        );
        settle(surface);
        surface.read(|cx| {
            let current = reader.read(cx).active_tab().expect("clicked document");
            assert_eq!(
                current.document.path,
                std::fs::canonicalize(target).expect("owned target identity"),
                "ordinary click must open the absolute drive document link"
            );
            assert!(!current.draft.dirty());
        });
        assert_eq!(
            surface.opened_url(),
            None,
            "local Markdown must remain in the reader"
        );
    }
    assert_eq!(
        surface.read(|cx| reader.read(cx).tabs.len()),
        3,
        "repeated absolute link reuses its tab"
    );
    assert_eq!(
        std::fs::read_to_string(source_path).expect("unchanged source links"),
        source
    );
}
