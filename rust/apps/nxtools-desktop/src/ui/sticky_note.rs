//! Top-most interactive desktop sticky note window (text inline edit, image zoom/pan,
//! file open/reveal, opacity levels, collapse-to-capsule, and BigBang word split).

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::{Disableable, Selectable, Sizable};
use gpui_kit::{
    Context, Entity, FocusHandle, Focusable as _, IntoElement, MouseButton, ObjectFit, Pixels,
    Point, Render, ScrollDelta, WeakEntity, Window, div, img, prelude::*, px,
};
use nxtools_clipboard::{
    ClipboardItem, ClipboardKind, JoinSeparator, SplitGranularity, TokenKind, WordSplitToken,
    join_selected_tokens, parse_color_literal, split_words,
};
use nxtools_protocol::WindowResizeEdge;

use crate::clipboard::ClipboardApplication;
use crate::clipboard::sticky::StickyNoteRecord;
use crate::icons::MaterialIcon;
use crate::theme::Theme;
use crate::ui::metrics::RADIUS_CONTROL;
use crate::ui::typography::{TEXT_BODY, TEXT_LABEL, TEXT_META};

const HEADER_DRAG_THRESHOLD_PX: f32 = 4.0;
const NOTICE_AUTO_DISMISS_DELAY: Duration = Duration::from_millis(1_800);

pub(crate) struct StickyNoteView {
    item: ClipboardItem,
    record: StickyNoteRecord,
    application: WeakEntity<ClipboardApplication>,
    focus_handle: FocusHandle,
    header_drag_start: Option<Point<Pixels>>,
    // Text editing state
    editing: bool,
    editor: Option<Entity<TextareaState>>,
    confirm_discard_close: bool,
    // Word split (BigBang) state
    split_granularity: SplitGranularity,
    join_separator: JoinSeparator,
    split_tokens: Vec<WordSplitToken>,
    selected_tokens: BTreeSet<usize>,
    last_clicked_token: Option<usize>,
    // Image zoom / pan state
    image_zoom: f32,
    image_pan_x: f32,
    image_pan_y: f32,
    image_drag_origin: Option<(Point<Pixels>, f32, f32)>,
    // Brief inline feedback
    notice: Option<String>,
    notice_generation: u64,
    _bounds_subscription: gpui_kit::Subscription,
}

impl StickyNoteView {
    pub(crate) fn new(
        item: ClipboardItem,
        record: StickyNoteRecord,
        application: WeakEntity<ClipboardApplication>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let split_tokens = if record.word_split_mode && item.kind == ClipboardKind::Text {
            split_words(&item.text, SplitGranularity::Word)
        } else {
            Vec::new()
        };
        let bounds_subscription = cx.observe_window_bounds(window, |this, window, cx| {
            let bounds = window.bounds();
            let item_id = this.item.id;
            let x = bounds.origin.x.as_f32().round() as i32;
            let y = bounds.origin.y.as_f32().round() as i32;
            let w = bounds.size.width.as_f32().round() as i32;
            let h = bounds.size.height.as_f32().round() as i32;
            let app = this.application.clone();
            cx.defer(move |cx| {
                let _ = app.update(cx, |app, cx| {
                    app.update_sticky_bounds(item_id, x, y, w, h, cx);
                });
            });
        });
        Self {
            item,
            record,
            application,
            focus_handle: cx.focus_handle(),
            header_drag_start: None,
            editing: false,
            editor: None,
            confirm_discard_close: false,
            split_granularity: SplitGranularity::Word,
            join_separator: JoinSeparator::Smart,
            split_tokens,
            selected_tokens: BTreeSet::new(),
            last_clicked_token: None,
            image_zoom: 1.0,
            image_pan_x: 0.0,
            image_pan_y: 0.0,
            image_drag_origin: None,
            notice: None,
            notice_generation: 0,
            _bounds_subscription: bounds_subscription,
        }
    }

    fn show_notice(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.notice = Some(message.into());
        self.notice_generation = self.notice_generation.wrapping_add(1);
        let generation = self.notice_generation;
        cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(NOTICE_AUTO_DISMISS_DELAY)
                .await;
            let _ = view.update(cx, |this, cx| {
                if this.notice_generation == generation {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn sync_record(&mut self, record: StickyNoteRecord, cx: &mut Context<Self>) {
        let entered_split = record.word_split_mode && !self.record.word_split_mode;
        self.record = record;
        if entered_split && self.item.kind == ClipboardKind::Text {
            self.rebuild_tokens();
        }
        cx.notify();
    }

    pub(crate) fn sync_record_and_item(
        &mut self,
        item: ClipboardItem,
        record: StickyNoteRecord,
        cx: &mut Context<Self>,
    ) {
        self.item = item;
        self.record = record;
        if self.record.word_split_mode && self.item.kind == ClipboardKind::Text {
            self.rebuild_tokens();
        }
        cx.notify();
    }

    pub(crate) fn mark_text_saved(&mut self, cx: &mut Context<Self>) {
        self.editing = false;
        self.editor = None;
        self.confirm_discard_close = false;
        self.show_notice("已保存到历史记录", cx);
    }

    fn rebuild_tokens(&mut self) {
        self.split_tokens = split_words(&self.item.text, self.split_granularity);
        self.selected_tokens.clear();
        self.last_clicked_token = None;
    }

    fn has_unsaved_edit(&self, cx: &Context<Self>) -> bool {
        if !self.editing {
            return false;
        }
        self.editor
            .as_ref()
            .is_some_and(|ed| ed.read(cx).value().as_ref() != self.item.text.as_str())
    }

    fn begin_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.item.kind != ClipboardKind::Text {
            return;
        }
        let text = self.item.text.clone();
        let editor = cx.new(|cx| TextareaState::new(window, cx).default_value(text));
        editor.focus_handle(cx).focus(window, cx);
        self.editor = Some(editor);
        self.editing = true;
        self.confirm_discard_close = false;
        self.notice = None;
        if self.record.word_split_mode {
            self.record.word_split_mode = false;
            let item_id = self.item.id;
            let app = self.application.clone();
            cx.defer(move |cx| {
                let _ = app.update(cx, |app, cx| {
                    app.set_sticky_word_split_mode(item_id, false, cx);
                });
            });
        }
        cx.notify();
    }

    fn save_edit(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        let new_text = editor.read(cx).value().to_string();
        if new_text == self.item.text {
            self.editing = false;
            self.editor = None;
            self.confirm_discard_close = false;
            cx.notify();
            return;
        }
        let item_id = self.item.id;
        let app = self.application.clone();
        cx.defer(move |cx| {
            let _ = app.update(cx, |app, cx| app.save_sticky_text(item_id, new_text, cx));
        });
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_unsaved_edit(cx) && !self.confirm_discard_close {
            self.confirm_discard_close = true;
            self.show_notice("有未保存修改，再次点击关闭将丢弃", cx);
            return;
        }
        window.remove_window();
        let item_id = self.item.id;
        let app = self.application.clone();
        cx.defer(move |cx| {
            let _ = app.update(cx, |app, cx| app.close_sticky_note(item_id, true, cx));
        });
    }

    fn toggle_word_split(&mut self, cx: &mut Context<Self>) {
        if self.item.kind != ClipboardKind::Text {
            return;
        }
        self.editing = false;
        self.editor = None;
        self.confirm_discard_close = false;
        let next = !self.record.word_split_mode;
        self.record.word_split_mode = next;
        if next {
            self.rebuild_tokens();
        }
        let item_id = self.item.id;
        let app = self.application.clone();
        cx.defer(move |cx| {
            let _ = app.update(cx, |app, cx| {
                app.set_sticky_word_split_mode(item_id, next, cx)
            });
        });
        cx.notify();
    }

    fn title_preview(&self) -> String {
        const STICKY_TITLE_MAX_CHARS: usize = 8;
        match self.item.kind {
            ClipboardKind::Text => {
                let first = self
                    .item
                    .text
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("文本便签")
                    .trim();
                let mut out: String = first.chars().take(STICKY_TITLE_MAX_CHARS).collect();
                if first.chars().count() > STICKY_TITLE_MAX_CHARS {
                    out.push('…');
                }
                out
            }
            ClipboardKind::Image => {
                format!("图片 {}×{}", self.item.image_width, self.item.image_height)
            }
            ClipboardKind::Files => format!("{} 个文件", self.item.file_paths.len()),
        }
    }

    fn render_collapsed(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let item_id = self.item.id;
        let app_drag = self.application.clone();
        let app_dblclick = self.application.clone();
        let app_expand = self.application.clone();
        let icon = match self.item.kind {
            ClipboardKind::Text => IconName::FileText,
            ClipboardKind::Image => IconName::Image,
            ClipboardKind::Files => IconName::Folder,
        };
        div()
            .id("sticky-note-collapsed")
            .debug_selector(move || format!("sticky-note-collapsed-{item_id}"))
            .size_full()
            .px_2()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .id("sticky-collapsed-drag-region")
                    .debug_selector(|| "sticky-collapsed-drag-region".into())
                    .min_w_0()
                    .flex_1()
                    .h_full()
                    .overflow_hidden()
                    .cursor_grab()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui_kit::MouseDownEvent, _, _| {
                            this.header_drag_start = Some(event.position);
                        }),
                    )
                    .on_mouse_move(cx.listener(
                        move |this, event: &gpui_kit::MouseMoveEvent, _, cx| {
                            let Some(start) = this.header_drag_start else {
                                return;
                            };
                            if !event.dragging() {
                                this.header_drag_start = None;
                                return;
                            }
                            let dx = (event.position.x - start.x).as_f32();
                            let dy = (event.position.y - start.y).as_f32();
                            if dx * dx + dy * dy
                                >= HEADER_DRAG_THRESHOLD_PX * HEADER_DRAG_THRESHOLD_PX
                            {
                                this.header_drag_start = None;
                                let app = app_drag.clone();
                                cx.defer(move |cx| {
                                    let _ = app
                                        .update(cx, |app, _| app.begin_sticky_window_move(item_id));
                                });
                            }
                        },
                    ))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.header_drag_start = None),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.header_drag_start = None),
                    )
                    .on_click(move |event: &gpui_kit::ClickEvent, _, cx| {
                        if event.click_count() >= 2 && event.click_count().is_multiple_of(2) {
                            cx.stop_propagation();
                            let app = app_dblclick.clone();
                            cx.defer(move |cx| {
                                let _ = app
                                    .update(cx, |app, cx| app.toggle_sticky_collapse(item_id, cx));
                            });
                        }
                    })
                    .child(Icon::new(icon).size(px(12.0)).text_color(theme.accent))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(TEXT_META))
                            .text_color(theme.text)
                            .child(self.title_preview()),
                    ),
            )
            .child(
                div()
                    .id("sticky-collapsed-actions")
                    .debug_selector(|| "sticky-collapsed-actions".into())
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Button::new("sticky-expand")
                            .debug_selector(|| "sticky-expand".into())
                            .ghost()
                            .xsmall()
                            .icon(IconName::Maximize2)
                            .tooltip("展开便签")
                            .accessibility_label("展开便签")
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                let app = app_expand.clone();
                                cx.defer(move |cx| {
                                    let _ = app.update(cx, |app, cx| {
                                        app.toggle_sticky_collapse(item_id, cx)
                                    });
                                });
                            }),
                    )
                    .child(
                        Button::new("sticky-collapsed-close")
                            .debug_selector(|| "sticky-collapsed-close".into())
                            .ghost()
                            .xsmall()
                            .icon(MaterialIcon::Close)
                            .tooltip("关闭便签")
                            .accessibility_label("关闭便签")
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.request_close(window, cx);
                            })),
                    ),
            )
    }

    fn render_word_split(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let joined = join_selected_tokens(
            &self.split_tokens,
            &self.selected_tokens,
            self.join_separator,
        );
        let has_selected = !joined.is_empty();
        let granularity = self.split_granularity;
        let separator = self.join_separator;
        let app_copy = self.application.clone();
        let app_paste = self.application.clone();
        let joined_copy = joined.clone();
        let joined_paste = joined.clone();

        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.0))
            .pb_1()
            .border_b_1()
            .border_color(theme.border_subtle)
            .child(
                Button::new("sticky-split-granularity")
                    .outline()
                    .xsmall()
                    .label(match granularity {
                        SplitGranularity::Word => "按词切分",
                        SplitGranularity::Character => "按字切分",
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.split_granularity = match this.split_granularity {
                            SplitGranularity::Word => SplitGranularity::Character,
                            SplitGranularity::Character => SplitGranularity::Word,
                        };
                        this.rebuild_tokens();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("sticky-split-sep")
                    .outline()
                    .xsmall()
                    .label(separator.label())
                    .tooltip("点击切换选中词块拼接方式")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let idx = JoinSeparator::ALL
                            .iter()
                            .position(|&s| s == this.join_separator)
                            .unwrap_or(0);
                        this.join_separator =
                            JoinSeparator::ALL[(idx + 1) % JoinSeparator::ALL.len()];
                        cx.notify();
                    })),
            )
            .child(
                Button::new("sticky-split-all")
                    .ghost()
                    .xsmall()
                    .label("全选")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected_tokens = this
                            .split_tokens
                            .iter()
                            .enumerate()
                            .filter(|(_, t)| t.kind != TokenKind::Newline)
                            .map(|(i, _)| i)
                            .collect();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("sticky-split-clear")
                    .ghost()
                    .xsmall()
                    .label("清空")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected_tokens.clear();
                        this.last_clicked_token = None;
                        cx.notify();
                    })),
            );

        let chips = self.split_tokens.iter().enumerate().map(|(index, token)| {
            if token.kind == TokenKind::Newline {
                return div().w_full().h(px(2.0)).into_any_element();
            }
            let selected = self.selected_tokens.contains(&index);
            let is_entity = token.kind == TokenKind::Entity;
            div()
                .id(("word-split-chip", index))
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(RADIUS_CONTROL))
                .cursor_pointer()
                .border_1()
                .border_color(if selected {
                    theme.accent
                } else if is_entity {
                    theme.border_active
                } else {
                    theme.border_subtle
                })
                .bg(if selected {
                    theme.accent
                } else {
                    theme.surface
                })
                .text_size(px(TEXT_BODY))
                .text_color(if selected {
                    theme.accent_foreground
                } else if is_entity {
                    theme.accent_text
                } else {
                    theme.text
                })
                .on_click(
                    cx.listener(move |this, event: &gpui_kit::ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if event.modifiers().shift
                            && let Some(anchor) = this.last_clicked_token
                        {
                            let (lo, hi) = if anchor <= index {
                                (anchor, index)
                            } else {
                                (index, anchor)
                            };
                            for i in lo..=hi {
                                if this
                                    .split_tokens
                                    .get(i)
                                    .is_some_and(|t| t.kind != TokenKind::Newline)
                                {
                                    this.selected_tokens.insert(i);
                                }
                            }
                        } else if !this.selected_tokens.remove(&index) {
                            this.selected_tokens.insert(index);
                        }
                        this.last_clicked_token = Some(index);
                        cx.notify();
                    }),
                )
                .child(token.text.clone())
                .into_any_element()
        });

        div()
            .debug_selector(|| "sticky-word-split-view".into())
            .flex_1()
            .min_h_0()
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(controls)
            .child(
                div()
                    .id("sticky-word-split-chips")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_wrap()
                    .content_start()
                    .gap(px(5.0))
                    .overflow_y_scrollbar()
                    .children(chips),
            )
            .child(
                div()
                    .pt_1()
                    .border_t_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .min_h(px(20.0))
                            .max_h(px(44.0))
                            .px_2()
                            .py_1()
                            .rounded(px(RADIUS_CONTROL))
                            .bg(theme.surface)
                            .text_size(px(TEXT_META))
                            .text_color(if has_selected {
                                theme.text
                            } else {
                                theme.text_muted
                            })
                            .truncate()
                            .child(if has_selected {
                                joined
                            } else {
                                "点击词块勾选（Shift 连续选择），支持智能中英拼接".into()
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("sticky-split-copy")
                                    .outline()
                                    .xsmall()
                                    .disabled(!has_selected)
                                    .label("复制选中")
                                    .on_click(move |_, _, cx| {
                                        let text = joined_copy.clone();
                                        let app = app_copy.clone();
                                        cx.defer(move |cx| {
                                            let _ = app.update(cx, |app, cx| {
                                                app.send_sticky_text_action(text, false, cx);
                                            });
                                        });
                                    }),
                            )
                            .child(
                                Button::new("sticky-split-paste")
                                    .primary()
                                    .xsmall()
                                    .disabled(!has_selected)
                                    .label("粘贴选中")
                                    .on_click(move |_, _, cx| {
                                        let text = joined_paste.clone();
                                        let app = app_paste.clone();
                                        cx.defer(move |cx| {
                                            let _ = app.update(cx, |app, cx| {
                                                app.send_sticky_text_action(text, true, cx);
                                            });
                                        });
                                    }),
                            ),
                    ),
            )
    }

    fn render_body(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        if self.record.word_split_mode && self.item.kind == ClipboardKind::Text {
            return self.render_word_split(theme, cx).into_any_element();
        }
        match self.item.kind {
            ClipboardKind::Text => {
                if self.editing
                    && let Some(editor) = &self.editor
                {
                    return div()
                        .flex_1()
                        .min_h_0()
                        .p_2()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .child(Textarea::new(editor).size_full()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap_2()
                                .child(
                                    Button::new("sticky-edit-cancel")
                                        .outline()
                                        .xsmall()
                                        .label("取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.editing = false;
                                            this.editor = None;
                                            this.confirm_discard_close = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("sticky-edit-save")
                                        .primary()
                                        .xsmall()
                                        .label("保存")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.save_edit(cx);
                                        })),
                                ),
                        )
                        .into_any_element();
                }
                let color = (self.item.text.len() <= 96)
                    .then(|| parse_color_literal(&self.item.text))
                    .flatten();
                div()
                    .id("sticky-text-body")
                    .flex_1()
                    .min_h_0()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .overflow_y_scrollbar()
                    .when_some(color, |col, parsed| {
                        col.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(crate::ui::history::color_swatch(theme, parsed))
                                .child(Tag::secondary().xsmall().child(parsed.to_hex())),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .text_size(px(TEXT_BODY))
                            .text_color(theme.text)
                            .whitespace_normal()
                            .child(self.item.text.clone()),
                    )
                    .into_any_element()
            }
            ClipboardKind::Image => {
                let zoom = self.image_zoom;
                let zoom_pct = (zoom * 100.0).round() as i32;
                let path = PathBuf::from(&self.item.image_path);
                let base_w = (self.item.image_width.max(120) as f32).min(360.0);
                let base_h = (self.item.image_height.max(120) as f32).min(240.0);
                div()
                    .id("sticky-image-viewport")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .bg(theme.surface)
                    .on_scroll(cx.listener(|this, event: &gpui_kit::ScrollEvent, _, cx| {
                        let dy = match event.delta {
                            ScrollDelta::Lines(delta) => delta.y,
                            ScrollDelta::Pixels(delta) => delta.y.as_f32() / 24.0,
                        };
                        if dy.abs() > f32::EPSILON {
                            let factor = if dy > 0.0 { 1.15 } else { 1.0 / 1.15 };
                            this.image_zoom = (this.image_zoom * factor).clamp(0.25, 4.0);
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui_kit::MouseDownEvent, _, _| {
                            this.image_drag_origin =
                                Some((event.position, this.image_pan_x, this.image_pan_y));
                        }),
                    )
                    .on_mouse_move(
                        cx.listener(|this, event: &gpui_kit::MouseMoveEvent, _, cx| {
                            if let Some((start, sx, sy)) = this.image_drag_origin {
                                this.image_pan_x = sx + (event.position.x - start.x).as_f32();
                                this.image_pan_y = sy + (event.position.y - start.y).as_f32();
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| {
                            this.image_drag_origin = None;
                        }),
                    )
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .relative()
                            .left(px(self.image_pan_x))
                            .top(px(self.image_pan_y))
                            .w(px(base_w * zoom))
                            .h(px(base_h * zoom))
                            .child(img(path).size_full().object_fit(ObjectFit::Contain)),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom_2()
                            .right_2()
                            .flex()
                            .items_center()
                            .gap_1()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(Tag::secondary().xsmall().child(format!("{zoom_pct}%")))
                            .child(
                                Button::new("sticky-image-reset")
                                    .outline()
                                    .xsmall()
                                    .label("1:1")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.image_zoom = 1.0;
                                        this.image_pan_x = 0.0;
                                        this.image_pan_y = 0.0;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            ClipboardKind::Files => {
                let rows = self.item.file_paths.iter().enumerate().map(|(i, path)| {
                    let app_open = self.application.clone();
                    let target = nxtools_clipboard::ClipboardOpenTarget {
                        kind: nxtools_clipboard::ClipboardOpenTargetKind::File,
                        value: path.clone(),
                    };
                    div()
                        .id(("sticky-file-row", i))
                        .w_full()
                        .px_2()
                        .py_1()
                        .rounded(px(RADIUS_CONTROL))
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Icon::new(MaterialIcon::Folder)
                                .size(px(14.0))
                                .text_color(theme.accent),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_size(px(TEXT_META))
                                .text_color(theme.text)
                                .child(path.clone()),
                        )
                        .child(
                            Button::new(("sticky-file-open", i))
                                .ghost()
                                .xsmall()
                                .icon(MaterialIcon::OpenInNew)
                                .tooltip("在资源管理器中定位")
                                .accessibility_label("定位文件")
                                .on_click(move |_, _, cx| {
                                    let app = app_open.clone();
                                    let target = target.clone();
                                    cx.defer(move |cx| {
                                        let _ = app.update(cx, |app, _| {
                                            app.open_quick_target(&target);
                                        });
                                    });
                                }),
                        )
                });
                div()
                    .id("sticky-files-body")
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .overflow_y_scrollbar()
                    .children(rows)
                    .into_any_element()
            }
        }
    }
}

impl Render for StickyNoteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::motion::observe_motion(window, cx);
        crate::theme::observe_theme(window, cx);
        let theme = Theme::active(cx);
        let opacity = self.record.opacity();
        let item_id = self.item.id;

        let mut shell = div()
            .id(("sticky-note-shell", item_id as u64))
            .debug_selector(move || format!("sticky-note-shell-{item_id}"))
            .track_focus(&self.focus_handle)
            .size_full()
            .overflow_hidden()
            // Transparent when global Acrylic is active so Root's MaterialRoot paints the live
            // frosted backdrop/grain/UnderBorder contour; opaque scheme canvas in Solid mode.
            .bg(theme.canvas)
            .text_color(theme.text)
            .flex()
            .flex_col()
            .on_key_down(
                cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                    let key = event.keystroke.key.as_str();
                    if event.keystroke.modifiers.control
                        && key.eq_ignore_ascii_case("s")
                        && this.editing
                    {
                        cx.stop_propagation();
                        this.save_edit(cx);
                    } else if key == "escape" {
                        cx.stop_propagation();
                        if this.editing {
                            this.editing = false;
                            this.editor = None;
                            this.confirm_discard_close = false;
                            cx.notify();
                        } else if this.record.word_split_mode {
                            this.toggle_word_split(cx);
                        } else {
                            this.request_close(window, cx);
                        }
                    }
                }),
            );
        if opacity < 0.999 {
            shell = shell.opacity(opacity);
        }

        if self.record.collapsed {
            return shell.child(self.render_collapsed(theme, cx));
        }

        let opacity_pct = (opacity * 100.0).round() as i32;
        let app_drag = self.application.clone();
        let app_dblclick = self.application.clone();
        let app_opacity = self.application.clone();
        let app_collapse = self.application.clone();
        let app_copy = self.application.clone();
        let copy_text = match self.item.kind {
            ClipboardKind::Text => self.item.text.clone(),
            ClipboardKind::Files => self.item.file_paths.join("\n"),
            ClipboardKind::Image => self.item.image_path.clone(),
        };
        let is_text = self.item.kind == ClipboardKind::Text;

        let header = div()
            .id("sticky-note-header")
            .w_full()
            .h(px(34.0))
            .pt(px(2.0))
            .px_2()
            .border_b_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .child(
                div()
                    .id("sticky-header-drag-region")
                    .debug_selector(|| "sticky-header-drag-region".into())
                    .min_w_0()
                    .flex_1()
                    .h_full()
                    .overflow_hidden()
                    .cursor_grab()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui_kit::MouseDownEvent, _, _| {
                            this.header_drag_start = Some(event.position);
                        }),
                    )
                    .on_mouse_move(cx.listener(
                        move |this, event: &gpui_kit::MouseMoveEvent, _, cx| {
                            let Some(start) = this.header_drag_start else {
                                return;
                            };
                            if !event.dragging() {
                                this.header_drag_start = None;
                                return;
                            }
                            let dx = (event.position.x - start.x).as_f32();
                            let dy = (event.position.y - start.y).as_f32();
                            if dx * dx + dy * dy
                                >= HEADER_DRAG_THRESHOLD_PX * HEADER_DRAG_THRESHOLD_PX
                            {
                                this.header_drag_start = None;
                                let app = app_drag.clone();
                                cx.defer(move |cx| {
                                    let _ = app
                                        .update(cx, |app, _| app.begin_sticky_window_move(item_id));
                                });
                            }
                        },
                    ))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.header_drag_start = None),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.header_drag_start = None),
                    )
                    .on_click(move |event: &gpui_kit::ClickEvent, _, cx| {
                        if event.click_count() >= 2 && event.click_count().is_multiple_of(2) {
                            cx.stop_propagation();
                            let app = app_dblclick.clone();
                            cx.defer(move |cx| {
                                let _ = app
                                    .update(cx, |app, cx| app.toggle_sticky_collapse(item_id, cx));
                            });
                        }
                    })
                    .child(
                        Icon::new(IconName::StickyNote)
                            .size(px(13.0))
                            .text_color(theme.accent),
                    )
                    .child(
                        div()
                            .debug_selector(|| "sticky-header-title".into())
                            .min_w_0()
                            .flex_1()
                            .max_w(px(108.0))
                            .truncate()
                            .text_size(px(TEXT_LABEL))
                            .text_color(theme.text)
                            .child(self.title_preview()),
                    ),
            )
            .child(
                div()
                    .id("sticky-header-actions")
                    .debug_selector(|| "sticky-header-actions".into())
                    .flex_none()
                    .flex()
                    .items_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Toolbar::new(("sticky-header-toolbar", item_id as u64))
                            .xsmall()
                            .p_0()
                            .gap(px(2.0))
                            .when(is_text, |bar| {
                                bar.content(
                                    Button::new("sticky-toggle-edit")
                                        .debug_selector(|| "sticky-toggle-edit".into())
                                        .ghost()
                                        .xsmall()
                                        .selected(self.editing)
                                        .icon(MaterialIcon::Edit)
                                        .tooltip("就地编辑文本")
                                        .accessibility_label("编辑")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            if this.editing {
                                                this.editing = false;
                                                this.editor = None;
                                                cx.notify();
                                            } else {
                                                this.begin_edit(window, cx);
                                            }
                                        })),
                                )
                                .content(
                                    Button::new("sticky-toggle-split")
                                        .debug_selector(|| "sticky-toggle-split".into())
                                        .ghost()
                                        .xsmall()
                                        .selected(self.record.word_split_mode)
                                        .icon(IconName::Scissors)
                                        .tooltip("拆词复制 (BigBang)")
                                        .accessibility_label("拆词复制")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.toggle_word_split(cx);
                                        })),
                                )
                            })
                            .content(
                                Button::new("sticky-copy-all")
                                    .debug_selector(|| "sticky-copy-all".into())
                                    .ghost()
                                    .xsmall()
                                    .icon(MaterialIcon::ContentCopy)
                                    .tooltip("复制内容")
                                    .accessibility_label("复制")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        let text = copy_text.clone();
                                        let app = app_copy.clone();
                                        this.show_notice("已复制到剪贴板", cx);
                                        cx.defer(move |cx| {
                                            let _ = app.update(cx, |app, cx| {
                                                app.send_sticky_text_action(text, false, cx);
                                            });
                                        });
                                    })),
                            )
                            .content(
                                Button::new("sticky-opacity")
                                    .debug_selector(|| "sticky-opacity".into())
                                    .ghost()
                                    .xsmall()
                                    .label(format!("{opacity_pct}%"))
                                    .tooltip("切换透明度档位")
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        let app = app_opacity.clone();
                                        cx.defer(move |cx| {
                                            let _ = app.update(cx, |app, cx| {
                                                app.cycle_sticky_opacity(item_id, cx);
                                            });
                                        });
                                    }),
                            )
                            .content(
                                Button::new("sticky-collapse")
                                    .debug_selector(|| "sticky-collapse".into())
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Minimize2)
                                    .tooltip("折叠为胶囊")
                                    .accessibility_label("折叠")
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        let app = app_collapse.clone();
                                        cx.defer(move |cx| {
                                            let _ = app.update(cx, |app, cx| {
                                                app.toggle_sticky_collapse(item_id, cx);
                                            });
                                        });
                                    }),
                            )
                            .content(
                                Button::new("sticky-close")
                                    .debug_selector(|| "sticky-close".into())
                                    .ghost()
                                    .xsmall()
                                    .icon(MaterialIcon::Close)
                                    .tooltip("关闭便签")
                                    .accessibility_label("关闭")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.request_close(window, cx);
                                    })),
                            ),
                    ),
            );

        let resize_strip = |id: &'static str, edge: WindowResizeEdge| {
            let app = self.application.clone();
            div()
                .id(id)
                .debug_selector(move || id.into())
                .absolute()
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    let app = app.clone();
                    cx.defer(move |cx| {
                        let _ =
                            app.update(cx, |app, _| app.begin_sticky_window_resize(item_id, edge));
                    });
                })
        };

        shell
            .relative()
            .child(header)
            .when_some(self.notice.clone(), |col, notice| {
                col.child(
                    div()
                        .px_2()
                        .py(px(3.0))
                        .bg(theme.accent_soft)
                        .text_size(px(TEXT_META))
                        .text_color(theme.accent_text)
                        .child(notice),
                )
            })
            .child(self.render_body(theme, cx))
            // 8-direction resize rim around the expanded sticky note, keeping top-right buttons clear.
            .child(
                resize_strip("sticky-resize-left", WindowResizeEdge::Left)
                    .left_0()
                    .top(px(10.0))
                    .bottom(px(10.0))
                    .w(px(5.0))
                    .cursor_ew_resize(),
            )
            .child(
                resize_strip("sticky-resize-right", WindowResizeEdge::Right)
                    .right_0()
                    .top(px(34.0))
                    .bottom(px(10.0))
                    .w(px(5.0))
                    .cursor_ew_resize(),
            )
            .child(
                resize_strip("sticky-resize-top", WindowResizeEdge::Top)
                    .top_0()
                    .left(px(10.0))
                    .right(px(184.0))
                    .h(px(4.0))
                    .cursor_ns_resize(),
            )
            .child(
                resize_strip("sticky-resize-bottom", WindowResizeEdge::Bottom)
                    .bottom_0()
                    .left(px(10.0))
                    .right(px(12.0))
                    .h(px(5.0))
                    .cursor_ns_resize(),
            )
            .child(
                resize_strip("sticky-resize-top-left", WindowResizeEdge::TopLeft)
                    .top_0()
                    .left_0()
                    .w(px(10.0))
                    .h(px(10.0))
                    .cursor_nwse_resize(),
            )
            .child(
                resize_strip("sticky-resize-top-right", WindowResizeEdge::TopRight)
                    .top_0()
                    .right_0()
                    .w(px(5.0))
                    .h(px(5.0))
                    .cursor_nesw_resize(),
            )
            .child(
                resize_strip("sticky-resize-bottom-left", WindowResizeEdge::BottomLeft)
                    .bottom_0()
                    .left_0()
                    .w(px(10.0))
                    .h(px(10.0))
                    .cursor_nesw_resize(),
            )
            .child(
                resize_strip("sticky-resize-grip", WindowResizeEdge::BottomRight)
                    .right_0()
                    .bottom_0()
                    .w(px(12.0))
                    .h(px(12.0))
                    .cursor_nwse_resize(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Modifiers, size};
    use nxtools_clipboard::CaptureSource;

    fn sample_text_item() -> ClipboardItem {
        ClipboardItem {
            id: 77,
            kind: ClipboardKind::Text,
            text: "贴屏便签测试内容 Hello World".into(),
            image_path: String::new(),
            image_width: 0,
            image_height: 0,
            file_paths: Vec::new(),
            source: CaptureSource {
                window_handle: 1,
                process_id: 2,
                process_name: "notepad.exe".into(),
                process_icon_path: String::new(),
                window_title: String::new(),
            },
            captured_at_unix_ms: 1,
            last_used_at_unix_ms: 1,
            copy_count: 1,
            is_favorite: false,
            is_pinned: false,
            deleted_at_unix_ms: None,
        }
    }

    fn sample_record(collapsed: bool) -> StickyNoteRecord {
        StickyNoteRecord {
            item_id: 77,
            x: 100,
            y: 100,
            width: if collapsed { 168 } else { 340 },
            height: if collapsed { 30 } else { 280 },
            expanded_width: 340,
            expanded_height: 280,
            opacity_level: 0,
            collapsed,
            word_split_mode: false,
        }
    }

    #[gpui_kit::test]
    fn expanded_sticky_header_buttons_do_not_overlap_drag_region_and_click_cleanly(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let item = sample_text_item();
        let record = sample_record(false);
        let (view, surface) = cx.add_window_view(|window, cx| {
            StickyNoteView::new(item, record, WeakEntity::new_invalid(), window, cx)
        });
        surface.simulate_resize(size(px(340.0), px(280.0)));
        surface.refresh().expect("render expanded sticky note");

        let drag_bounds = surface
            .debug_bounds("sticky-header-drag-region")
            .expect("header drag region");
        let actions_bounds = surface
            .debug_bounds("sticky-header-actions")
            .expect("header actions region");
        assert!(
            drag_bounds.right() <= actions_bounds.left() + px(0.5),
            "drag region {drag_bounds:?} must not overlap top-right actions {actions_bounds:?}"
        );

        let split_bounds = surface
            .debug_bounds("sticky-toggle-split")
            .expect("word split button");
        surface.simulate_click(split_bounds.center(), Modifiers::none());
        surface.run_until_parked();
        view.read_with(surface, |this, _| {
            assert!(
                this.record.word_split_mode,
                "clicking top-right word-split button must toggle split mode"
            );
        });

        let edit_bounds = surface
            .debug_bounds("sticky-toggle-edit")
            .expect("edit button");
        surface.simulate_click(edit_bounds.center(), Modifiers::none());
        surface.run_until_parked();
        view.read_with(surface, |this, _| {
            assert!(
                this.editing,
                "clicking top-right edit button must enter inline edit mode"
            );
        });

        let close_bounds = surface.debug_bounds("sticky-close").expect("close button");
        let handle = surface.window_handle();
        surface.simulate_click(close_bounds.center(), Modifiers::none());
        surface.run_until_parked();
        assert!(
            !cx.windows().contains(&handle),
            "clicking top-right close button must close the sticky note window"
        );
    }

    #[gpui_kit::test]
    fn collapsed_sticky_close_button_does_not_overlap_drag_region_and_closes(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let item = sample_text_item();
        let record = sample_record(true);
        let (_view, surface) = cx.add_window_view(|window, cx| {
            StickyNoteView::new(item, record, WeakEntity::new_invalid(), window, cx)
        });
        surface.simulate_resize(size(px(168.0), px(30.0)));
        surface.refresh().expect("render collapsed sticky note");

        let drag_bounds = surface
            .debug_bounds("sticky-collapsed-drag-region")
            .expect("collapsed drag region");
        let actions_bounds = surface
            .debug_bounds("sticky-collapsed-actions")
            .expect("collapsed actions region");
        assert!(
            drag_bounds.right() <= actions_bounds.left() + px(0.5),
            "collapsed drag region {drag_bounds:?} must not overlap actions {actions_bounds:?}"
        );

        let close_bounds = surface
            .debug_bounds("sticky-collapsed-close")
            .expect("collapsed close button");
        let handle = surface.window_handle();
        surface.simulate_click(close_bounds.center(), Modifiers::none());
        surface.run_until_parked();
        assert!(
            !cx.windows().contains(&handle),
            "clicking collapsed close button must close the sticky note window"
        );
    }

    #[gpui_kit::test]
    fn all_six_expanded_sticky_buttons_work_without_triggering_window_move(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use nxtools_protocol::PlatformCommand;
        use std::rc::Rc;

        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("config.json");
        nxtools_core::AppConfig::default()
            .save_to(&config_path)
            .expect("seed config");
        let worker = crate::clipboard_worker::ClipboardCaptureWorkerHandle::spawn(
            dir.path().join("history.sqlite"),
            dir.path().join("images"),
            nxtools_clipboard::ClipboardRetentionPolicy {
                max_items: 100,
                retention_days: 0,
            },
            1000,
        )
        .expect("worker");
        let shutdown = worker.clone();
        let (platform, endpoint) = nxtools_ipc::platform_bridge(32);
        let _ = endpoint.open_connection_for_contract_test();
        let notifications =
            cx.update(|cx| cx.new(|_| crate::notifications::NotificationCenter::default()));
        let app = cx.update(|cx| {
            cx.new(|cx| {
                ClipboardApplication::new(
                    worker,
                    Rc::new(platform),
                    nxtools_core::AppConfig::default(),
                    config_path,
                    notifications,
                    cx,
                )
            })
        });
        while endpoint.try_receive_command_for_contract_test().is_ok() {}

        let item = sample_text_item();
        let record = sample_record(false);
        let app_weak = app.downgrade();
        let (view, surface) = cx.add_window_view(|window, cx| {
            StickyNoteView::new(item.clone(), record.clone(), app_weak, window, cx)
        });
        // Register active sticky entry with a synthetic HWND so BeginWindowMove would be emitted if triggered.
        let win_handle = surface.window_handle();
        let view_for_reg = view.clone();
        surface.update(|_, cx| {
            app.update(cx, |app, _| {
                app.register_sticky_for_test(
                    item.id,
                    win_handle,
                    view_for_reg,
                    9001,
                    record.clone(),
                );
            });
        });
        surface.simulate_resize(size(px(220.0), px(200.0)));
        surface.refresh().expect("render narrow sticky note");
        let narrow_title = surface
            .debug_bounds("sticky-header-title")
            .expect("narrow title bounds");
        let narrow_actions = surface
            .debug_bounds("sticky-header-actions")
            .expect("narrow actions bounds");
        assert!(
            narrow_title.right() <= narrow_actions.left() + px(0.5),
            "narrow sticky title {narrow_title:?} must never overlap right buttons {narrow_actions:?}"
        );

        surface.simulate_resize(size(px(340.0), px(280.0)));
        surface.refresh().expect("render wired sticky note");

        // Text title preview stays concise (<= 8 chars + ellipsis).
        view.read_with(surface, |this, _| {
            assert_eq!(this.title_preview(), "贴屏便签测试内容…");
        });

        let drain_commands = || {
            let mut cmds = Vec::new();
            while let Ok(env) = endpoint.try_receive_command_for_contract_test() {
                if let nxtools_protocol::Message::PlatformCommand(cmd) = env.message {
                    cmds.push(cmd);
                }
            }
            cmds
        };

        // 1. Copy button -> emits PasteText (copy-only), zero BeginWindowMove.
        let copy_bounds = surface.debug_bounds("sticky-copy-all").expect("copy");
        surface.simulate_click(copy_bounds.center(), Modifiers::none());
        surface.run_until_parked();
        let cmds = drain_commands();
        assert!(
            cmds.iter()
                .any(|c| matches!(c, PlatformCommand::PasteText(p) if !p.paste_after_write)),
            "copy button must send copy-only PasteText: {cmds:?}"
        );
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PlatformCommand::BeginWindowMove(_))),
            "copy button must not trigger BeginWindowMove"
        );
        view.read_with(surface, |this, _| {
            assert_eq!(this.notice.as_deref(), Some("已复制到剪贴板"));
        });

        // 2. Opacity button -> cycles opacity_level 0 -> 1, zero BeginWindowMove.
        let opacity_bounds = surface.debug_bounds("sticky-opacity").expect("opacity");
        surface.simulate_click(opacity_bounds.center(), Modifiers::none());
        surface.run_until_parked();
        let cmds = drain_commands();
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PlatformCommand::BeginWindowMove(_))),
            "opacity button must not trigger BeginWindowMove"
        );
        view.read_with(surface, |this, _| {
            assert_eq!(this.record.opacity_level, 1);
        });

        // 3. Word-split button -> toggles split mode, zero BeginWindowMove.
        let split_bounds = surface.debug_bounds("sticky-toggle-split").expect("split");
        surface.simulate_click(split_bounds.center(), Modifiers::none());
        surface.run_until_parked();
        let cmds = drain_commands();
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PlatformCommand::BeginWindowMove(_))),
            "word-split button must not trigger BeginWindowMove"
        );
        view.read_with(surface, |this, _| {
            assert!(this.record.word_split_mode);
        });

        // 4. Edit button -> enters edit mode, zero BeginWindowMove.
        let edit_bounds = surface.debug_bounds("sticky-toggle-edit").expect("edit");
        surface.simulate_click(edit_bounds.center(), Modifiers::none());
        surface.run_until_parked();
        let cmds = drain_commands();
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PlatformCommand::BeginWindowMove(_))),
            "edit button must not trigger BeginWindowMove"
        );
        view.read_with(surface, |this, _| {
            assert!(this.editing);
        });

        // 5. Dragging the left title bar past the 4px threshold DOES trigger BeginWindowMove,
        // while a plain mouse-down without dragging does not.
        let drag_bounds = surface
            .debug_bounds("sticky-header-drag-region")
            .expect("drag");
        let start = drag_bounds.center();
        surface.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        surface.run_until_parked();
        assert!(
            !drain_commands()
                .iter()
                .any(|c| matches!(c, PlatformCommand::BeginWindowMove(_))),
            "stationary press on title region must wait for drag threshold"
        );
        surface.simulate_mouse_move(
            gpui_kit::point(start.x + px(8.0), start.y + px(2.0)),
            Some(MouseButton::Left),
            Modifiers::none(),
        );
        surface.simulate_mouse_up(
            gpui_kit::point(start.x + px(8.0), start.y + px(2.0)),
            MouseButton::Left,
            Modifiers::none(),
        );
        surface.run_until_parked();
        let cmds = drain_commands();
        assert!(
            cmds.iter().any(
                |c| matches!(c, PlatformCommand::BeginWindowMove(m) if m.window_handle == 9001)
            ),
            "dragging title region past threshold must trigger BeginWindowMove: {cmds:?}"
        );

        // 5b. All 4 edges + corners trigger BeginWindowResize with the matching edge and stay
        // clear of the top-right action buttons.
        let actions_bounds = surface
            .debug_bounds("sticky-header-actions")
            .expect("actions bounds");
        for (selector, expected_edge) in [
            ("sticky-resize-left", WindowResizeEdge::Left),
            ("sticky-resize-right", WindowResizeEdge::Right),
            ("sticky-resize-top", WindowResizeEdge::Top),
            ("sticky-resize-bottom", WindowResizeEdge::Bottom),
            ("sticky-resize-top-left", WindowResizeEdge::TopLeft),
            ("sticky-resize-top-right", WindowResizeEdge::TopRight),
            ("sticky-resize-bottom-left", WindowResizeEdge::BottomLeft),
            ("sticky-resize-grip", WindowResizeEdge::BottomRight),
        ] {
            let strip = surface.debug_bounds(selector).expect(selector);
            let overlaps = strip.left() < actions_bounds.right()
                && strip.right() > actions_bounds.left()
                && strip.top() < actions_bounds.bottom()
                && strip.bottom() > actions_bounds.top();
            assert!(
                !overlaps,
                "resize strip {selector} ({strip:?}) must not overlap top-right actions ({actions_bounds:?})"
            );
            surface.simulate_mouse_down(strip.center(), MouseButton::Left, Modifiers::none());
            surface.run_until_parked();
            let cmds = drain_commands();
            assert!(
                cmds.iter().any(|c| matches!(
                    c,
                    PlatformCommand::BeginWindowResize(r)
                        if r.window_handle == 9001 && r.edge == Some(expected_edge)
                )),
                "pressing {selector} must emit BeginWindowResize({expected_edge:?}): {cmds:?}"
            );
        }

        // 6. Collapse button -> collapses to capsule without BeginWindowMove.
        let collapse_bounds = surface.debug_bounds("sticky-collapse").expect("collapse");
        surface.simulate_click(collapse_bounds.center(), Modifiers::none());
        surface.run_until_parked();
        let cmds = drain_commands();
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PlatformCommand::BeginWindowMove(_))),
            "collapse button must not trigger BeginWindowMove"
        );
        view.read_with(surface, |this, _| {
            assert!(this.record.collapsed);
        });

        // 7. Close button (collapsed) -> closes window and removes entry from registry.
        surface.refresh().expect("render collapsed sticky");
        let close_bounds = surface
            .debug_bounds("sticky-collapsed-close")
            .expect("collapsed close");
        surface.simulate_click(close_bounds.center(), Modifiers::none());
        surface.run_until_parked();
        let cmds = drain_commands();
        assert!(
            !cmds
                .iter()
                .any(|c| matches!(c, PlatformCommand::BeginWindowMove(_))),
            "close button must not trigger BeginWindowMove"
        );
        assert!(
            !cx.windows().contains(&win_handle),
            "close button must destroy sticky window"
        );
        app.read_with(cx, |app, _| {
            assert!(
                !app.has_sticky_for_test(item.id),
                "close button must unregister sticky note"
            );
        });
        shutdown.shutdown().expect("stop worker");
    }
}
