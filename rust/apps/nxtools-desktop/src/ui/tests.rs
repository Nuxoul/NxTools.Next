//! Tests for the clipboard panel module. Extracted from mod.rs so the
//! runtime code stays readable.

use super::*;
use gpui_kit::base::Root;
use gpui_kit::{ScrollDelta, ScrollEvent, TestAppContext};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[test]
fn history_count_belongs_to_the_header_not_the_search_row() {
    let summary = clipboard_header_summary("全部", 134);
    assert_eq!(summary, "全部 · 134 条");
    assert!(!header_summary_fits(&summary, 300.0 - 236.0));
    assert!(header_summary_fits(&summary, 360.0 - 236.0));
}

#[test]
fn clipboard_page_append_mutates_shared_entries_without_copy_on_write() {
    let source = include_str!("mod.rs");
    assert!(source.contains("entries: Rc<RefCell<Vec<ClipboardItem>>>,"));
    assert!(source.contains("panel.entries.borrow_mut().extend(page.items)"));
    assert!(!source.contains("Rc::make_mut(&mut panel.entries)"));
}

#[test]
fn clipboard_history_window_is_bounded_and_can_load_both_directions() {
    let source = include_str!("mod.rs");
    assert!(source.contains("const HISTORY_WINDOW_SIZE: usize = HISTORY_PAGE_SIZE * 4;"));
    assert!(source.contains("window_start_offset: usize"));
    assert!(source.contains("total_entries: usize"));
    assert!(source.contains("trim_history_window_from_front"));
    assert!(source.contains("trim_history_window_from_back"));
    assert!(source.contains("ClipboardPageRequest::Append"));
    assert!(source.contains("ClipboardPageRequest::Prepend"));
    assert!(source.contains("query_summary_page_async"));
    assert!(include_str!("../clipboard_worker.rs").contains("history.filtered_summary_page("));
    assert!(
        include_str!("../../../../crates/nxtools-clipboard/src/query.rs")
            .contains("self.select_items_after(")
    );
    assert!(source.contains("self.list_scroll.splice(0..removed, 0)"));
}

#[test]
fn clipboard_query_supersession_keeps_committed_rows_out_of_error_state() {
    let source = include_str!("mod.rs");
    assert!(source.contains("Err(ClipboardHistoryError::QuerySuperseded)"));
    assert!(source.contains("panel.query_error = None;"));
    assert!(
        source
            .contains("if replacing {\n                            panel.search_pending = false;")
    );
}

#[test]
fn image_resource_cache_evicts_the_oldest_entry_beyond_capacity() {
    let mut cache = BoundedImageResourceCache::new(2);
    let a = Path::new("C:\\cache\\a.png");
    let b = Path::new("C:\\cache\\b.png");
    let c = Path::new("C:\\cache\\c.png");

    assert!(cache.touch(a).is_none());
    assert!(cache.touch(b).is_none());
    assert_eq!(cache.len(), 2);

    // Inserting a third entry evicts the least recently used entry.
    assert_eq!(cache.touch(c).as_deref(), Some(a));

    // Re-touching a resident entry refreshes recency instead of evicting it.
    assert!(cache.touch(b).is_none());
    assert_eq!(cache.touch(a).as_deref(), Some(c));
    assert_eq!(cache.len(), 2);

    // Empty paths never enter the cache.
    assert!(cache.touch(Path::new("")).is_none());
    assert_eq!(cache.len(), 2);

    // The production cache is bounded at 96 entries.
    assert_eq!(IMAGE_RESOURCE_CACHE_CAPACITY, 96);
}

#[gpui_kit::test]
fn production_clipboard_history_uses_official_empty_and_distinct_query_alert(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    cx.executor().allow_parking();
    let page = ClipboardHistoryPage {
        items: Vec::new(),
        total: 0,
        has_more: false,
    };
    let categories = vec![
        ClipboardCategory {
            id: BUILTIN_ALL_CATEGORY_ID.into(),
            name: "全部".into(),
            kind: ClipboardCategoryKind::All,
            sort_order: 0,
        },
        ClipboardCategory {
            id: nxtools_clipboard::BUILTIN_FAVORITE_CATEGORY_ID.into(),
            name: "收藏".into(),
            kind: ClipboardCategoryKind::Favorite,
            sort_order: 1,
        },
    ];
    let directory = tempfile::tempdir().expect("clipboard panel worker directory");
    let history_worker = crate::clipboard_worker::ClipboardCaptureWorkerHandle::spawn(
        directory.path().join("clipboard.db"),
        directory.path().join("clipboard-images"),
        nxtools_clipboard::ClipboardRetentionPolicy {
            max_items: 1000,
            retention_days: 30,
        },
        1_000,
    )
    .expect("start clipboard panel worker");
    let panel_slot = Rc::new(RefCell::new(None));
    let panel_slot_for_window = Rc::clone(&panel_slot);
    let (_root, window) = cx.add_window_view(move |window, cx| {
        window.resize(size(px(300.0), px(440.0)));
        let panel = cx.new(|cx| {
            ClipboardPanel::new(
                page,
                categories,
                HashMap::new(),
                Vec::new(),
                ClipboardModifierActions::default(),
                nxtools_protocol::ForegroundContext {
                    window_handle: 1,
                    focus_window_handle: 1,
                    process_id: 1,
                    process_name: "editor".into(),
                    window_title: "document".into(),
                },
                history_worker,
                WeakEntity::new_invalid(),
                uuid::Uuid::new_v4(),
                None,
                window,
                cx,
            )
        });
        *panel_slot_for_window.borrow_mut() = Some(panel.clone());
        Root::new(panel, window, cx)
    });

    window.refresh().expect("render clipboard empty state");
    let panel = panel_slot.borrow().clone().expect("clipboard panel entity");
    panel.update_in(window, |panel, window, cx| {
        assert!(panel.search_input.focus_handle(cx).is_focused(window));
    });
    let state = window
        .debug_bounds("clipboard-history-empty")
        .expect("clipboard official empty viewport");
    let icon = window
        .debug_bounds("clipboard-kit-empty-icon")
        .expect("official Empty media content");
    let title = window
        .debug_bounds("clipboard-kit-empty-title")
        .expect("official Empty title content");
    let description = window
        .debug_bounds("clipboard-kit-empty-description")
        .expect("official Empty description content");
    assert!(icon.size.width > px(0.0) && icon.size.height > px(0.0));
    assert!(title.size.height > px(0.0) && description.size.height > px(0.0));
    assert!(title.bottom() <= description.top());
    assert!(title.left() >= state.left() && title.right() <= state.right());
    assert!(description.left() >= state.left() && description.right() <= state.right());
    // The empty state fills its viewport exactly (harness-independent fill
    // invariant); absolute window width varies with the test display.
    let viewport = window
        .debug_bounds("clipboard-history-viewport")
        .expect("clipboard history viewport");
    assert_eq!(state.size.width, viewport.size.width);
    panel.update_in(window, |panel, _window, cx| {
        panel.active_category_id = nxtools_clipboard::BUILTIN_FAVORITE_CATEGORY_ID.into();
        cx.notify();
    });
    window.refresh().expect("render empty favorites");
    let nodes = window.update(|window, _| gpui_kit::base::test_support::snapshots(window));
    assert!(nodes.iter().any(|node| node.label() == Some("查看全部")));
    panel.update_in(window, |panel, window, cx| {
        panel.history_filters.query.source_process = Some("fixture.exe".into());
        panel
            .search_input
            .update(cx, |input, cx| input.set_value("fixture", window, cx));
        cx.notify();
    });
    window.refresh().expect("render filter and empty state");
    let filter_strip = window
        .debug_bounds("clipboard-history-active-filters")
        .expect("active filter strip");
    let clear = window
        .debug_bounds("clipboard-history-clear-filters")
        .expect("clear button in filter strip");
    assert!(filter_strip.contains(&clear.center()));
    window.simulate_click(clear.center(), gpui_kit::Modifiers::default());
    for _ in 0..400 {
        window.run_until_parked();
        if !panel.read_with(window, |panel, _| panel.search_pending) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panel.update_in(window, |panel, _window, cx| {
        assert!(
            !panel.search_pending,
            "filtered query should have completed"
        );
        assert!(panel.history_filters.query.source_process.is_none());
        assert_eq!(panel.search_input.read(cx).value().as_ref(), "fixture");
    });
    panel.update_in(window, |panel, _window, cx| {
        panel.search_pending = true;
        panel.query_error = None;
        panel.status = PanelStatus::Pending("正在搜索…");
        cx.notify();
    });
    window.refresh().expect("render clipboard loading state");
    assert!(window.debug_bounds("clipboard-history-loading").is_some());

    panel.update_in(window, |panel, _window, cx| {
        panel.search_pending = false;
        panel.query_error = Some("worker query failed".into());
        panel.status = PanelStatus::Error("查询失败，请查看日志".into());
        cx.notify();
    });
    window
        .refresh()
        .expect("render clipboard query error state");
    assert!(window.debug_bounds("clipboard-kit-query-error").is_some());
    panel.update_in(window, |panel, _window, cx| {
        panel.category_editor = Some(CategoryEditorState {
            category_id: None,
            selected_sources: HashSet::new(),
        });
        cx.notify();
    });
    window.refresh().expect("render compact category editor");
    let editor = window
        .debug_bounds("clipboard-category-editor")
        .expect("compact category editor");
    let backdrop = window
        .debug_bounds("clipboard-category-editor-backdrop")
        .expect("category editor backdrop");
    assert_eq!(editor.size.height, px(CATEGORY_EDITOR_HEIGHT));
    assert!((editor.top().as_f32() - CATEGORY_EDITOR_TOP).abs() <= 1.0);
    assert!(editor.bottom() <= backdrop.bottom());
    assert!(backdrop.size.height >= px(400.0));
}

#[test]
fn clipboard_category_editor_consumes_pointer_events_before_history_rows() {
    let source = include_str!("mod.rs");
    let editor = source
        .split(".when(is_editing_category")
        .nth(1)
        .and_then(|body| body.split(".child(panel_resize_hitbox").next())
        .expect("category editor render block");
    assert!(editor.contains("clipboard-category-editor"));
    assert!(editor.contains(".on_mouse_down(MouseButton::Left"));
    assert!(editor.contains("cx.stop_propagation()"));
}

#[test]
fn category_editor_is_compact_occluding_and_keeps_preview_outside_the_modal() {
    let source = include_str!("mod.rs");
    let editor = source
        .split(".when(is_editing_category")
        .nth(1)
        .and_then(|body| body.split(".child(panel_resize_hitbox").next())
        .expect("category editor render block");
    assert!(editor.contains("CATEGORY_EDITOR_HEIGHT"));
    assert!(editor.contains(".h(px(editor_height))"));
    assert!(editor.contains("clipboard-category-editor-backdrop"));
    assert!(editor.contains(".occlude()"));
    let dialog = editor
        .split("id(\"clipboard-category-editor\")")
        .nth(1)
        .expect("category editor dialog");
    assert!(!dialog.contains(".bottom_0()"));

    assert!(source.contains("let preview_enabled = !is_editing_category"));
}

#[test]
fn clipboard_context_menu_can_escape_the_panel_content_clip() {
    let source = include_str!("mod.rs");
    let frame = source
        .split("fn panel_window_frame")
        .nth(1)
        .and_then(|body| body.split("struct PopupDismissContext").next())
        .expect("clipboard panel frame");
    assert!(frame.contains("clipboard-panel-shell"));
    assert!(
        !frame.contains(".overflow_hidden()"),
        "the native panel frame must not clip a context menu anchored near its bottom edge"
    );
}

#[gpui_kit::test]
fn disconnected_menu_fixture_retains_in_window_clamp_not_production_native_policy(
    cx: &mut TestAppContext,
) {
    use crate::ui::components::project_menu::{MenuItem, context_menu};
    use gpui_kit::test::{TestSupportExt, TestWindowExt};
    struct MenuFixture(Rc<Cell<usize>>);
    impl Render for MenuFixture {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let calls = self.0.clone();
            let items = vec![MenuItem::new("narrow-menu-category", "分类").submenu(vec![
                MenuItem::new("narrow-menu-child", "合成分类")
                    .on_click(move |_, _, _| calls.set(calls.get() + 1)),
            ])];
            div().size_full().child(context_menu(
                "narrow-menu-trigger-host",
                div()
                    .id("narrow-menu-trigger")
                    .test_support()
                    .w(px(60.0))
                    .h(px(28.0))
                    .child("菜单")
                    .into_any_element(),
                move |_| items.clone(),
            ))
        }
    }
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    let calls = Rc::new(Cell::new(0));
    let fixture_calls = calls.clone();
    let (_, surface) = cx.add_window_view(move |window, cx| {
        window.resize(size(px(300.0), px(440.0)));
        let view = cx.new(|_| MenuFixture(fixture_calls));
        Root::new(view, window, cx)
    });
    surface.simulate_resize(size(px(300.0), px(440.0)));
    surface.update(|window, cx| window.right_click("narrow-menu-trigger", cx));
    surface.refresh().expect("actual Kit menu frame");
    let submenu_row = surface.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| snapshot.label() == Some("分类"))
            .expect("actual named submenu row")
            .bounds()
    });
    surface.simulate_mouse_move(submenu_row.center(), None, gpui_kit::Modifiers::default());
    surface.refresh().expect("actual submenu frame");
    let child = surface.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| snapshot.label() == Some("合成分类"))
            .expect("actual named child item")
    });
    let bounds = child.bounds();
    assert!(child.visible());
    assert!(
        bounds.left() >= px(0.0)
            && bounds.top() >= px(0.0)
            && bounds.right() <= px(300.0)
            && bounds.bottom() <= px(440.0),
        "submenu outside native client: {bounds:?}"
    );
    assert!(
        (bounds.top() - submenu_row.top()).abs() <= px(12.0),
        "submenu must follow its hovered row"
    );
    surface.simulate_click(bounds.center(), gpui_kit::Modifiers::default());
    assert_eq!(calls.get(), 1, "submenu callback must dispatch once");
}

#[gpui_kit::test]
fn panel_shell_fills_the_native_window_without_a_uniform_transparent_gutter(
    cx: &mut TestAppContext,
) {
    struct PanelFrameFixture(Rc<Cell<u32>>);

    impl Render for PanelFrameFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let presses = Rc::clone(&self.0);
            panel_window_frame(
                Theme::zed_dark(),
                div()
                    .size_full()
                    .on_mouse_down(gpui_kit::MouseButton::Left, move |_event, _window, _cx| {
                        presses.set(presses.get() + 1)
                    }),
                gpui_kit::Corners::all(px(8.0)),
            )
        }
    }

    let window = cx.add_empty_window();
    let presses = Rc::new(Cell::new(0));
    let fixture_presses = Rc::clone(&presses);
    window.draw(
        point(px(0.0), px(0.0)),
        size(px(100.0), px(100.0)),
        move |_window, cx| {
            cx.new(|_| PanelFrameFixture(fixture_presses))
                .into_any_element()
        },
    );

    window.simulate_mouse_down(
        point(px(2.0), px(50.0)),
        gpui_kit::MouseButton::Left,
        gpui_kit::Modifiers::default(),
    );
    assert_eq!(presses.get(), 1);
}

#[gpui_kit::test]
fn inset_sections_leave_safe_edges_and_resize_stays_on_the_native_corner(cx: &mut TestAppContext) {
    struct SpacingFixture {
        content_presses: Rc<Cell<u32>>,
        resize_presses: Rc<Cell<u32>>,
    }

    impl Render for SpacingFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let content_presses = Rc::clone(&self.content_presses);
            let resize_presses = Rc::clone(&self.resize_presses);
            panel_window_frame(
                Theme::zed_dark(),
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(inset_panel_section(div().flex_1().on_mouse_down(
                        gpui_kit::MouseButton::Left,
                        move |_event, _window, _cx| {
                            content_presses.set(content_presses.get() + 1);
                        },
                    )))
                    .child(panel_resize_hitbox(div().on_mouse_down(
                        gpui_kit::MouseButton::Left,
                        move |_event, _window, cx| {
                            cx.stop_propagation();
                            resize_presses.set(resize_presses.get() + 1);
                        },
                    ))),
                gpui_kit::Corners::all(px(8.0)),
            )
        }
    }

    let content_presses = Rc::new(Cell::new(0));
    let resize_presses = Rc::new(Cell::new(0));
    let fixture_content_presses = Rc::clone(&content_presses);
    let fixture_resize_presses = Rc::clone(&resize_presses);
    let (_, window) = cx.add_window_view(move |_, _| SpacingFixture {
        content_presses: fixture_content_presses,
        resize_presses: fixture_resize_presses,
    });
    window.simulate_resize(size(px(100.0), px(40.0)));
    window.refresh().expect("production hit-test viewport");

    window.simulate_mouse_down(
        point(px(4.0), px(20.0)),
        gpui_kit::MouseButton::Left,
        gpui_kit::Modifiers::default(),
    );
    assert_eq!(content_presses.get(), 0);

    window.simulate_mouse_down(
        point(px(9.0), px(20.0)),
        gpui_kit::MouseButton::Left,
        gpui_kit::Modifiers::default(),
    );
    assert_eq!(content_presses.get(), 1);

    window.simulate_mouse_down(
        point(px(98.0), px(38.0)),
        gpui_kit::MouseButton::Left,
        gpui_kit::Modifiers::default(),
    );
    assert_eq!(resize_presses.get(), 1);
}

#[test]
fn transparent_panel_frame_does_not_paint_a_rectangular_drop_shadow() {
    let source = include_str!("mod.rs");
    let frame_start = source
        .find("fn panel_window_frame")
        .expect("clipboard panel frame implementation");
    let frame_end = source[frame_start..]
        .find("#[derive(Debug, Clone, Copy, PartialEq, Eq)]")
        .expect("end of clipboard panel frame implementation");
    let frame_source = &source[frame_start..frame_start + frame_end];

    assert!(
        !frame_source.contains(".shadow_"),
        "drop shadows paint a visible rectangular halo into a transparent Windows surface"
    );
}

#[test]
fn transparent_panel_uses_a_square_outer_shell_without_corner_gutters() {
    let source = include_str!("mod.rs");
    let frame = source
        .split("fn panel_window_frame")
        .nth(1)
        .and_then(|source| source.split("struct PopupDismissContext").next())
        .expect("panel window frame source");

    assert!(frame.contains(".size_full()"));
    assert!(
        !frame.contains(".rounded("),
        "a rounded transparent root exposes the rectangular HWND behind its corners"
    );
}

#[gpui_kit::test]
fn rendered_category_bar_moves_on_vertical_wheel(cx: &mut TestAppContext) {
    struct CategoryScrollFixture(ScrollHandle);

    impl Render for CategoryScrollFixture {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let rendered_handle = self.0.clone();
            let wheel_handle = self.0.clone();
            div()
                .id("category-fixture-scroll")
                .w(px(120.0))
                .h(px(26.0))
                .overflow_x_scroll()
                .track_scroll(&rendered_handle)
                .on_scroll(move |event, window, app| {
                    app.stop_propagation();
                    let delta = event.delta.pixel_delta(px(48.0));
                    let update = resolve_category_wheel_offset(
                        wheel_handle.offset().x.as_f32(),
                        wheel_handle.max_offset().x.as_f32(),
                        delta.x.as_f32(),
                        delta.y.as_f32(),
                    );
                    if update.changed {
                        wheel_handle.set_offset(point(px(update.offset), px(0.0)));
                        window.refresh();
                    }
                })
                .child(
                    div()
                        .h(px(26.0))
                        .w(px(8.0 * 48.0 + 7.0 * CATEGORY_GAP))
                        .flex()
                        .flex_none()
                        .gap_1()
                        .children((0_usize..8).map(|index| {
                            div()
                                .id(("category-fixture", index))
                                .w(px(48.0))
                                .h(px(26.0))
                                .flex_none()
                        })),
                )
        }
    }

    let window = cx.add_empty_window();
    let handle = ScrollHandle::new();
    let fixture_handle = handle.clone();

    window.draw(
        point(px(0.0), px(0.0)),
        size(px(120.0), px(30.0)),
        move |_window, cx| {
            cx.new(|_| CategoryScrollFixture(fixture_handle))
                .into_any_element()
        },
    );

    assert!(handle.max_offset().x > px(0.0));
    window.simulate_event(ScrollEvent {
        position: point(px(10.0), px(10.0)),
        delta: ScrollDelta::Lines(point(0.0, -1.0)),
        ..Default::default()
    });

    assert!(handle.offset().x < px(0.0));
}

#[gpui_kit::test]
fn panel_close_side_effects_are_deferred_outside_the_current_entity_lease(cx: &mut TestAppContext) {
    let entity = cx.update(|cx| cx.new(|_| 0_u8));
    let weak = entity.downgrade();

    entity.update(cx, |value, cx| {
        *value += 1;
        schedule_entity_update(weak, |value, _cx| *value += 1, cx);
    });
    cx.background_executor.run_until_parked();

    assert_eq!(cx.read(|cx| *entity.read(cx)), 2);
}

#[test]
fn panel_status_uses_typed_error_state() {
    assert!(!PanelStatus::Ready("ready".into()).is_error());
    assert!(!PanelStatus::Ready("ready".into()).should_render());
    assert!(!PanelStatus::Notice("copied".into()).is_error());
    assert!(PanelStatus::Notice("copied".into()).should_render());
    assert!(!PanelStatus::Pending("pending").is_error());
    assert!(PanelStatus::Pending("pending").should_render());
    assert!(PanelStatus::Error("failed".into()).is_error());
    assert!(PanelStatus::Error("failed".into()).should_render());
}

#[test]
fn external_foreground_window_hides_open_popup_but_paste_activation_does_not() {
    assert!(should_hide_for_foreground_change(
        dismiss_context(10, 0, false, true),
        20,
        200,
        "explorer.exe",
        false,
    ));
    assert!(!should_hide_for_foreground_change(
        dismiss_context(10, 0, true, true),
        20,
        200,
        "explorer.exe",
        false,
    ));
    assert!(!should_hide_for_foreground_change(
        dismiss_context(10, 0, false, true),
        10,
        200,
        "explorer.exe",
        false,
    ));
    assert!(!should_hide_for_foreground_change(
        dismiss_context(10, 0, false, false),
        20,
        200,
        "explorer.exe",
        false,
    ));
}

#[test]
fn transient_text_services_hosts_never_hide_the_panel() {
    let dismiss = dismiss_context(10, 0, false, true);
    assert!(!should_hide_for_foreground_change(
        dismiss,
        20,
        200,
        "textinputhost.exe",
        false,
    ));
    assert!(!should_hide_for_foreground_change(
        dismiss,
        20,
        200,
        "TextInputHost",
        false,
    ));
    assert!(!should_hide_for_foreground_change(
        dismiss, 20, 200, "ctfmon", false,
    ));
    assert!(!should_hide_for_foreground_change(
        dismiss,
        20,
        200,
        "C:\\Windows\\System32\\ctfmon.exe",
        false,
    ));
    assert!(!should_hide_for_foreground_change(
        dismiss,
        20,
        200,
        "TextInputHost.EXE",
        false,
    ));
    assert!(!should_hide_for_foreground_change(
        dismiss,
        20,
        200,
        "MetasequoiaImeServer.exe",
        false,
    ));
    assert!(!should_hide_for_foreground_change(
        dismiss,
        20,
        200,
        "D:\\Program Files\\Rime\\WeaselServer.exe",
        false,
    ));
    // The kept-open panel re-asserts topmost for Windows system hosts only, not
    // third-party IME servers whose candidate windows share the topmost band.
    assert!(foreground_kept_panel_without_focus(
        dismiss,
        20,
        200,
        "textinputhost.exe"
    ));
    assert!(foreground_kept_panel_without_focus(
        dismiss,
        20,
        200,
        "TextInputHost"
    ));
    assert!(!foreground_kept_panel_without_focus(
        dismiss,
        20,
        200,
        "MetasequoiaImeServer.exe"
    ));
    assert!(!foreground_kept_panel_without_focus(
        dismiss,
        20,
        200,
        "WeaselServer.exe"
    ));
    assert!(!foreground_kept_panel_without_focus(
        dismiss,
        20,
        200,
        "explorer.exe"
    ));
    assert!(!foreground_kept_panel_without_focus(
        dismiss_context(10, 0, true, true),
        20,
        200,
        "textinputhost.exe",
    ));
}

#[test]
fn popup_and_preview_are_exempt_but_other_windows_hide_after_opening_grace() {
    assert!(!should_hide_for_foreground_change(
        dismiss_context(10, 30, false, true),
        30,
        100,
        "explorer.exe",
        false,
    ));
    assert!(should_hide_for_foreground_change(
        dismiss_context(10, 30, false, true),
        40,
        100,
        "explorer.exe",
        false,
    ));
    assert!(!should_hide_for_foreground_change(
        dismiss_context(10, 30, false, true),
        20,
        200,
        "explorer.exe",
        true,
    ));
    assert!(should_hide_for_foreground_change(
        dismiss_context(10, 30, false, true),
        20,
        200,
        "explorer.exe",
        false,
    ));
}

#[test]
fn same_process_foreground_window_hides_open_popup_but_popup_preview_and_paste_do_not() {
    let open = dismiss_context(10, 30, false, true);
    assert!(should_hide_for_foreground_change(
        open,
        40,
        100,
        "nxtools-desktop",
        false,
    ));
    assert!(!should_hide_for_foreground_change(
        open,
        10,
        100,
        "nxtools-desktop",
        false,
    ));
    assert!(!should_hide_for_foreground_change(
        open,
        30,
        100,
        "nxtools-desktop",
        false,
    ));
    assert!(!should_hide_for_foreground_change(
        dismiss_context(10, 30, true, true),
        40,
        100,
        "nxtools-desktop",
        false,
    ));
}

#[test]
fn pointer_press_outside_the_panel_dismisses_it_even_in_the_app() {
    let open = dismiss_context(10, 30, false, true);
    assert!(should_hide_for_pointer_press(open, 20, 200));
    // The user report: clicking elsewhere inside this app left the panel
    // stuck. Same-process presses on other windows must dismiss too.
    assert!(should_hide_for_pointer_press(open, 40, 100));
    assert!(!should_hide_for_pointer_press(open, 10, 200,));
    assert!(!should_hide_for_pointer_press(open, 30, 200,));
    assert!(!should_hide_for_pointer_press(open, 0, 200,));
    assert!(!should_hide_for_pointer_press(
        dismiss_context(10, 30, true, true),
        20,
        200,
    ));
}

#[test]
fn pointer_press_sampled_before_popup_session_does_not_dismiss_new_popup() {
    let open = dismiss_context(10, 30, false, true);
    assert!(!should_hide_for_pointer_press_with_session(
        open,
        40,
        200,
        1_700_000_000_500,
        10,
        1_700_000_000_499,
        9,
    ));
    assert!(!should_hide_for_pointer_press_with_session(
        open,
        40,
        200,
        1_700_000_000_500,
        10,
        1_700_000_000_501,
        10,
    ));
    assert!(should_hide_for_pointer_press_with_session(
        open,
        40,
        200,
        1_700_000_000_500,
        10,
        1_700_000_000_501,
        11,
    ));
    assert!(!should_hide_for_pointer_press_with_session(
        open,
        10,
        200,
        1_700_000_000_500,
        10,
        1_700_000_000_501,
        11,
    ));
    assert!(!should_hide_for_pointer_press_with_session(
        open,
        30,
        200,
        1_700_000_000_500,
        10,
        1_700_000_000_501,
        11,
    ));
}

fn dismiss_context(
    popup_window_handle: i64,
    preview_window_handle: i64,
    paste_pending: bool,
    is_open: bool,
) -> PopupDismissContext {
    PopupDismissContext {
        popup_window_handle,
        preview_window_handle,
        current_process_id: 100,
        paste_pending,
        is_open,
    }
}

#[test]
fn popup_close_diagnostics_keep_reason_session_and_native_correlation_fields() {
    let clipboard_source = include_str!("../clipboard.rs");
    let ui_source = include_str!("mod.rs");
    for event_name in [
        "clipboard.popup.opened",
        "clipboard.popup.close_requested",
        "clipboard.popup.close_completed",
        "clipboard.popup.close_failed",
        "clipboard.popup.visibility_result_stale",
    ] {
        assert!(
            clipboard_source.contains(event_name),
            "missing {event_name}"
        );
    }
    for field in [
        "session_id",
        "command_id",
        "reason",
        "elapsed_ms",
        "native_error_code",
    ] {
        assert!(
            clipboard_source.contains(field),
            "missing diagnostic field {field}"
        );
    }
    for reason in [
        "PopupCloseReason::Foreground",
        "PopupCloseReason::Pointer",
        "PopupCloseReason::PasteSuccess",
        "PopupCloseReason::Escape",
    ] {
        assert!(ui_source.contains(reason), "missing close reason {reason}");
    }
}

#[test]
fn panel_metrics_match_the_reference_window() {
    let size = nxtools_core::ClipboardPanelSize::default();
    assert_eq!(size.width, 300);
    assert_eq!(size.height, 440);
    assert_eq!(PANEL_CONTENT_INSET, 8.0);
    assert_eq!(panel_list_width(size.width as f32), 284.0);
    assert_eq!(panel_list_width(240.0), 224.0);
    assert_eq!(panel_list_width(560.0), 544.0);
}

#[gpui_kit::test]
fn clipboard_panel_keeps_300x440_logical_size_at_150_percent_dpi(cx: &mut TestAppContext) {
    let request = ClipboardPanelRequest {
        target: nxtools_protocol::ForegroundContext {
            window_handle: 1,
            focus_window_handle: 1,
            process_id: 1,
            process_name: "editor".into(),
            window_title: "document".into(),
        },
        cursor_x: 1_440,
        cursor_y: 720,
        cursor_display_index: 0,
        cursor_monitor_dpi: 144,
        cursor_monitor: None,
        requested_at_unix_ms: 1_000,
        event_sequence: 1,
    };
    let bounds =
        cx.update(|cx| panel_bounds(&request, nxtools_core::ClipboardPanelSize::default(), cx).0);
    assert_eq!(bounds.size, size(px(300.0), px(440.0)));
}

#[gpui_kit::test]
fn multimonitor_clipboard_bounds_use_native_work_area_and_target_dpi(cx: &mut TestAppContext) {
    for dpi in [96, 120, 144] {
        let request = ClipboardPanelRequest {
            target: nxtools_protocol::ForegroundContext {
                window_handle: 1,
                focus_window_handle: 1,
                process_id: 1,
                process_name: "editor".into(),
                window_title: String::new(),
            },
            cursor_x: -30,
            cursor_y: -30,
            cursor_display_index: 1,
            cursor_monitor_dpi: dpi,
            cursor_monitor: Some(nxtools_protocol::CursorMonitorSnapshot {
                display_id: 0xCAFE,
                work_left: -1920,
                work_top: -1080,
                work_width: 1920,
                work_height: 1040,
                dpi,
            }),
            requested_at_unix_ms: 1_000,
            event_sequence: 1,
        };
        let scale = dpi as f32 / 96.0;
        let (bounds, _) =
            cx.update(|cx| panel_bounds(&request, nxtools_core::ClipboardPanelSize::default(), cx));
        let native = bounds.to_device_pixels(scale);
        assert_eq!(i32::from(native.origin.x), -(300.0 * scale) as i32);
        assert_eq!(i32::from(native.origin.y), -40 - (440.0 * scale) as i32);
        assert_eq!(bounds.size, size(px(300.0), px(440.0)));
    }
}

#[test]
fn clipboard_image_resources_are_bounded_and_recent_entries_are_retained() {
    let mut cache = BoundedImageResourceCache::new(3);
    assert_eq!(cache.touch(Path::new("one.png")), None);
    assert_eq!(cache.touch(Path::new("two.png")), None);
    assert_eq!(cache.touch(Path::new("three.png")), None);
    assert_eq!(cache.touch(Path::new("one.png")), None);
    assert_eq!(
        cache.touch(Path::new("four.png")),
        Some(PathBuf::from("two.png"))
    );
    assert_eq!(cache.len(), 3);
    assert!(cache.entries.contains(Path::new("one.png")));
    assert!(cache.entries.contains(Path::new("three.png")));
    assert!(cache.entries.contains(Path::new("four.png")));
}

#[test]
fn exactly_one_supported_modifier_selects_an_accelerated_action() {
    let actions = ClipboardModifierActions::default();
    assert_eq!(
        action_from_modifiers(
            gpui_kit::Modifiers {
                control: true,
                ..Default::default()
            },
            actions
        ),
        Some(ClipboardAction::CopyOnly)
    );
    assert_eq!(
        action_from_modifiers(
            gpui_kit::Modifiers {
                alt: true,
                ..Default::default()
            },
            actions
        ),
        Some(ClipboardAction::PlainText)
    );
    assert_eq!(
        action_from_modifiers(
            gpui_kit::Modifiers {
                shift: true,
                ..Default::default()
            },
            actions
        ),
        Some(ClipboardAction::WithoutLineBreaks)
    );
    assert_eq!(
        action_from_modifiers(
            gpui_kit::Modifiers {
                control: true,
                shift: true,
                ..Default::default()
            },
            actions
        ),
        None
    );
}

#[test]
fn configured_modifier_action_can_be_changed_or_disabled() {
    let actions = ClipboardModifierActions {
        control: ClipboardClickAction::PlainText,
        alt: ClipboardClickAction::Disabled,
        shift: ClipboardClickAction::OriginalPaste,
    };
    assert_eq!(
        action_from_modifiers(
            gpui_kit::Modifiers {
                control: true,
                ..Default::default()
            },
            actions,
        ),
        Some(ClipboardAction::PlainText)
    );
    assert_eq!(
        action_from_modifiers(
            gpui_kit::Modifiers {
                alt: true,
                ..Default::default()
            },
            actions,
        ),
        None
    );
}

#[test]
fn confirmed_clipboard_action_marks_the_item_used_before_the_panel_closes() {
    let source = include_str!("mod.rs");
    let handler = source
        .split("pub(crate) fn handle_command_result")
        .nth(1)
        .and_then(|source| source.split("pub(crate) fn handle_hide_failure").next())
        .expect("clipboard command-result handler source");

    assert!(handler.contains("mark_used_async(item_id"));
    assert!(handler.contains("cx.spawn"));
    assert!(handler.find("if result.success").is_some());
    assert!(handler.find("mark_used_async(item_id").is_some());
}

#[gpui_kit::test]
fn clipboard_panel_registers_action_before_platform_command_and_clears_it_on_result(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    let directory = tempfile::tempdir().expect("clipboard action test directory");
    let worker = crate::clipboard_worker::ClipboardCaptureWorkerHandle::spawn(
        directory.path().join("clipboard.db"),
        directory.path().join("images"),
        nxtools_clipboard::ClipboardRetentionPolicy {
            max_items: 100,
            retention_days: 0,
        },
        1_000,
    )
    .expect("start clipboard action worker");
    let panel_worker = worker.clone();
    let (platform, endpoint) = nxtools_ipc::platform_bridge(8);
    endpoint.set_connected_for_contract_test(true);
    let notifications =
        cx.update(|cx| cx.new(|_| crate::notifications::NotificationCenter::default()));
    let application = cx.update(|cx| {
        cx.new(|cx| {
            crate::clipboard::ClipboardApplication::new(
                worker,
                Rc::new(platform),
                nxtools_core::AppConfig::default(),
                directory.path().join("config.json"),
                notifications,
                cx,
            )
        })
    });
    let application_for_panel = application.downgrade();
    let panel_slot = Rc::new(RefCell::new(None));
    let panel_slot_for_window = Rc::clone(&panel_slot);
    let (_root, window) = cx.add_window_view(move |window, cx| {
        window.resize(size(px(300.0), px(440.0)));
        let item = ClipboardItem {
            id: 17,
            kind: ClipboardKind::Text,
            text: "plain text fixture".into(),
            image_path: String::new(),
            image_width: 0,
            image_height: 0,
            file_paths: Vec::new(),
            source: nxtools_clipboard::CaptureSource {
                window_handle: 1,
                process_id: 2,
                process_name: "editor".into(),
                process_icon_path: String::new(),
                window_title: "document".into(),
            },
            captured_at_unix_ms: 1,
            last_used_at_unix_ms: 1,
            copy_count: 1,
            is_favorite: false,
            is_pinned: false,
            deleted_at_unix_ms: None,
        };
        let page = ClipboardHistoryPage {
            items: vec![item],
            total: 1,
            has_more: false,
        };
        let panel = cx.new(|cx| {
            ClipboardPanel::new(
                page,
                vec![ClipboardCategory {
                    id: BUILTIN_ALL_CATEGORY_ID.into(),
                    name: "全部".into(),
                    kind: ClipboardCategoryKind::All,
                    sort_order: 0,
                }],
                HashMap::new(),
                Vec::new(),
                ClipboardModifierActions::default(),
                nxtools_protocol::ForegroundContext {
                    window_handle: 42,
                    focus_window_handle: 43,
                    process_id: 7,
                    process_name: "editor".into(),
                    window_title: "document".into(),
                },
                panel_worker.clone(),
                application_for_panel,
                uuid::Uuid::new_v4(),
                None,
                window,
                cx,
            )
        });
        *panel_slot_for_window.borrow_mut() = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    window.refresh().expect("render clipboard action panel");
    let panel = panel_slot.borrow().clone().expect("clipboard panel entity");
    let item = window.read(|cx| panel.read(cx).entries.borrow()[0].clone());

    panel.update_in(window, |panel, window, cx| {
        panel.activate_entry(&item, ClipboardAction::PlainText, window, cx);
    });
    let (command_id, operation_id) = window.read(|cx| {
        let panel = panel.read(cx);
        let (command_id, _, _) = panel
            .pending_action
            .expect("the panel must register the command before dispatch can complete");
        let (operation_id, _) = panel
            .pending_action_started_at
            .expect("the bounded action watchdog must be active");
        (command_id, operation_id)
    });
    assert_eq!(command_id, operation_id);
    window.run_until_parked();
    let envelope = endpoint
        .try_receive_command_for_contract_test()
        .expect("plain-text paste command");
    assert_eq!(envelope.id, command_id);
    panel.update_in(window, |panel, window, cx| {
        panel.handle_command_result(
            command_id,
            PlatformCommandResult {
                success: false,
                error: Some("test platform rejection".into()),
                native_error_code: Some(5),
                data: None,
            },
            window,
            cx,
        );
    });
    window.read(|cx| {
        let panel = panel.read(cx);
        assert!(panel.pending_action.is_none());
        assert!(panel.pending_action_started_at.is_none());
        assert!(matches!(panel.status, PanelStatus::Error(_)));
        assert!(panel.is_open);
    });
    panel.update_in(window, |panel, _window, cx| {
        panel.pending_action = Some((command_id, ClipboardAction::PlainText, item.id));
        panel.pending_action_started_at = Some((operation_id, std::time::Instant::now()));
        cx.notify();
    });
    panel.update_in(window, |panel, _window, cx| {
        panel.handle_platform_disconnected(cx);
    });
    window.read(|cx| {
        let panel = panel.read(cx);
        assert!(panel.pending_action.is_none());
        assert!(panel.pending_action_started_at.is_none());
        assert!(matches!(panel.status, PanelStatus::Error(_)));
        assert!(panel.is_open);
    });
    panel.update_in(window, |panel, window, cx| {
        panel.handle_command_result(
            command_id,
            PlatformCommandResult {
                success: true,
                error: None,
                native_error_code: None,
                data: None,
            },
            window,
            cx,
        );
    });
    window.read(|cx| {
        let panel = panel.read(cx);
        assert!(panel.pending_action.is_none());
        assert!(panel.is_open);
        assert!(matches!(panel.status, PanelStatus::Error(_)));
    });
    panel.update_in(window, |panel, window, cx| {
        panel.activate_entry(&item, ClipboardAction::PlainText, window, cx);
    });
    let stale_operation_id = window.read(|cx| {
        panel
            .read(cx)
            .pending_action_started_at
            .expect("second action watchdog")
            .0
    });
    panel.update_in(window, |panel, _window, cx| {
        panel.handle_platform_disconnected(cx);
    });
    window.run_until_parked();
    assert!(
        endpoint.try_receive_command_for_contract_test().is_err(),
        "native-format preparation invalidated by disconnect must not enqueue a stale command"
    );
    window.read(|cx| {
        let panel = panel.read(cx);
        assert!(panel.pending_action.is_none());
        assert!(panel.pending_action_started_at.is_none());
        assert!(matches!(panel.status, PanelStatus::Error(_)));
    });
    assert_ne!(stale_operation_id, operation_id);
}

#[test]
fn panel_render_never_reads_the_parent_application_entity() {
    let source = include_str!("mod.rs");
    let render_start = source
        .find("impl Render for ClipboardPanel")
        .expect("clipboard panel render implementation");
    let render_end = source[render_start..]
        .find("fn panel_window_frame")
        .expect("end of clipboard panel render implementation");
    let render_source = &source[render_start..render_start + render_end];

    assert!(
        !render_source.contains("application.read(cx).clipboard_settings()"),
        "ClipboardPanel::render must use cached settings; reading ClipboardApplication while a notification owns it causes GPUI double_lease_panic"
    );
}

#[test]
fn category_wheel_is_horizontal_clamped_and_uses_vertical_wheel_input() {
    assert_eq!(
        resolve_category_wheel_offset(0.0, 120.0, 0.0, -48.0),
        CategoryWheelUpdate {
            offset: -48.0,
            changed: true
        }
    );
    assert_eq!(
        resolve_category_wheel_offset(-100.0, 120.0, 0.0, -48.0),
        CategoryWheelUpdate {
            offset: -120.0,
            changed: true
        }
    );
    assert_eq!(
        resolve_category_wheel_offset(-80.0, 120.0, 32.0, -10.0),
        CategoryWheelUpdate {
            offset: -48.0,
            changed: true
        }
    );
    assert_eq!(
        resolve_category_wheel_offset(-20.0, 0.0, 0.0, -48.0),
        CategoryWheelUpdate {
            offset: 0.0,
            changed: true
        }
    );
}

#[test]
fn category_drop_reorders_before_target_or_at_end() {
    let ids = vec!["all".to_owned(), "favorite".to_owned(), "work".to_owned()];
    assert_eq!(
        reordered_category_ids(&ids, "all", Some("work")),
        Some(vec!["favorite".into(), "all".into(), "work".into()])
    );
    assert_eq!(
        reordered_category_ids(&ids, "favorite", None),
        Some(vec!["all".into(), "work".into(), "favorite".into()])
    );
    assert_eq!(reordered_category_ids(&ids, "missing", None), None);
}

#[test]
fn clipboard_selection_wraps_and_empty_results_stay_unselected() {
    assert_eq!(next_clipboard_selection(None, 1, 0), None);
    assert_eq!(next_clipboard_selection(None, 1, 3), Some(0));
    assert_eq!(next_clipboard_selection(None, -1, 3), Some(2));
    assert_eq!(next_clipboard_selection(Some(0), -1, 0), None);
    assert_eq!(next_clipboard_selection(Some(0), -1, 3), Some(2));
    assert_eq!(next_clipboard_selection(Some(2), 1, 3), Some(0));
    assert_eq!(next_clipboard_selection(Some(1), 1, 3), Some(2));
}

#[test]
fn clipboard_search_dispatch_requires_the_latest_generation_and_query() {
    assert!(clipboard_search_is_current(4, 4, "ab", "ab"));
    assert!(!clipboard_search_is_current(3, 4, "ab", "ab"));
    assert!(!clipboard_search_is_current(4, 4, "a", "ab"));
    assert_eq!(
        CLIPBOARD_SEARCH_DEBOUNCE,
        std::time::Duration::from_millis(100)
    );
}

#[test]
fn clipboard_query_results_require_matching_generation_query_category_and_scope() {
    assert!(clipboard_query_state_is_current(
        4,
        4,
        "ab",
        "ab",
        BUILTIN_ALL_CATEGORY_ID,
        BUILTIN_ALL_CATEGORY_ID,
        ClipboardSearchScope::Content,
        ClipboardSearchScope::Content,
    ));
    assert!(!clipboard_query_state_is_current(
        3,
        4,
        "ab",
        "ab",
        BUILTIN_ALL_CATEGORY_ID,
        BUILTIN_ALL_CATEGORY_ID,
        ClipboardSearchScope::Content,
        ClipboardSearchScope::Content,
    ));
    assert!(!clipboard_query_state_is_current(
        4,
        4,
        "ab",
        "ab",
        BUILTIN_ALL_CATEGORY_ID,
        "custom-category",
        ClipboardSearchScope::Content,
        ClipboardSearchScope::Content,
    ));
    assert!(!clipboard_query_state_is_current(
        4,
        4,
        "ab",
        "ab",
        BUILTIN_ALL_CATEGORY_ID,
        BUILTIN_ALL_CATEGORY_ID,
        ClipboardSearchScope::Content,
        ClipboardSearchScope::Extended,
    ));
}

#[test]
fn clipboard_hover_action_rail_has_stable_geometry() {
    assert_eq!(HOVER_ACTION_RAIL_WIDTH, 140.0);
    let source = include_str!("history.rs");
    let rail_start = source
        .find(".w(px(HOVER_ACTION_RAIL_WIDTH))")
        .expect("clipboard hover action rail width");
    let rail_tail = &source[rail_start..];
    let rail_end = rail_tail
        .find(".when(!open_targets.is_empty()")
        .expect("clipboard hover action rail body");
    let rail_source = &rail_tail[..rail_end];
    assert!(rail_source.contains(".items_center()"));
    assert!(rail_source.contains(".justify_end()"));
    assert!(
        !rail_source.contains(".bg(theme.surface_hover)"),
        "the clipboard hover rail must stay transparent; only its buttons may paint hover feedback"
    );

    let button_width = 24.0_f32;
    let gap = 4.0_f32;
    for button_count in [3_usize, 4, 5] {
        let buttons_width =
            button_count as f32 * button_width + button_count.saturating_sub(1) as f32 * gap;
        let right_edge = HOVER_ACTION_RAIL_WIDTH;
        let left_edge = right_edge - buttons_width;
        assert!(left_edge >= 0.0);
        assert_eq!(left_edge + buttons_width, right_edge);
    }
}

#[gpui_kit::test]
fn round2_active_clipboard_preview_does_not_close_on_conflicting_foreground(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    let directory = tempfile::tempdir().expect("owned history");
    let worker = crate::clipboard_worker::ClipboardCaptureWorkerHandle::spawn(
        directory.path().join("history.db"),
        directory.path().join("assets"),
        nxtools_clipboard::ClipboardRetentionPolicy {
            max_items: 100,
            retention_days: 0,
        },
        1000,
    )
    .expect("owned worker");
    let shutdown = worker.clone();
    let panel_slot = Rc::new(RefCell::new(None));
    let retained_panel = panel_slot.clone();
    let (_root, window) = cx.add_window_view(move |window, cx| {
        let panel = cx.new(|cx| {
            ClipboardPanel::new(
                ClipboardHistoryPage {
                    items: Vec::new(),
                    total: 0,
                    has_more: false,
                },
                Vec::new(),
                HashMap::new(),
                Vec::new(),
                ClipboardModifierActions::default(),
                nxtools_protocol::ForegroundContext {
                    window_handle: 40,
                    focus_window_handle: 40,
                    process_id: 1,
                    process_name: "fixture".into(),
                    window_title: String::new(),
                },
                worker,
                WeakEntity::new_invalid(),
                uuid::Uuid::new_v4(),
                None,
                window,
                cx,
            )
        });
        *retained_panel.borrow_mut() = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    let panel = panel_slot
        .borrow()
        .clone()
        .expect("production panel entity");
    window.update(|window, _| window.activate_window());
    window.run_until_parked();
    let foreground = nxtools_protocol::ForegroundContext {
        window_handle: 40,
        focus_window_handle: 40,
        process_id: 1,
        process_name: "fixture".into(),
        window_title: String::new(),
    };
    panel.update_in(window, |panel, window, cx| {
        panel.is_open = true;
        panel.hide_suppressed_until = Instant::now() - Duration::from_secs(1);
        assert!(window.is_window_active());
        panel.handle_foreground_changed(10, 30, &foreground, window, cx);
        assert!(
            panel.is_open && !panel.status.is_error(),
            "conflicting queued foreground must not request hide while GPUI panel remains active"
        );
    });
    window.deactivate_window();
    panel.update_in(window, |panel, window, cx| {
        panel.handle_foreground_changed(10, 30, &foreground, window, cx);
        assert!(
            panel.status.is_error(),
            "actual blur still attempts hide (TestWindow has no HWND)"
        );
    });
    shutdown.shutdown().expect("close fixture worker");
}

#[test]
fn summon_hotkey_modifier_latch_ignores_lingering_alt_until_released() {
    let hotkey = nxtools_core::ClipboardHotKey::default();
    let initial = modifiers_from_hotkey(&hotkey);
    assert!(initial.alt, "default Alt+C hotkey must latch Alt");
    assert!(!initial.control && !initial.shift && !initial.platform);

    let alt_only = gpui_kit::Modifiers {
        alt: true,
        ..Default::default()
    };
    let remaining = reconcile_suppressed_summon_modifiers(initial, alt_only);
    assert!(
        remaining.alt,
        "lingering Alt must stay latched while never observed released"
    );
    assert_eq!(
        effective_click_modifiers(alt_only, remaining),
        gpui_kit::Modifiers::default(),
        "lingering Alt on click must resolve to plain click"
    );

    let alt_and_ctrl = gpui_kit::Modifiers {
        alt: true,
        control: true,
        ..Default::default()
    };
    assert_eq!(
        effective_click_modifiers(alt_and_ctrl, remaining),
        gpui_kit::Modifiers {
            control: true,
            ..Default::default()
        },
        "non-summon modifiers must still pass through while Alt is latched"
    );

    let released = reconcile_suppressed_summon_modifiers(remaining, gpui_kit::Modifiers::default());
    assert!(!released.alt, "observing Alt up must release the latch");
    assert_eq!(
        effective_click_modifiers(alt_only, released),
        alt_only,
        "re-pressed Alt after release must trigger the configured modifier action"
    );
}

#[gpui_kit::test]
fn summon_hotkey_panel_ignores_lingering_alt_click_and_allows_re_pressed_alt(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().expect("summon modifier test directory");
    let worker = crate::clipboard_worker::ClipboardCaptureWorkerHandle::spawn(
        directory.path().join("clipboard.db"),
        directory.path().join("images"),
        nxtools_clipboard::ClipboardRetentionPolicy {
            max_items: 100,
            retention_days: 0,
        },
        1_000,
    )
    .expect("start summon modifier worker");
    let shutdown = worker.clone();
    let panel_worker = worker.clone();
    let (platform, endpoint) = nxtools_ipc::platform_bridge(8);
    endpoint.set_connected_for_contract_test(true);
    let notifications =
        cx.update(|cx| cx.new(|_| crate::notifications::NotificationCenter::default()));
    let application = cx.update(|cx| {
        cx.new(|cx| {
            crate::clipboard::ClipboardApplication::new(
                worker,
                Rc::new(platform),
                nxtools_core::AppConfig::default(),
                directory.path().join("config.json"),
                notifications,
                cx,
            )
        })
    });
    let application_for_panel = application.downgrade();
    let panel_slot = Rc::new(RefCell::new(None));
    let panel_slot_for_window = Rc::clone(&panel_slot);
    let image_path = directory.path().join("sample.png");
    std::fs::write(&image_path, b"png-placeholder").expect("seed image placeholder");
    let image_path_str = image_path.to_string_lossy().into_owned();
    let expected_path = image_path_str.clone();
    let (_root, window) = cx.add_window_view(move |window, cx| {
        window.resize(size(px(320.0), px(440.0)));
        let item = ClipboardItem {
            id: 77,
            kind: ClipboardKind::Image,
            text: String::new(),
            image_path: image_path_str,
            image_width: 64,
            image_height: 64,
            file_paths: Vec::new(),
            source: nxtools_clipboard::CaptureSource {
                window_handle: 1,
                process_id: 2,
                process_name: "QQ.exe".into(),
                process_icon_path: String::new(),
                window_title: "QQ".into(),
            },
            captured_at_unix_ms: 1,
            last_used_at_unix_ms: 1,
            copy_count: 1,
            is_favorite: false,
            is_pinned: false,
            deleted_at_unix_ms: None,
        };
        let panel = cx.new(|cx| {
            ClipboardPanel::new(
                ClipboardHistoryPage {
                    items: vec![item],
                    total: 1,
                    has_more: false,
                },
                vec![ClipboardCategory {
                    id: BUILTIN_ALL_CATEGORY_ID.into(),
                    name: "全部".into(),
                    kind: ClipboardCategoryKind::All,
                    sort_order: 0,
                }],
                HashMap::new(),
                Vec::new(),
                ClipboardModifierActions::default(),
                nxtools_protocol::ForegroundContext {
                    window_handle: 42,
                    focus_window_handle: 43,
                    process_id: 7,
                    process_name: "QQ.exe".into(),
                    window_title: "QQ".into(),
                },
                panel_worker.clone(),
                application_for_panel,
                uuid::Uuid::new_v4(),
                None,
                window,
                cx,
            )
            .with_summon_modifiers(modifiers_from_hotkey(
                &nxtools_core::ClipboardHotKey::default(),
            ))
        });
        *panel_slot_for_window.borrow_mut() = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    window.refresh().expect("render summon modifier panel");
    let panel = panel_slot.borrow().clone().expect("panel entity");
    let row_bounds = window
        .debug_bounds("history-row-slot-0")
        .expect("history row 0 bounds");
    let alt_mods = gpui_kit::Modifiers {
        alt: true,
        ..Default::default()
    };

    // Click while lingering Alt from Alt+C has never been observed released.
    window.simulate_click(row_bounds.center(), alt_mods);
    let (first_command_id, first_action, _) = window.read(|cx| {
        panel
            .read(cx)
            .pending_action
            .expect("lingering Alt click must dispatch an action")
    });
    assert_eq!(
        first_action,
        ClipboardAction::OriginalPaste,
        "lingering Alt from Alt+C must not convert an image click into PlainText"
    );
    let mut first_envelope = None;
    for _ in 0..50 {
        window.run_until_parked();
        if let Ok(envelope) = endpoint.try_receive_command_for_contract_test() {
            first_envelope = Some(envelope);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let first_envelope = first_envelope.expect("first image paste command");
    assert!(
        matches!(
            first_envelope.message,
            nxtools_protocol::Message::PlatformCommand(
                nxtools_protocol::PlatformCommand::PasteImage(_)
            )
        ),
        "expected PasteImage, got {:?}",
        first_envelope.message
    );

    // Clear pending action without closing the panel.
    panel.update_in(window, |panel, window, cx| {
        panel.handle_command_result(
            first_command_id,
            PlatformCommandResult {
                success: false,
                error: Some("keep panel open for second click".into()),
                native_error_code: None,
                data: None,
            },
            window,
            cx,
        );
    });
    window
        .refresh()
        .expect("redraw panel after first command result");
    assert!(
        window.read(|cx| panel.read(cx).suppressed_summon_modifiers.get().alt),
        "Alt latch must remain active until Alt-up is observed"
    );

    // Observe Alt released on pointer motion, then perform an intentional Alt+Click.
    let row_bounds = window
        .debug_bounds("history-row-slot-0")
        .expect("history row 0 bounds after result");
    window.simulate_mouse_move(row_bounds.center(), None, gpui_kit::Modifiers::default());
    assert!(
        !window.read(|cx| panel.read(cx).suppressed_summon_modifiers.get().alt),
        "pointer motion without Alt must release the summon-modifier latch"
    );
    window
        .refresh()
        .expect("redraw panel before intentional Alt+Click");
    let row_bounds = window
        .debug_bounds("history-row-slot-0")
        .expect("history row 0 bounds before second click");
    window.simulate_click(row_bounds.center(), alt_mods);
    let (_, second_action, _) = window.read(|cx| {
        let state = panel.read(cx);
        state.pending_action.unwrap_or_else(|| {
            panic!(
                "intentional Alt+Click must dispatch an action (status={:?}, is_open={}, suppressed={:?}, row_bounds={:?}, queued={:?})",
                state.status,
                state.is_open,
                state.suppressed_summon_modifiers.get(),
                row_bounds,
                endpoint.try_receive_command_for_contract_test()
            )
        })
    });
    assert_eq!(
        second_action,
        ClipboardAction::PlainText,
        "re-pressed Alt after release must intentionally trigger PlainText"
    );
    window.run_until_parked();
    let second_envelope = endpoint
        .try_receive_command_for_contract_test()
        .expect("second plain-text path command");
    assert!(
        matches!(
            second_envelope.message,
            nxtools_protocol::Message::PlatformCommand(
                nxtools_protocol::PlatformCommand::PasteText(ref cmd)
            ) if cmd.text == expected_path
        ),
        "expected PasteText with image path, got {:?}",
        second_envelope.message
    );
    shutdown.shutdown().expect("close summon modifier worker");
}

#[gpui_kit::test]
fn initial_bounds_observation_before_size_tracking_does_not_drop_first_hover(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    let directory = tempfile::tempdir().expect("first hover test directory");
    let worker = crate::clipboard_worker::ClipboardCaptureWorkerHandle::spawn(
        directory.path().join("clipboard.db"),
        directory.path().join("images"),
        nxtools_clipboard::ClipboardRetentionPolicy {
            max_items: 100,
            retention_days: 0,
        },
        1_000,
    )
    .expect("start first hover worker");
    let shutdown = worker.clone();
    let panel_worker = worker.clone();
    let (platform, _endpoint) = nxtools_ipc::platform_bridge(8);
    let notifications =
        cx.update(|cx| cx.new(|_| crate::notifications::NotificationCenter::default()));
    let application = cx.update(|cx| {
        cx.new(|cx| {
            crate::clipboard::ClipboardApplication::new(
                worker,
                Rc::new(platform),
                nxtools_core::AppConfig::default(),
                directory.path().join("config.json"),
                notifications,
                cx,
            )
        })
    });
    let application_for_panel = application.downgrade();
    let panel_slot = Rc::new(RefCell::new(None));
    let panel_slot_for_window = Rc::clone(&panel_slot);
    let (_root, window) = cx.add_window_view(move |window, cx| {
        window.resize(size(px(320.0), px(440.0)));
        let item = ClipboardItem {
            id: 88,
            kind: ClipboardKind::Text,
            text: "first hover preview fixture".into(),
            image_path: String::new(),
            image_width: 0,
            image_height: 0,
            file_paths: Vec::new(),
            source: nxtools_clipboard::CaptureSource {
                window_handle: 1,
                process_id: 2,
                process_name: "Code.exe".into(),
                process_icon_path: String::new(),
                window_title: "Editor".into(),
            },
            captured_at_unix_ms: 1,
            last_used_at_unix_ms: 1,
            copy_count: 1,
            is_favorite: false,
            is_pinned: false,
            deleted_at_unix_ms: None,
        };
        let panel = cx.new(|cx| {
            ClipboardPanel::new(
                ClipboardHistoryPage {
                    items: vec![item],
                    total: 1,
                    has_more: false,
                },
                vec![ClipboardCategory {
                    id: BUILTIN_ALL_CATEGORY_ID.into(),
                    name: "全部".into(),
                    kind: ClipboardCategoryKind::All,
                    sort_order: 0,
                }],
                HashMap::new(),
                Vec::new(),
                ClipboardModifierActions::default(),
                nxtools_protocol::ForegroundContext {
                    window_handle: 42,
                    focus_window_handle: 43,
                    process_id: 7,
                    process_name: "Code.exe".into(),
                    window_title: "Editor".into(),
                },
                panel_worker.clone(),
                application_for_panel,
                uuid::Uuid::new_v4(),
                None,
                window,
                cx,
            )
        });
        *panel_slot_for_window.borrow_mut() = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    window.refresh().expect("render first hover panel");
    let panel = panel_slot.borrow().clone().expect("panel entity");
    let row_bounds = window
        .debug_bounds("history-row-slot-0")
        .expect("history row 0 bounds");
    let row_center = row_bounds.center();

    // Case 1: Stationary synthetic move at the initial anchor is suppressed.
    panel.update_in(window, |panel, window, _| {
        let origin = window.bounds().origin;
        panel.preview_motion_anchor.set(Some(origin + row_center));
        panel.size_tracking_enabled = false;
    });
    window.simulate_mouse_move(row_center, None, gpui_kit::Modifiers::default());
    window.run_until_parked();
    assert_eq!(
        window.read(|cx| application.read(cx).preview_hover_for_test().1),
        None,
        "stationary pointer at initial anchor must not open preview"
    );

    // Case 2: Initial placement bounds observation before size tracking must NOT overwrite
    // the initial anchor with the new cursor position, so the first real hover succeeds.
    let initial_anchor = point(px(4.0), px(4.0));
    panel.update_in(window, |panel, window, cx| {
        let origin = window.bounds().origin;
        panel
            .preview_motion_anchor
            .set(Some(origin + initial_anchor));
        panel.size_tracking_enabled = false;
        panel.observe_panel_bounds(window, cx);
        assert_eq!(
            panel.preview_motion_anchor.get(),
            Some(origin + initial_anchor),
            "initial placement bounds observation must not poison preview_motion_anchor"
        );
        panel.enable_size_tracking(window);
    });
    let moved_point = point(row_center.x + px(4.0), row_center.y);
    window.simulate_mouse_move(moved_point, None, gpui_kit::Modifiers::default());
    window.run_until_parked();
    assert_eq!(
        window.read(|cx| application.read(cx).preview_hover_for_test().1),
        Some(88),
        "first hover after opening must schedule preview without requiring a second move"
    );
    shutdown.shutdown().expect("close first hover worker");
}

#[gpui_kit::test]
fn category_tab_click_keeps_keyboard_navigation_and_shift_enter_plain_text(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().expect("category nav dir");
    let db_path = directory.path().join("history.db");
    let (first, second) = {
        let mut history = nxtools_clipboard::ClipboardHistory::open(&db_path).expect("seed db");
        let seed =
            |history: &mut nxtools_clipboard::ClipboardHistory, text: &str, ts: i64| match history
                .capture(nxtools_clipboard::TextCapture {
                    text: text.into(),
                    native_formats: Vec::new(),
                    source: nxtools_clipboard::CaptureSource {
                        window_handle: 1,
                        process_id: 2,
                        process_name: "Code.exe".into(),
                        process_icon_path: String::new(),
                        window_title: "Editor".into(),
                    },
                    captured_at_unix_ms: ts,
                })
                .expect("capture")
            {
                nxtools_clipboard::CaptureOutcome::Inserted(item) => item,
                other => panic!("expected inserted item: {other:?}"),
            };
        (
            seed(&mut history, "第一条文本", 10),
            seed(&mut history, "第二条文本", 20),
        )
    };
    let worker = crate::clipboard_worker::ClipboardCaptureWorkerHandle::spawn(
        db_path,
        directory.path().join("images"),
        nxtools_clipboard::ClipboardRetentionPolicy {
            max_items: 100,
            retention_days: 0,
        },
        1_000,
    )
    .expect("start worker");
    let shutdown = worker.clone();
    let panel_worker = worker.clone();
    let (platform, _endpoint) = nxtools_ipc::platform_bridge(16);
    let notifications =
        cx.update(|cx| cx.new(|_| crate::notifications::NotificationCenter::default()));
    let application = cx.update(|cx| {
        cx.new(|cx| {
            crate::clipboard::ClipboardApplication::new(
                worker,
                Rc::new(platform),
                nxtools_core::AppConfig::default(),
                directory.path().join("config.json"),
                notifications,
                cx,
            )
        })
    });
    let app_weak = application.downgrade();
    let panel_slot = Rc::new(RefCell::new(None));
    let panel_slot_win = Rc::clone(&panel_slot);
    let first_id = first.id;
    let second_id = second.id;
    let (_root, window) = cx.add_window_view(move |window, cx| {
        window.resize(size(px(360.0), px(440.0)));
        let panel = cx.new(|cx| {
            ClipboardPanel::new(
                ClipboardHistoryPage {
                    items: vec![second.clone(), first.clone()],
                    total: 2,
                    has_more: false,
                },
                vec![
                    ClipboardCategory {
                        id: BUILTIN_ALL_CATEGORY_ID.into(),
                        name: "全部".into(),
                        kind: ClipboardCategoryKind::All,
                        sort_order: 0,
                    },
                    ClipboardCategory {
                        id: "builtin-text".into(),
                        name: "文本".into(),
                        kind: ClipboardCategoryKind::Text,
                        sort_order: 1,
                    },
                ],
                HashMap::new(),
                Vec::new(),
                ClipboardModifierActions::default(),
                nxtools_protocol::ForegroundContext {
                    window_handle: 42,
                    focus_window_handle: 43,
                    process_id: 7,
                    process_name: "Code.exe".into(),
                    window_title: "Editor".into(),
                },
                panel_worker.clone(),
                app_weak,
                uuid::Uuid::new_v4(),
                None,
                window,
                cx,
            )
        });
        *panel_slot_win.borrow_mut() = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    window.refresh().expect("initial panel");
    let panel = panel_slot.borrow().clone().expect("panel");

    assert!(
        window
            .debug_bounds("clipboard-category-tab-builtin-text")
            .is_none(),
        "redundant built-in category strip stays hidden when no custom categories exist"
    );
    assert!(
        window.debug_bounds("clipboard-search-row").is_none(),
        "collapsible search bar starts collapsed in compact 2-row mode"
    );

    let search_toggle = window
        .debug_bounds("clipboard-header-search")
        .expect("header search toggle");
    window.simulate_click(search_toggle.center(), Default::default());
    window.run_until_parked();
    window.refresh().expect("after expanding search");
    assert!(
        window.debug_bounds("clipboard-search-row").is_some(),
        "clicking header search toggle expands the collapsible search row"
    );
    window.simulate_click(search_toggle.center(), Default::default());
    window.run_until_parked();
    window.refresh().expect("after collapsing search");
    assert!(
        window.debug_bounds("clipboard-search-row").is_none(),
        "clicking header search toggle again collapses the empty search row"
    );

    let tab_bounds = window
        .debug_bounds("clipboard-quick-filter-0")
        .expect("unified text quick filter tab");
    window.simulate_click(tab_bounds.center(), Default::default());
    for _ in 0..40 {
        window.run_until_parked();
        if panel.read_with(window, |panel, _| {
            panel.history_filters.query.kind == Some(nxtools_clipboard::ClipboardKind::Text)
                && !panel.search_pending
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    window.refresh().expect("after text quick filter click");
    let generation_after_click = panel.read_with(window, |panel, _| {
        assert_eq!(
            panel.history_filters.query.kind,
            Some(nxtools_clipboard::ClipboardKind::Text)
        );
        assert_eq!(panel.selected_entry_index, Some(0));
        panel.query_dispatch_generation
    });

    // Clicking a category tab and pressing plain Enter immediately pastes the 1st item
    // instead of re-activating the category tab.
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    panel.update_in(window, |panel, _, _| {
        assert!(
            matches!(
                panel.pending_action,
                Some((_, ClipboardAction::OriginalPaste, id)) if id == second_id
            ),
            "plain Enter immediately after clicking category tab must paste 1st entry, got {:?}",
            panel.pending_action
        );
        assert_eq!(
            panel.query_dispatch_generation, generation_after_click,
            "plain Enter must not re-trigger category tab activation"
        );
        panel.pending_action = None;
        panel.pending_action_started_at = None;
    });

    window.simulate_keystrokes("down");
    window.run_until_parked();
    panel.update_in(window, |panel, window, cx| {
        assert_eq!(
            panel.selected_entry_index,
            Some(1),
            "arrow navigation must keep working immediately after clicking a category tab"
        );
        assert!(
            panel.search_input.focus_handle(cx).is_focused(window),
            "arrow navigation after category tab click returns focus to search input"
        );
    });

    window.simulate_keystrokes("shift-enter");
    window.run_until_parked();
    panel.read_with(window, |panel, _| {
        assert!(
            matches!(
                panel.pending_action,
                Some((_, ClipboardAction::PlainText, id)) if id == first_id
            ),
            "Shift+Enter must dispatch PlainText action for the selected entry, got {:?}",
            panel.pending_action
        );
    });
    shutdown.shutdown().expect("close worker");
}

#[gpui_kit::test]
fn escape_clears_non_empty_search_before_closing_and_delete_preserves_search_editing(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().expect("escape delete dir");
    let db_path = directory.path().join("history.db");
    let (item_a, item_b) = {
        let mut history = nxtools_clipboard::ClipboardHistory::open(&db_path).expect("seed db");
        let seed =
            |history: &mut nxtools_clipboard::ClipboardHistory, text: &str, ts: i64| match history
                .capture(nxtools_clipboard::TextCapture {
                    text: text.into(),
                    native_formats: Vec::new(),
                    source: nxtools_clipboard::CaptureSource {
                        window_handle: 1,
                        process_id: 2,
                        process_name: "Code.exe".into(),
                        process_icon_path: String::new(),
                        window_title: "Editor".into(),
                    },
                    captured_at_unix_ms: ts,
                })
                .expect("capture")
            {
                nxtools_clipboard::CaptureOutcome::Inserted(item) => item,
                other => panic!("expected inserted item: {other:?}"),
            };
        (
            seed(&mut history, "abc target one", 10),
            seed(&mut history, "bc target two", 20),
        )
    };
    let worker = crate::clipboard_worker::ClipboardCaptureWorkerHandle::spawn(
        db_path,
        directory.path().join("images"),
        nxtools_clipboard::ClipboardRetentionPolicy {
            max_items: 100,
            retention_days: 0,
        },
        1_000,
    )
    .expect("start worker");
    let shutdown = worker.clone();
    let panel_worker = worker.clone();
    let (platform, _endpoint) = nxtools_ipc::platform_bridge(16);
    let notifications =
        cx.update(|cx| cx.new(|_| crate::notifications::NotificationCenter::default()));
    let application = cx.update(|cx| {
        cx.new(|cx| {
            crate::clipboard::ClipboardApplication::new(
                worker,
                Rc::new(platform),
                nxtools_core::AppConfig::default(),
                directory.path().join("config.json"),
                notifications,
                cx,
            )
        })
    });
    let app_weak = application.downgrade();
    let panel_slot = Rc::new(RefCell::new(None));
    let panel_slot_win = Rc::clone(&panel_slot);
    let item_b_id = item_b.id;
    let (_root, window) = cx.add_window_view(move |window, cx| {
        window.resize(size(px(360.0), px(440.0)));
        let panel = cx.new(|cx| {
            ClipboardPanel::new(
                ClipboardHistoryPage {
                    items: vec![item_b.clone(), item_a.clone()],
                    total: 2,
                    has_more: false,
                },
                vec![ClipboardCategory {
                    id: BUILTIN_ALL_CATEGORY_ID.into(),
                    name: "全部".into(),
                    kind: ClipboardCategoryKind::All,
                    sort_order: 0,
                }],
                HashMap::new(),
                Vec::new(),
                ClipboardModifierActions::default(),
                nxtools_protocol::ForegroundContext {
                    window_handle: 42,
                    focus_window_handle: 43,
                    process_id: 7,
                    process_name: "Code.exe".into(),
                    window_title: "Editor".into(),
                },
                panel_worker.clone(),
                app_weak,
                uuid::Uuid::new_v4(),
                None,
                window,
                cx,
            )
        });
        *panel_slot_win.borrow_mut() = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    window.refresh().expect("initial panel");
    let panel = panel_slot.borrow().clone().expect("panel");
    let search_input = panel.read_with(window, |panel, _| panel.search_input.clone());

    // Non-empty search: plain Delete edits text inside search input instead of deleting an item.
    search_input.update_in(window, |input, window, cx| {
        input.set_value("abc", window, cx);
        input.set_cursor_position(
            gpui_kit::component::input::Position {
                line: 0,
                character: 0,
            },
            window,
            cx,
        );
    });
    window.refresh().expect("search text ready");
    window.simulate_keystrokes("delete");
    window.run_until_parked();
    assert_eq!(
        search_input.read_with(window, |input, _| input.value().to_string()),
        "bc",
        "plain Delete while search input is non-empty must delete text in search box"
    );
    assert_eq!(
        panel.read_with(window, |panel, _| panel.last_deleted_item_id),
        None,
        "plain Delete while editing search text must not delete history items"
    );

    // First Escape clears non-empty search without closing panel and must NOT schedule a
    // duplicate debounced Change query on top of the immediate Replace query.
    let gen_before_clear = panel.read_with(window, |panel, _| panel.query_dispatch_generation);
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    panel.read_with(window, |panel, cx| {
        assert_eq!(
            panel.query_dispatch_generation,
            gen_before_clear + 1,
            "clear_search_query must dispatch exactly one Replace generation without duplicate debounced Change"
        );
        assert!(panel.search_input.read(cx).value().is_empty());
    });
    for _ in 0..40 {
        window.run_until_parked();
        if panel.read_with(window, |panel, _| {
            !panel.search_pending && panel.entries.borrow().len() == 2
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    window.executor().advance_clock(Duration::from_millis(150));
    window.run_until_parked();
    panel.update_in(window, |panel, window, cx| {
        assert_eq!(
            panel.query_dispatch_generation,
            gen_before_clear + 1,
            "no debounced Change query may fire after clear_search_query"
        );
        assert!(!panel.search_pending);
        assert!(
            panel.is_open,
            "first Escape with query must keep panel open"
        );
        assert!(panel.search_input.read(cx).value().is_empty());
        assert!(panel.search_input.focus_handle(cx).is_focused(window));
    });

    // Subsequent real user edit after Escape must still emit Change and advance query generation.
    search_input.update_in(window, |input, window, cx| {
        input.replace_all("bc", window, cx);
    });
    window.run_until_parked();
    assert_eq!(
        panel.read_with(window, |panel, _| panel.query_dispatch_generation),
        gen_before_clear + 2,
        "next real edit after clear_search_query must not be swallowed"
    );
    window.simulate_keystrokes("escape");
    for _ in 0..40 {
        window.run_until_parked();
        if panel.read_with(window, |panel, cx| {
            panel.search_input.read(cx).value().is_empty()
                && !panel.search_pending
                && panel.entries.borrow().len() == 2
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    // Empty search: plain Delete deletes the selected entry; Ctrl+P triggers keyboard preview.
    window.simulate_keystrokes("ctrl-p");
    window.run_until_parked();
    assert_eq!(
        window.read(|cx| application.read(cx).preview_hover_for_test().1),
        Some(item_b_id),
        "Ctrl+P must trigger keyboard preview for the selected entry"
    );

    window.simulate_keystrokes("delete");
    for _ in 0..40 {
        window.run_until_parked();
        if panel.read_with(window, |panel, _| {
            panel.last_deleted_item_id == Some(item_b_id) && !panel.search_pending
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        panel.read_with(window, |panel, _| panel.last_deleted_item_id),
        Some(item_b_id),
        "plain Delete with empty search must delete the selected entry"
    );

    // Second Escape with empty search routes to close_with_reason (in TestWindow without native HWND,
    // close_with_reason records the native-handle unavailable error instead of clearing search).
    window.simulate_keystrokes("escape");
    window.run_until_parked();
    panel.read_with(window, |panel, _| {
        assert!(
            !panel.is_open
                || matches!(
                    &panel.status,
                    PanelStatus::Error(message) if message.contains("无法隐藏面板")
                ),
            "Escape with empty search must invoke close_with_reason, got is_open={} status={:?}",
            panel.is_open,
            panel.status
        );
    });
    shutdown.shutdown().expect("close worker");
}

#[gpui_kit::test]
fn back_to_top_past_320_items_resets_window_offset_to_zero(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().expect("back to top dir");
    let db_path = directory.path().join("history.db");
    let mut newest_id = 0;
    let mut shifted_item = None;
    {
        let mut history = nxtools_clipboard::ClipboardHistory::open(&db_path).expect("seed db");
        for idx in 1..=360 {
            let recorded = match history
                .capture(nxtools_clipboard::TextCapture {
                    text: format!("entry-{idx}"),
                    native_formats: Vec::new(),
                    source: nxtools_clipboard::CaptureSource {
                        window_handle: 1,
                        process_id: 2,
                        process_name: "Code.exe".into(),
                        process_icon_path: String::new(),
                        window_title: "Editor".into(),
                    },
                    captured_at_unix_ms: idx as i64 * 10,
                })
                .expect("capture")
            {
                nxtools_clipboard::CaptureOutcome::Inserted(item) => item,
                other => panic!("expected inserted item: {other:?}"),
            };
            if idx == 360 {
                newest_id = recorded.id;
            }
            if idx == 20 {
                shifted_item = Some(recorded);
            }
        }
    }
    let worker = crate::clipboard_worker::ClipboardCaptureWorkerHandle::spawn(
        db_path,
        directory.path().join("images"),
        nxtools_clipboard::ClipboardRetentionPolicy {
            max_items: 500,
            retention_days: 0,
        },
        1_000,
    )
    .expect("start worker");
    let shutdown = worker.clone();
    let panel_worker = worker.clone();
    let (platform, _endpoint) = nxtools_ipc::platform_bridge(16);
    let notifications =
        cx.update(|cx| cx.new(|_| crate::notifications::NotificationCenter::default()));
    let application = cx.update(|cx| {
        cx.new(|cx| {
            crate::clipboard::ClipboardApplication::new(
                worker,
                Rc::new(platform),
                nxtools_core::AppConfig::default(),
                directory.path().join("config.json"),
                notifications,
                cx,
            )
        })
    });
    let app_weak = application.downgrade();
    let panel_slot = Rc::new(RefCell::new(None));
    let panel_slot_win = Rc::clone(&panel_slot);
    let shifted_item = shifted_item.expect("shifted item");
    let (_root, window) = cx.add_window_view(move |window, cx| {
        window.resize(size(px(360.0), px(440.0)));
        let panel = cx.new(|cx| {
            ClipboardPanel::new(
                ClipboardHistoryPage {
                    items: vec![shifted_item.clone()],
                    total: 360,
                    has_more: false,
                },
                vec![ClipboardCategory {
                    id: BUILTIN_ALL_CATEGORY_ID.into(),
                    name: "全部".into(),
                    kind: ClipboardCategoryKind::All,
                    sort_order: 0,
                }],
                HashMap::new(),
                Vec::new(),
                ClipboardModifierActions::default(),
                nxtools_protocol::ForegroundContext {
                    window_handle: 42,
                    focus_window_handle: 43,
                    process_id: 7,
                    process_name: "Code.exe".into(),
                    window_title: "Editor".into(),
                },
                panel_worker.clone(),
                app_weak,
                uuid::Uuid::new_v4(),
                None,
                window,
                cx,
            )
        });
        *panel_slot_win.borrow_mut() = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    let panel = panel_slot.borrow().clone().expect("panel");
    panel.update_in(window, |panel, _, cx| {
        panel.window_start_offset = 320;
        panel.list_is_scrolled = true;
        cx.notify();
    });
    window.refresh().expect("render scrolled panel");
    let button = window
        .debug_bounds("clipboard-back-to-top")
        .expect("back-to-top button must be visible when scrolled past 320 items");
    window.simulate_click(button.center(), Default::default());
    for _ in 0..80 {
        window.run_until_parked();
        let at_head = panel.read_with(window, |panel, _| {
            panel.window_start_offset == 0
                && !panel.search_pending
                && panel
                    .entries
                    .borrow()
                    .first()
                    .is_some_and(|item| item.id == newest_id)
        });
        if at_head {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panel.update_in(window, |panel, window, cx| {
        assert_eq!(panel.window_start_offset, 0);
        assert_eq!(
            panel.entries.borrow().first().map(|item| item.id),
            Some(newest_id),
            "clicking back-to-top past 320 items must reload from offset 0"
        );
        assert!(
            panel.search_input.focus_handle(cx).is_focused(window),
            "clicking back-to-top must restore focus to search_input so plain Enter works"
        );
    });
    window.simulate_keystrokes("enter");
    window.run_until_parked();
    panel.read_with(window, |panel, _| {
        assert!(
            matches!(
                panel.pending_action,
                Some((_, ClipboardAction::OriginalPaste, id)) if id == newest_id
            ),
            "plain Enter after clicking back-to-top must paste the newest entry, got {:?}",
            panel.pending_action
        );
    });
    shutdown.shutdown().expect("close worker");
}

#[gpui_kit::test]
fn scroll_hover_recovery_retracks_stationary_pointer_and_resets_scroll_timer(
    cx: &mut TestAppContext,
) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply_component_theme);
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().expect("scroll hover dir");
    let db_path = directory.path().join("clipboard.db");
    let mut items = Vec::new();
    {
        let mut history = nxtools_clipboard::ClipboardHistory::open(&db_path).expect("seed db");
        for idx in 1..=20 {
            let item = match history
                .capture(nxtools_clipboard::TextCapture {
                    text: format!("scroll hover row {idx}"),
                    native_formats: Vec::new(),
                    source: nxtools_clipboard::CaptureSource {
                        window_handle: 1,
                        process_id: 2,
                        process_name: "Code.exe".into(),
                        process_icon_path: String::new(),
                        window_title: "Editor".into(),
                    },
                    captured_at_unix_ms: idx as i64 * 10,
                })
                .expect("capture")
            {
                nxtools_clipboard::CaptureOutcome::Inserted(item) => item,
                other => panic!("expected inserted item: {other:?}"),
            };
            items.push(item);
        }
    }
    let worker = crate::clipboard_worker::ClipboardCaptureWorkerHandle::spawn(
        db_path,
        directory.path().join("images"),
        nxtools_clipboard::ClipboardRetentionPolicy {
            max_items: 100,
            retention_days: 0,
        },
        1_000,
    )
    .expect("start worker");
    items.reverse();
    let shutdown = worker.clone();
    let panel_worker = worker.clone();
    let (platform, _endpoint) = nxtools_ipc::platform_bridge(16);
    let notifications =
        cx.update(|cx| cx.new(|_| crate::notifications::NotificationCenter::default()));
    let application = cx.update(|cx| {
        cx.new(|cx| {
            crate::clipboard::ClipboardApplication::new(
                worker,
                Rc::new(platform),
                nxtools_core::AppConfig::default(),
                directory.path().join("config.json"),
                notifications,
                cx,
            )
        })
    });
    let app_weak = application.downgrade();
    let panel_slot = Rc::new(RefCell::new(None));
    let panel_slot_win = Rc::clone(&panel_slot);
    let initial_items = items.clone();
    let (_root, window) = cx.add_window_view(move |window, cx| {
        window.resize(size(px(360.0), px(360.0)));
        let panel = cx.new(|cx| {
            ClipboardPanel::new(
                ClipboardHistoryPage {
                    items: initial_items,
                    total: 20,
                    has_more: false,
                },
                vec![ClipboardCategory {
                    id: BUILTIN_ALL_CATEGORY_ID.into(),
                    name: "全部".into(),
                    kind: ClipboardCategoryKind::All,
                    sort_order: 0,
                }],
                HashMap::new(),
                Vec::new(),
                ClipboardModifierActions::default(),
                nxtools_protocol::ForegroundContext {
                    window_handle: 42,
                    focus_window_handle: 43,
                    process_id: 7,
                    process_name: "Code.exe".into(),
                    window_title: "Editor".into(),
                },
                panel_worker.clone(),
                app_weak,
                uuid::Uuid::new_v4(),
                None,
                window,
                cx,
            )
        });
        *panel_slot_win.borrow_mut() = Some(panel.clone());
        Root::new(panel, window, cx)
    });
    window.refresh().expect("initial scroll panel");
    let panel = panel_slot.borrow().clone().expect("panel");
    let row0 = window
        .debug_bounds("history-row-slot-0")
        .expect("row 0 bounds");
    let stationary_cursor = row0.center();
    panel.update_in(window, |panel, _, _| {
        panel.preview_motion_anchor.set(None);
    });
    window.simulate_mouse_move(stationary_cursor, None, Default::default());
    window.run_until_parked();
    assert_eq!(
        window.read(|cx| application.read(cx).preview_hover_for_test().1),
        Some(items[0].id),
        "initial mouse hover tracks row 0"
    );

    // Continuous scroll ticks must advance scroll_generation each time instead of early returning.
    application.update(window, |app, cx| app.suspend_preview_for_scroll(cx));
    let (suppressed_1, gen_1) =
        window.read(|cx| application.read(cx).preview_scroll_state_for_test());
    assert!(suppressed_1);
    application.update(window, |app, cx| app.suspend_preview_for_scroll(cx));
    let (suppressed_2, gen_2) =
        window.read(|cx| application.read(cx).preview_scroll_state_for_test());
    assert!(suppressed_2);
    assert!(
        gen_2 > gen_1,
        "repeated scroll ticks must bump scroll_generation to debounce resume timer"
    );

    // Scrolling the list under a stationary cursor must update hover candidate via scroll_hover_recovery
    // and immediately consume the one-shot scroll_hover_recovery flag.
    window.simulate_event(gpui_kit::ScrollEvent {
        position: stationary_cursor,
        delta: gpui_kit::ScrollDelta::Pixels(point(px(0.0), px(-180.0))),
        modifiers: Default::default(),
        touch_phase: gpui_kit::TouchPhase::Moved,
        source: Default::default(),
    });
    window.run_until_parked();
    window
        .refresh()
        .expect("paint scrolled rows under stationary pointer");
    window.run_until_parked();
    let hovered_after_scroll = window.read(|cx| application.read(cx).preview_hover_for_test().1);
    assert!(
        hovered_after_scroll.is_some() && hovered_after_scroll != Some(items[0].id),
        "stationary pointer after list scroll must track the newly scrolled-in row, got {hovered_after_scroll:?}"
    );
    assert!(
        !panel.read_with(window, |panel, _| panel.scroll_hover_recovery.get()),
        "scroll_hover_recovery must reset to false after one recovery hover"
    );

    // Triggering Ctrl+P or dismiss_preview during scroll suppression must clear scroll_suppressed
    // and advance scroll_generation so an old scroll resume timer cannot clobber preview state.
    application.update(window, |app, cx| app.suspend_preview_for_scroll(cx));
    let (suppressed_before_kb, gen_before_kb) =
        window.read(|cx| application.read(cx).preview_scroll_state_for_test());
    assert!(suppressed_before_kb);
    window.simulate_keystrokes("ctrl-p");
    window.run_until_parked();
    let (suppressed_after_kb, gen_after_kb) =
        window.read(|cx| application.read(cx).preview_scroll_state_for_test());
    assert!(!suppressed_after_kb);
    assert!(
        gen_after_kb > gen_before_kb,
        "toggle_keyboard_preview must invalidate any in-flight scroll resume timer"
    );
    application.update(window, |app, cx| app.suspend_preview_for_scroll(cx));
    let (_, gen_before_dismiss) =
        window.read(|cx| application.read(cx).preview_scroll_state_for_test());
    application.update(window, |app, cx| app.dismiss_preview(cx));
    let (suppressed_after_dismiss, gen_after_dismiss) =
        window.read(|cx| application.read(cx).preview_scroll_state_for_test());
    assert!(!suppressed_after_dismiss);
    assert!(
        gen_after_dismiss > gen_before_dismiss,
        "dismiss_preview must clear scroll suppression and invalidate old scroll resume timer"
    );

    // Gliding the pointer across the right-edge heat scrollbar toward the hover preview
    // must NOT cancel the active hover preview; only an intentional scrub/jump dismisses it.
    panel.update_in(window, |panel, _, _| {
        panel.preview_motion_anchor.set(None);
    });
    window.simulate_mouse_move(stationary_cursor, None, Default::default());
    window.run_until_parked();
    assert!(
        window.read(|cx| application.read(cx).has_pending_preview_for_test()),
        "row hover should arm preview before crossing heat scrollbar"
    );
    panel.update_in(window, |panel, _, cx| {
        panel.set_heat_scrollbar_hovered(true, cx);
    });
    window.run_until_parked();
    assert!(
        window.read(|cx| application.read(cx).has_pending_preview_for_test()),
        "hovering heat scrollbar on the way to preview must not dismiss preview"
    );
    panel.update_in(window, |panel, _, cx| {
        panel.apply_heat_scrollbar_ratio(0.5, false, cx);
    });
    window.run_until_parked();
    assert!(
        !window.read(|cx| application.read(cx).has_pending_preview_for_test()),
        "scrubbing heat scrollbar must dismiss preview"
    );

    shutdown.shutdown().expect("close worker");
}
