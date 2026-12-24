use super::*;
use gpui_kit::{Modifiers, TestAppContext, VisualTestContext};

pub(super) fn open_fixture(cx: &mut TestAppContext) -> (Entity<Reader>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.add_window_view(|window, cx| Reader::new(None, window, cx))
}

pub(super) fn choose_mode(surface: &mut VisualTestContext, index: usize) {
    let modes = surface
        .debug_bounds("markdown-mode-selector")
        .expect("mode selector");
    let center = gpui_kit::point(
        modes.left() + modes.size.width * ((index as f32 + 0.5) / 3.),
        modes.center().y,
    );
    surface.simulate_click(center, Modifiers::default());
    for _ in 0..3 {
        surface.refresh().expect("render requested mode");
        surface.run_until_parked();
    }
}

fn scroll_pane(surface: &mut VisualTestContext, selector: &'static str, dy: f32) {
    let pane = surface.debug_bounds(selector).expect("scroll pane");
    surface.simulate_event(gpui_kit::ScrollEvent {
        position: pane.center(),
        delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(dy))),
        modifiers: Modifiers::default(),
        touch_phase: gpui_kit::TouchPhase::Moved,
        source: Default::default(),
    });
    for _ in 0..3 {
        surface.refresh().expect("apply scroll geometry");
        surface.run_until_parked();
    }
}

#[gpui_kit::test]
fn markdown_reader_opens_distinct_tabs_and_searches_rendered_text(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("create distinct tabs fixture directory");
    let first = directory.path().join("first.md");
    let second = directory.path().join("second.markdown");
    std::fs::write(&first, "# 标题\n\n**中文**\n\n- 中文").expect("write first tab fixture");
    std::fs::write(&second, "# Second\n\nOther page").expect("write second tab fixture");
    let (reader, surface) = open_fixture(cx);
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.open_paths(
                vec![first.clone(), second],
                None,
                Uuid::new_v4(),
                window,
                cx,
            );
        });
    });
    surface.run_until_parked();
    assert_eq!(surface.read(|cx| reader.read(cx).tabs.len()), 2);
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.open_paths(vec![first], None, Uuid::new_v4(), window, cx);
        });
    });
    surface.run_until_parked();
    surface.refresh().expect("render first document");
    let find = surface.debug_bounds("markdown-find").expect("Find action");
    surface.simulate_click(find.center(), Modifiers::default());
    surface.refresh().expect("render focused find input");
    surface.simulate_input("中文");
    surface.run_until_parked();
    surface.read(|cx| {
        let reader = reader.read(cx);
        assert_eq!(reader.tabs.len(), 2);
        assert_eq!(
            file_name(&reader.active_tab().expect("reopened first tab").document).as_ref(),
            "first.md"
        );
        let find = reader.find.as_ref().expect("rendered document matches");
        assert_eq!(find.ranges.len(), 2);
        assert_eq!(&find.text.as_str()[find.ranges[0].clone()], "中文");
    });
}

#[gpui_kit::test]
fn markdown_reader_three_modes_preserve_the_source_editor_and_draft(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("create mode switching fixture directory");
    let path = directory.path().join("edit.md");
    std::fs::write(&path, "# A draft\n\nInitial text\n").expect("write initial draft fixture");
    let (reader, surface) = open_fixture(cx);
    surface.simulate_resize(size(px(680.), px(460.)));
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.open_paths(vec![path.clone()], None, Uuid::new_v4(), window, cx);
        });
    });
    surface.run_until_parked();
    surface.refresh().expect("reader at minimum size");
    let header = surface
        .debug_bounds("markdown-preview-title")
        .expect("preview title bar");
    let drag = surface
        .debug_bounds("caption-drag-region")
        .expect("titlebar drag region");
    let toolbar = surface
        .debug_bounds("markdown-reader-toolbar")
        .expect("dedicated document toolbar");
    let modes = surface
        .debug_bounds("markdown-mode-selector")
        .expect("three-way mode selector in document toolbar");
    assert!(
        drag.size.width >= px(48.),
        "minimum width must keep a generous draggable titlebar region: {drag:?}"
    );
    assert!(
        toolbar.top() >= header.bottom(),
        "document toolbar must sit below the file-tab titlebar: header={header:?} toolbar={toolbar:?}"
    );
    assert!(modes.left() >= toolbar.left() && modes.right() <= toolbar.right());
    assert!(surface.debug_bounds("markdown-edit-in-place").is_none());
    let prose = surface
        .debug_bounds("markdown-prose-viewport")
        .expect("default Preview");
    surface.simulate_click(
        gpui_kit::point(prose.center().x, prose.top() + px(80.)),
        Modifiers::default(),
    );
    surface.simulate_input("Must not edit Preview");
    surface.simulate_keystrokes("f2 f3");
    surface.refresh().expect("ordinary Preview");
    assert!(surface.debug_bounds("markdown-source-editor").is_none());
    assert!(surface.debug_bounds("markdown-rich-editor").is_none());
    assert!(!surface.read(|cx| {
        reader
            .read(cx)
            .active_tab()
            .expect("open tab")
            .draft
            .dirty()
    }));
    choose_mode(surface, 0);
    assert!(surface.debug_bounds("markdown-source-editor").is_some());
    assert!(surface.debug_bounds("markdown-prose-viewport").is_none());
    surface.simulate_keystrokes("ctrl-end");
    surface.simulate_input("New text");
    surface.run_until_parked();
    choose_mode(surface, 1);
    assert!(surface.debug_bounds("markdown-source-editor").is_some());
    assert!(surface.debug_bounds("markdown-prose-viewport").is_some());
    surface.simulate_keystrokes("ctrl-z");
    surface.run_until_parked();
    assert!(!surface.read(|cx| {
        reader
            .read(cx)
            .active_tab()
            .expect("open tab")
            .draft
            .dirty()
    }));
    surface.simulate_input("New text");
    surface.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&path).expect("read source before explicit save"),
        "# A draft\n\nInitial text\n"
    );
    surface.read(|cx| {
        let document = reader
            .read(cx)
            .active_tab()
            .expect("active edited document");
        assert!(document.draft.dirty());
        assert!(
            document
                .view
                .read(cx)
                .rendered_text()
                .as_str()
                .contains("New text")
        );
    });
    choose_mode(surface, 2);
    assert!(surface.debug_bounds("markdown-source-editor").is_none());
    assert!(surface.debug_bounds("markdown-rich-editor").is_none());
    assert!(surface.debug_bounds("markdown-prose-viewport").is_some());
    surface.simulate_keystrokes("ctrl-s");
    surface.run_until_parked();
    assert!(
        std::fs::read_to_string(&path)
            .expect("read explicitly saved draft")
            .contains("New text")
    );
    assert!(!surface.read(|cx| {
        reader
            .read(cx)
            .active_tab()
            .expect("active saved document")
            .draft
            .dirty()
    }));
}

#[gpui_kit::test]
fn markdown_reader_outline_long_chinese_heading_stays_inside_one_row(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("create long outline fixture directory");
    let path = directory.path().join("章节 大纲.md");
    let title = "漫长的中文章节标题与内存感知带宽延迟乘积调参方法".repeat(3);
    std::fs::write(
        &path,
        format!("# 文档\n\n## {title}\n\n正文\n\n## 下一节\n\n结尾\n"),
    )
    .expect("write long Chinese heading fixture");
    let (reader, surface) = open_fixture(cx);
    surface.simulate_resize(size(px(680.), px(460.)));
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.open_paths(vec![path], None, Uuid::new_v4(), window, cx);
        })
    });
    surface.run_until_parked();
    surface
        .refresh()
        .expect("render real outline at minimum width");
    assert!(
        surface.debug_bounds("markdown-outline-title-0").is_none(),
        "a narrow reader should not reserve a directory column"
    );
    let body = surface
        .debug_bounds("markdown-prose-viewport")
        .expect("prose viewport");
    assert!(
        body.size.width >= px(540.),
        "a narrow reader reserves room for the rail, not the full outline"
    );
    let trigger = surface
        .debug_bounds("markdown-outline-trigger")
        .expect("outline trigger");
    assert!(surface.debug_bounds("markdown-outline-rail").is_some());
    surface.simulate_click(trigger.center(), Modifiers::default());
    surface
        .refresh()
        .expect("a click on the collapsed marks is not a toggle");
    assert!(surface.debug_bounds("markdown-outline-panel").is_none());
    let focused = surface.update(|window, cx| window.focused(cx));
    surface.simulate_mouse_move(trigger.center(), None, Modifiers::default());
    surface.executor().advance_clock(Duration::from_millis(150));
    surface.refresh().expect("before outline hover deadline");
    assert!(surface.debug_bounds("markdown-outline-title-0").is_none());
    surface.executor().advance_clock(Duration::from_millis(80));
    surface.refresh().expect("hover opens outline");
    assert!(surface.debug_bounds("markdown-outline-title-0").is_some());
    let expanded = surface
        .debug_bounds("markdown-outline-panel")
        .expect("hovered outline card");
    assert!(expanded.left() <= trigger.left() && expanded.top() <= trigger.top());
    let reveal = surface
        .debug_bounds("markdown-outline-reveal")
        .expect("card reveal bounds at the start of the transition");
    assert!(reveal.size.width < expanded.size.width);
    finish_outline_reveal(surface);
    assert_eq!(
        surface.debug_bounds("markdown-outline-reveal"),
        Some(expanded)
    );
    let label = surface
        .debug_bounds("markdown-outline-title-1")
        .expect("expanded label");
    surface.simulate_mouse_move(label.center(), None, Modifiers::default());
    surface.executor().advance_clock(Duration::from_millis(250));
    surface
        .refresh()
        .expect("moving into the card does not dismiss it");
    assert!(surface.debug_bounds("markdown-outline-panel").is_some());
    assert_eq!(surface.update(|window, cx| window.focused(cx)), focused);
    surface.simulate_mouse_move(body.center(), None, Modifiers::default());
    surface.executor().advance_clock(Duration::from_millis(40));
    surface.executor().advance_clock(Duration::from_millis(180));
    surface
        .refresh()
        .expect("hover cancels outside the rail and panel");
    assert!(surface.debug_bounds("markdown-outline-title-0").is_none());
    hover_outline(surface, trigger.center());
    assert_eq!(surface.debug_bounds("markdown-prose-viewport"), Some(body));
    let first = surface
        .debug_bounds("markdown-outline-title-0")
        .expect("first heading");
    let long = surface
        .debug_bounds("markdown-outline-title-1")
        .expect("long heading");
    let next = surface
        .debug_bounds("markdown-outline-title-2")
        .expect("next heading");
    assert!(
        long.size.height <= first.size.height + px(1.) && long.bottom() <= next.top(),
        "long heading painted beyond its row: short={first:?} long={long:?} next={next:?}"
    );
    let panel = surface
        .debug_bounds("markdown-outline-panel")
        .expect("compact popover");
    let pin = surface
        .debug_bounds("markdown-outline-pin")
        .expect("pin overlay");
    assert!(panel.size.height <= px(70.) && pin.top() < long.top());
    surface.simulate_keystrokes("escape");
    surface.refresh().expect("dismiss outline");
    surface.simulate_resize(size(px(1120.), px(600.)));
    surface
        .refresh()
        .expect("wide reader still collapses outline by default");
    surface.run_until_parked();
    surface.refresh().expect("apply wide measurement");
    assert!(surface.debug_bounds("markdown-outline-pinned").is_none());
    let trigger = surface
        .debug_bounds("markdown-outline-trigger")
        .expect("wide unpinned trigger");
    hover_outline(surface, trigger.center());
    let pin = surface
        .debug_bounds("markdown-outline-pin")
        .expect("overlay pin action");
    surface.simulate_click(pin.center(), Modifiers::default());
    surface.refresh().expect("pin outline again");
    assert!(surface.debug_bounds("markdown-outline-pinned").is_some());
    let unpin = surface
        .debug_bounds("markdown-outline-pin")
        .expect("unpin action");
    surface.simulate_click(unpin.center(), Modifiers::default());
    surface
        .refresh()
        .expect("unpin returns to floating outline");
    assert!(surface.debug_bounds("markdown-outline-pinned").is_none());
    assert!(
        surface.debug_bounds("markdown-outline-panel").is_some(),
        "unpin returns to the floating outline"
    );
    finish_outline_reveal(surface);
    let pin = surface
        .debug_bounds("markdown-outline-pin")
        .expect("pin overlay");
    surface.simulate_click(pin.center(), Modifiers::default());
    surface.refresh().expect("re-pin for narrow fallback");
    surface.simulate_resize(size(px(680.), px(460.)));
    surface.refresh().expect("narrow pin fallback");
    assert!(surface.debug_bounds("markdown-outline-rail").is_some());
    assert!(surface.debug_bounds("markdown-outline-pinned").is_none());
}
#[gpui_kit::test]
fn markdown_reader_install_layout_keeps_chapters_beside_centered_prose_without_line_numbers(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().expect("temporary Markdown directory");
    let path = directory.path().join("INSTALL.md");
    std::fs::write(&path, "# 安装说明\n\n先读取配置。\n\n| 项目 | 值 |\n| --- | --- |\n| 版本 | `0.7.2` |\n\n## 验证范围\n\n最后一段。\n").expect("write fixture");
    let (reader, surface) = open_fixture(cx);
    surface.simulate_resize(size(px(2560.), px(1400.)));
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.open_paths(vec![path], None, Uuid::new_v4(), window, cx);
        })
    });
    surface.run_until_parked();
    for _ in 0..3 {
        surface
            .refresh()
            .expect("render and measure reference layout");
        surface.run_until_parked();
    }
    let article = surface
        .debug_bounds("markdown-prose-viewport")
        .expect("actual article column");
    let scroll_surface = surface
        .debug_bounds("markdown-prose-scroll-surface")
        .expect("prose scroll container anchored to right edge");
    assert!(
        (article.center().x - px(1280.)).abs() <= px(1.),
        "collapsed outline must not push the article off center: {article:?}"
    );
    assert_eq!(article.size.width, px(880.));
    assert!(
        scroll_surface.right() >= px(2559.) && scroll_surface.right() - article.right() >= px(800.),
        "right scrollbar must sit at pane edge away from body text: scroll={scroll_surface:?} article={article:?}"
    );
    let rail = surface
        .debug_bounds("markdown-outline-rail")
        .expect("collapsed outline by default");
    assert!(
        article.left() - rail.right() < px(100.) && article.left() - rail.right() >= px(40.),
        "rail sits near article with comfortable breathing room: rail={rail:?} article={article:?}"
    );
    assert!(surface.debug_bounds("markdown-outline-pinned").is_none());
    // Pinning the TOC must preserve >= 24 DIP separation from the body text.
    surface.update(|_, cx| {
        reader.update(cx, |reader, cx| {
            reader.outline_visible = true;
            cx.notify();
        });
    });
    surface.refresh().expect("render pinned outline");
    let pinned = surface
        .debug_bounds("markdown-outline-pinned")
        .expect("pinned outline");
    let pinned_article = surface
        .debug_bounds("markdown-prose-viewport")
        .expect("article beside pinned outline");
    assert!(
        pinned_article.left() - pinned.right() >= px(24.),
        "pinned TOC must keep clear space from body text: pinned={pinned:?} article={pinned_article:?}"
    );
    surface.update(|_, cx| {
        reader.update(cx, |reader, cx| {
            reader.outline_visible = false;
            cx.notify();
        });
    });
    surface.refresh().expect("restore collapsed outline");
    assert!(surface.debug_bounds("markdown-source-gutter").is_none());
    let caption = surface
        .debug_bounds("markdown-reader-caption")
        .expect("native caption hit strip");
    assert!(caption.size.height > px(0.));
    let toolbar = surface
        .debug_bounds("markdown-reader-toolbar")
        .expect("dedicated document toolbar");
    let modes = surface
        .debug_bounds("markdown-mode-selector")
        .expect("mode controls");
    assert!(
        toolbar.top() >= caption.bottom(),
        "document toolbar must sit below the caption titlebar: caption={caption:?} toolbar={toolbar:?}"
    );
    assert!(modes.top() >= toolbar.top() && modes.bottom() <= toolbar.bottom());
    assert!(modes.left() >= toolbar.left() && modes.right() <= toolbar.right());
}

#[gpui_kit::test]
fn markdown_reader_outline_jumps_duplicate_headings_and_split_scrolls_both_ways(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().expect("temporary fixture directory");
    let path = directory.path().join("分栏 技术文档.md");
    let prose = (0..30)
        .map(|i| format!("第 {i} 段：**拥塞窗口** 和 `RTT` 决定发送速率。\n\n"))
        .collect::<String>();
    std::fs::write(
        &path,
        format!(
            "# 开始\n\n{prose}## 相同标题\n\n{prose}## 相同标题\n\n{prose}## 结尾\n\n最后一行\n"
        ),
    )
    .expect("write long Markdown fixture");
    let (reader, surface) = open_fixture(cx);
    surface.simulate_resize(size(px(880.), px(520.)));
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.open_paths(vec![path], None, Uuid::new_v4(), window, cx)
        });
    });
    surface.run_until_parked();
    surface.refresh().expect("render first section");
    surface.run_until_parked();
    surface.refresh().expect("render active rail");
    assert!(surface.debug_bounds("markdown-outline-active-0").is_some());
    let trigger = surface
        .debug_bounds("markdown-outline-trigger")
        .expect("outline trigger");
    hover_outline(surface, trigger.center());
    let panel = surface
        .debug_bounds("markdown-outline-panel")
        .expect("expanded card before jumping");
    surface.update(|window, cx| {
        let outline = reader
            .read(cx)
            .active_tab()
            .expect("active file")
            .outline
            .clone();
        outline.update(cx, |state, cx| state.focus(window, cx));
    });
    surface.simulate_keystrokes("down enter");
    surface.run_until_parked();
    surface.refresh().expect("keyboard jump to first duplicate");
    surface.run_until_parked();
    surface.refresh().expect("highlight the keyboard target");
    assert!(surface.debug_bounds("markdown-outline-active-1").is_some());
    assert!(
        surface.debug_bounds("markdown-outline-title-1").is_some(),
        "heading jumps keep the card open"
    );
    let row = surface
        .debug_bounds("markdown-outline-title-2")
        .expect("second duplicate heading");
    surface.simulate_click(row.center(), Modifiers::default());
    surface.run_until_parked();
    surface.refresh().expect("jump to the selected duplicate");
    surface.run_until_parked();
    surface.refresh().expect("highlight the selected duplicate");
    assert!(surface.debug_bounds("markdown-outline-active-2").is_some());
    assert_eq!(surface.debug_bounds("markdown-outline-panel"), Some(panel));
    surface.simulate_keystrokes("escape");
    surface
        .refresh()
        .expect("dismiss the outline before changing modes");
    let committed_top = |surface: &VisualTestContext| {
        surface.read(|cx| {
            reader
                .read(cx)
                .active_tab()
                .expect("tab")
                .view
                .read(cx)
                .list_state()
                .logical_scroll_top()
                .item_ix
        })
    };
    let duplicate_block = committed_top(surface);
    assert!(
        duplicate_block > 50,
        "second duplicate was not the jump target: {duplicate_block}"
    );
    choose_mode(surface, 1);
    let source_top = |surface: &mut VisualTestContext| {
        surface.update(|_, cx| {
            reader
                .read(cx)
                .active_tab()
                .expect("tab")
                .draft
                .source_top_line(cx)
                .expect("laid-out source line")
        })
    };
    assert!(
        source_top(surface) > 100,
        "entering Split should keep the preview section"
    );
    scroll_pane(surface, "markdown-prose-viewport", 680.);
    let from_preview = source_top(surface);
    let preview_block = committed_top(surface);
    assert!(preview_block < duplicate_block && from_preview < 120);
    scroll_pane(surface, "markdown-source-editor", -580.);
    let from_source = source_top(surface);
    let new_preview_block = committed_top(surface);
    assert!(new_preview_block > preview_block && from_source > from_preview);
    surface
        .refresh()
        .expect("no reverse feedback after the reflected scroll");
    assert_eq!(source_top(surface), from_source);
    assert_eq!(committed_top(surface), new_preview_block);
    choose_mode(surface, 2);
    scroll_pane(surface, "markdown-prose-viewport", -12000.);
    assert!(
        surface.debug_bounds("markdown-outline-active-3").is_some(),
        "at the end the final visible heading is active"
    );
}

#[gpui_kit::test]
fn markdown_reader_external_entry_reuses_tabs_and_respects_disabled_default(
    cx: &mut TestAppContext,
) {
    use nxtools_core::AppConfig;
    let directory = tempfile::tempdir().expect("create external entry fixture directory");
    let first = directory.path().join("第一份 文档.md");
    let second = directory.path().join("第二份 文档.markdown");
    std::fs::write(&first, "# First").expect("write first external document fixture");
    std::fs::write(&second, "# Second").expect("write second external document fixture");
    let mut config = AppConfig::default();
    config.markdown_reader.font_size = 20;
    config.markdown_reader.show_outline = false;
    config.markdown_reader.wide_body = true;
    let (_, surface) = open_fixture(cx);
    let config_path = directory.path().join("config.json");
    surface.update(|_, cx| {
        install_settings(&config, config_path.clone(), cx);
        assert!(open_external(first.clone(), Uuid::new_v4(), None, cx));
        assert!(open_external(second.clone(), Uuid::new_v4(), None, cx));
        assert!(open_external(first.clone(), Uuid::new_v4(), None, cx));
    });
    surface.run_until_parked();
    surface.update(|_, cx| {
        let handle = cx.global::<ReaderWindow>().0.expect("reader handle");
        handle
            .update(cx, |root, _, cx| {
                let root = root
                    .downcast::<gpui_kit::base::Root>()
                    .expect("reader root");
                let view = root
                    .read(cx)
                    .view()
                    .clone()
                    .downcast::<Reader>()
                    .expect("original reader");
                let reader = view.read(cx);
                assert_eq!(reader.tabs.len(), 2);
                assert_eq!(
                    file_name(
                        &reader
                            .active_tab()
                            .expect("reused first external tab")
                            .document
                    )
                    .as_ref(),
                    "第一份 文档.md"
                );
                assert_eq!(reader.font, 20.);
                assert_eq!(reader.measure, presentation::WIDE_MEASURE);
                assert!(!reader.outline_visible);
            })
            .expect("update existing reader window");
        config.markdown_reader.enabled = false;
        install_settings(&config, config_path, cx);
        assert!(!open_external(second, Uuid::new_v4(), None, cx));
        assert!(handle.update(cx, |_, _, _| ()).is_ok());
    });
}

#[gpui_kit::test]
fn markdown_reader_prose_code_action_copies_source_inside_narrow_view(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("create code action fixture directory");
    let path = directory.path().join("中文技术文档.md");
    std::fs::write(&path, "# 网络调参\n\n## 带宽与延迟\n\n```rust\nlet rtt_ms = 120;\n```\n\n| 参数 | 计算方法 |\n| --- | --- |\n| RTT | long_unbroken_table_cell_that_must_not_widen_the_window_more |\n").expect("write narrow technical document fixture");
    let (reader, surface) = open_fixture(cx);
    surface.simulate_resize(size(px(680.), px(460.)));
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.open_paths(vec![path], None, Uuid::new_v4(), window, cx);
        })
    });
    surface.run_until_parked();
    surface.refresh().expect("narrow technical document");
    let body = surface
        .debug_bounds("markdown-prose-viewport")
        .expect("article viewport");
    let action = surface
        .debug_bounds("markdown-code-copy")
        .expect("code action rendered by Kit");
    assert!(action.left() >= body.left() && action.right() <= body.right());
    surface.simulate_click(action.center(), Modifiers::default());
    let copied = surface.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(
        copied.as_deref().map(str::trim_end),
        Some("let rtt_ms = 120;")
    );
}

#[gpui_kit::test]
fn markdown_reader_foreground_receipt_is_separate_and_correlated(cx: &mut TestAppContext) {
    let (reader, surface) = open_fixture(cx);
    let current = Uuid::new_v4();
    let unrelated = Uuid::new_v4();
    let reply = |correlation_id, success| PlatformNotification::CommandResult {
        correlation_id,
        result: nxtools_protocol::PlatformCommandResult {
            success,
            error: None,
            native_error_code: (!success).then_some(5),
            data: None,
        },
    };
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.foreground = Some((current, Instant::now()));
            reader.on_platform_event(reply(unrelated, true), window, cx);
            assert!(
                reader.foreground.is_some(),
                "a different command cannot complete the Shell activation"
            );
            reader.on_platform_event(reply(current, false), window, cx);
            assert!(
                reader.foreground.is_none(),
                "a native failure must retire the current request"
            );
            assert!(
                reader.tabs.is_empty(),
                "foreground feedback does not open or select files"
            );
        })
    });
}

pub(super) fn hover_outline(
    surface: &mut VisualTestContext,
    at: gpui_kit::Point<gpui_kit::Pixels>,
) {
    surface.simulate_mouse_move(at, None, Modifiers::default());
    surface.executor().advance_clock(Duration::from_millis(210));
    surface
        .refresh()
        .expect("expand outline after resting on the marks");
    finish_outline_reveal(surface);
}

fn finish_outline_reveal(surface: &mut VisualTestContext) {
    surface.executor().advance_clock(Duration::from_millis(170));
    surface.update(|window, cx| window.simulate_next_frame(cx));
    surface.run_until_parked();
    surface
        .refresh()
        .expect("paint the completed outline reveal");
    let card = surface
        .debug_bounds("markdown-outline-panel")
        .expect("expanded outline");
    assert_eq!(surface.debug_bounds("markdown-outline-reveal"), Some(card));
}

#[gpui_kit::test]
fn markdown_reader_large_document_avoids_eager_full_layout_and_resize_stalls(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().expect("create large markdown fixture directory");
    let path = directory.path().join("large-spec.md");
    let mut content = String::with_capacity(512 * 1024);
    for section in 0..200 {
        content.push_str(&format!(
            "## Section {section}\n\nParagraph {section} with **bold**, `inline_code`, and enough Chinese and English prose to exercise realistic wrapping across multiple visual lines in the Markdown reader.\n\n| Key | Value | Notes |\n| --- | --- | --- |\n| item-{section}-a | 1024 | alpha row |\n| item-{section}-b | 2048 | beta row |\n\n```rust\nfn section_{section}(input: usize) -> usize {{\n    let value = input.wrapping_mul(31).wrapping_add({section});\n    value ^ (value >> 7)\n}}\n```\n\n"
        ));
    }
    std::fs::write(&path, &content).expect("write large markdown fixture");
    let (reader, surface) = open_fixture(cx);
    surface.simulate_resize(size(px(1100.), px(720.)));

    let t_open = Instant::now();
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.open_paths(vec![path.clone()], None, Uuid::new_v4(), window, cx);
        });
    });
    surface.run_until_parked();
    let open_ms = t_open.elapsed().as_millis();

    let t_draw = Instant::now();
    surface.refresh().expect("initial draw of large document");
    surface.run_until_parked();
    surface.refresh().expect("settled draw of large document");
    let draw_ms = t_draw.elapsed().as_millis();

    let (block_count, bottom_measured_at_top, max_scroll_y) = surface.read(|cx| {
        let tab = reader.read(cx).active_tab().expect("active large tab");
        let list = tab.view.read(cx).list_state();
        let count = list.item_count();
        (
            count,
            count > 0 && list.bounds_for_item(count - 1).is_some(),
            list.max_offset_for_scrollbar().y,
        )
    });

    let t_resize = Instant::now();
    surface.simulate_resize(size(px(860.), px(720.)));
    surface.refresh().expect("redraw after resize");
    let resize_ms = t_resize.elapsed().as_millis();

    // Jumping to a distant heading in a lazy-measured large document scrolls near the bottom.
    surface.update(|_, cx| {
        reader.update(cx, |reader, cx| reader.reveal_heading("section-199", cx));
    });
    surface.refresh().expect("render jumped bottom section");
    let jumped_top = surface.read(|cx| {
        reader
            .read(cx)
            .active_tab()
            .expect("active large tab")
            .view
            .read(cx)
            .list_state()
            .logical_scroll_top()
            .item_ix
    });

    let t_code = Instant::now();
    choose_mode(surface, 0);
    let code_ms = t_code.elapsed().as_millis();

    let t_edit = Instant::now();
    surface.simulate_keystrokes("ctrl-end");
    surface.simulate_input("Tail edit");
    surface.run_until_parked();
    let edit_ms = t_edit.elapsed().as_millis();

    eprintln!(
        "[LARGE_MD_BENCH] bytes={} blocks={} open_ms={} draw_ms={} resize_ms={} code_ms={} edit_ms={} bottom_measured_at_top={} jumped_top={} max_scroll_y={:?}",
        content.len(),
        block_count,
        open_ms,
        draw_ms,
        resize_ms,
        code_ms,
        edit_ms,
        bottom_measured_at_top,
        jumped_top,
        max_scroll_y
    );

    assert!(block_count >= 600, "fixture has many blocks: {block_count}");
    assert!(
        max_scroll_y > px(5000.),
        "scrollbar total height must reflect off-screen blocks: {max_scroll_y:?}"
    );
    assert!(
        !bottom_measured_at_top,
        "large markdown open must not eagerly measure far off-screen blocks on UI thread"
    );
    assert!(
        jumped_top > 500,
        "jumping to a distant heading in a lazy-measured large document must scroll near the bottom: {jumped_top}"
    );

    // Code-mode edits keep draft dirty without eagerly re-rendering hidden preview;
    // switching back to Preview flushes the edited text.
    assert!(surface.read(|cx| {
        let tab = reader.read(cx).active_tab().expect("active large tab");
        tab.draft.dirty()
            && !tab
                .view
                .read(cx)
                .rendered_text()
                .as_str()
                .contains("Tail edit")
    }));
    choose_mode(surface, 2);
    assert!(surface.read(|cx| {
        reader
            .read(cx)
            .active_tab()
            .expect("active large tab")
            .view
            .read(cx)
            .rendered_text()
            .as_str()
            .contains("Tail edit")
    }));
}

#[gpui_kit::test]
fn markdown_reader_large_table_document_virtualizes_rows_and_scrolls_smoothly(
    cx: &mut TestAppContext,
) {
    let directory = tempfile::tempdir().expect("create large table markdown fixture directory");
    let path = directory.path().join("large-table.md");
    let mut content = String::with_capacity(256 * 1024);
    content.push_str("# 天赋树测试表\n\n## 一、核心天赋\n\n| 名称 | 类型 | 职业 | 升华 | 效果 | 节点ID |\n| --- | --- | --- | --- | --- | --- |\n");
    for row in 0..1200 {
        content.push_str(&format!(
            "| 天赋节点{row} | 小天赋 | 游侠 | 锐眼 | 攻击速度提高 4%<br>闪避值提高 12% 并附带 `node_{row}` 词缀 | passive_small_node_{row:04} |\n"
        ));
    }
    content.push_str("\n## 二、结尾说明\n\n表格之后的正文段落。\n");
    std::fs::write(&path, &content).expect("write large table fixture");

    let t_project = Instant::now();
    let (headings, _) = document::project(&path, &content);
    let project_ms = t_project.elapsed().as_millis();
    assert_eq!(headings.len(), 3);

    // Also measure document::project on the real user sample when available on this workstation.
    let real_sample = std::path::PathBuf::from(r"D:\Temp\poe2-data\PoE2天赋树全表.md");
    if let Ok(real_text) = std::fs::read_to_string(&real_sample) {
        let t_real_project = Instant::now();
        let (real_headings, _) = document::project(&real_sample, &real_text);
        let real_project_ms = t_real_project.elapsed().as_millis();
        eprintln!(
            "[POE2_REAL_SAMPLE] bytes={} headings={} document_project_ms={}",
            real_text.len(),
            real_headings.len(),
            real_project_ms
        );
    }

    let (reader, surface) = open_fixture(cx);
    surface.simulate_resize(size(px(1100.), px(720.)));

    let t_open = Instant::now();
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.open_paths(vec![path.clone()], None, Uuid::new_v4(), window, cx);
        });
    });
    surface.run_until_parked();
    let open_ms = t_open.elapsed().as_millis();

    let t_draw = Instant::now();
    surface.refresh().expect("initial draw of large table");
    surface.run_until_parked();
    surface.refresh().expect("settled draw of large table");
    let draw_ms = t_draw.elapsed().as_millis();

    let pane = surface
        .debug_bounds("markdown-prose-viewport")
        .expect("preview viewport");
    let mut scroll_frame_ms = Vec::new();
    for _ in 0..5 {
        let t_step = Instant::now();
        surface.simulate_event(gpui_kit::ScrollEvent {
            position: pane.center(),
            delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-480.))),
            modifiers: Modifiers::default(),
            touch_phase: gpui_kit::TouchPhase::Moved,
            source: Default::default(),
        });
        surface.refresh().expect("scroll frame");
        surface.run_until_parked();
        scroll_frame_ms.push(t_step.elapsed().as_millis());
    }
    let max_scroll_ms = scroll_frame_ms.iter().copied().max().unwrap_or(0);

    let t_resize = Instant::now();
    surface.simulate_resize(size(px(860.), px(720.)));
    surface.refresh().expect("resize frame");
    let resize_ms = t_resize.elapsed().as_millis();

    eprintln!(
        "[LARGE_TABLE_MD_BENCH] rows=1200 bytes={} project_ms={} open_ms={} draw_ms={} scroll_ms={:?} max_scroll_ms={} resize_ms={}",
        content.len(),
        project_ms,
        open_ms,
        draw_ms,
        scroll_frame_ms,
        max_scroll_ms,
        resize_ms
    );

    // Must not stall for seconds per frame when scrolling through a 1200-row table.
    assert!(
        max_scroll_ms < 250,
        "scrolling a 1200-row markdown table stalled: max_scroll_ms={max_scroll_ms} ({scroll_frame_ms:?})"
    );
    assert!(
        draw_ms < 1500,
        "initial draw of a 1200-row markdown table stalled: draw_ms={draw_ms}"
    );
    // Chunked GFM table parsing must preserve all rows and inline text end-to-end.
    assert!(surface.read(|cx| {
        let rendered = reader
            .read(cx)
            .active_tab()
            .expect("active large table tab")
            .view
            .read(cx)
            .rendered_text();
        let text = rendered.as_str();
        text.contains("天赋节点0")
            && text.contains("天赋节点1199")
            && text.contains("node_1199")
            && text.contains("表格之后的正文段落。")
    }));
}

#[test]
fn markdown_reader_case_insensitive_search_handles_unicode_case_length_changes_safely() {
    let haystack = "İstanbul alpha Kelvin HELLO world İSTANBUL";
    let alpha = find_case_insensitive_ranges(haystack, "ALPHA");
    assert_eq!(alpha.len(), 1);
    assert_eq!(&haystack[alpha[0].clone()], "alpha");

    let kelvin = find_case_insensitive_ranges(haystack, "kelvin");
    assert_eq!(kelvin.len(), 1);
    assert_eq!(&haystack[kelvin[0].clone()], "Kelvin");

    let istanbul = find_case_insensitive_ranges(haystack, "İSTANBUL");
    assert_eq!(istanbul.len(), 2);
    assert_eq!(&haystack[istanbul[0].clone()], "İstanbul");
    assert_eq!(&haystack[istanbul[1].clone()], "İSTANBUL");

    let dotted_i = find_case_insensitive_ranges("İstanbul", "i");
    assert_eq!(dotted_i.len(), 1);
    assert_eq!(&"İstanbul"[dotted_i[0].clone()], "İ");
}

#[gpui_kit::test]
fn markdown_reader_find_case_insensitive_in_code_mode_and_conflict_resolution_actions(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().expect("create code-find and conflict fixture");
    let path = dir.path().join("notes.md");
    std::fs::write(&path, "# Title\n\nAlpha beta ALPHA gamma\n").expect("seed notes.md");

    let (reader, surface) = open_fixture(cx);
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.open_paths(vec![path.clone()], None, Uuid::new_v4(), window, cx);
        });
    });
    surface.run_until_parked();
    surface.refresh().expect("initial preview rendered");

    // 1. Switch to Mode::Code and run case-insensitive Ctrl+F search + step.
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.set_mode(edit::Mode::Code, window, cx);
            reader.set_find_visible(true, window, cx);
        });
    });
    surface.refresh().expect("code mode with find bar");
    surface.simulate_input("alpha");
    surface.run_until_parked();
    let (first_range, second_range) = surface.read(|cx| {
        let r = reader.read(cx);
        let find = r.find.as_ref().expect("code mode find matches");
        assert_eq!(
            find.ranges.len(),
            2,
            "case-insensitive finds Alpha and ALPHA"
        );
        assert_eq!(&find.text.as_str()[find.ranges[0].clone()], "Alpha");
        assert_eq!(&find.text.as_str()[find.ranges[1].clone()], "ALPHA");
        let editor = r
            .active_tab()
            .and_then(|tab| tab.draft.source())
            .expect("source editor");
        assert_eq!(
            editor.read(cx).selected_range(),
            find.ranges[0],
            "first match selected in Code editor"
        );
        (find.ranges[0].clone(), find.ranges[1].clone())
    });

    surface.update(|_, cx| {
        reader.update(cx, |reader, cx| reader.step_find(1, cx));
    });
    surface.run_until_parked();
    surface.read(|cx| {
        let r = reader.read(cx);
        let editor = r
            .active_tab()
            .and_then(|tab| tab.draft.source())
            .expect("source editor");
        assert_eq!(
            editor.read(cx).selected_range(),
            second_range,
            "stepping find advances selection in Code editor"
        );
        assert_ne!(first_range, second_range);
    });

    // 2. Make draft dirty via real editor input, modify file externally, attempt Save -> surfaces conflict bar!
    let edit_source = |surface: &mut VisualTestContext, replacement: &str| {
        use gpui_kit::Focusable as _;
        surface.update(|window, cx| {
            reader.update(cx, |reader, cx| {
                let editor = reader
                    .active_tab()
                    .and_then(|tab| tab.draft.source())
                    .cloned()
                    .expect("source editor");
                editor.read(cx).focus_handle(cx).focus(window, cx);
            });
        });
        surface.refresh().expect("focused source editor");
        surface.simulate_keystrokes("ctrl-a");
        surface.simulate_input(replacement);
        surface.run_until_parked();
    };
    edit_source(surface, "Local draft content");
    assert!(surface.read(|cx| reader.read(cx).active_tab().expect("tab").draft.dirty()));
    std::fs::write(&path, "# Title\n\nExternal disk content\n").expect("external write");
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| reader.save(window, cx));
    });
    surface.run_until_parked();
    surface.refresh().expect("conflict bar rendered");

    assert!(
        surface.debug_bounds("markdown-conflict-bar").is_some(),
        "conflict action bar must appear on dirty external modification"
    );
    assert!(surface.debug_bounds("markdown-conflict-reload").is_some());
    assert!(
        surface
            .debug_bounds("markdown-conflict-overwrite")
            .is_some()
    );
    assert!(surface.debug_bounds("markdown-conflict-save-as").is_some());

    // 3. Test "另存为…" via save_as_tab preserves external file and saves draft to new file.
    let copy_path = dir.path().join("notes-copy.md");
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            let tab_id = reader.active_tab().expect("active tab").id;
            reader.save_as_tab(tab_id, copy_path.clone(), window, cx);
        });
    });
    surface.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&copy_path).expect("saved copy"),
        "Local draft content"
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("original external content untouched"),
        "# Title\n\nExternal disk content\n"
    );
    assert!(surface.read(|cx| !reader.read(cx).active_tab().expect("tab").external_conflict));

    // 4. Trigger conflict again on copy_path and test "覆盖保存" + "重载文件".
    edit_source(surface, "Overwrite draft");
    std::fs::write(&copy_path, "# Title\n\nExternal v2\n").expect("external v2");
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| reader.save(window, cx));
    });
    surface.run_until_parked();
    assert!(surface.read(|cx| reader.read(cx).active_tab().expect("tab").external_conflict));

    // Click "覆盖保存" -> writes draft and clears conflict.
    surface.refresh().expect("conflict bar rendered again");
    let overwrite = surface
        .debug_bounds("markdown-conflict-overwrite")
        .expect("overwrite button");
    surface.simulate_click(overwrite.center(), Modifiers::default());
    surface.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&copy_path).expect("overwritten file"),
        "Overwrite draft"
    );
    assert!(surface.read(|cx| {
        let tab = reader.read(cx).active_tab().expect("tab");
        !tab.external_conflict && !tab.draft.dirty()
    }));

    // Trigger conflict once more and click "重载文件" -> discards draft and loads external disk text.
    edit_source(surface, "Discard me");
    std::fs::write(&copy_path, "# Title\n\nReloaded from disk\n").expect("external v3");
    surface.update(|window, cx| {
        reader.update(cx, |reader, cx| reader.save(window, cx));
    });
    surface.run_until_parked();
    surface.refresh().expect("conflict bar for reload");
    let reload = surface
        .debug_bounds("markdown-conflict-reload")
        .expect("reload button");
    surface.simulate_click(reload.center(), Modifiers::default());
    surface.run_until_parked();
    surface.read(|cx| {
        let tab = reader.read(cx).active_tab().expect("tab");
        assert!(!tab.external_conflict);
        assert!(!tab.draft.dirty());
        assert_eq!(tab.document.text, "# Title\n\nReloaded from disk\n");
    });
}
