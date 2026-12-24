//! Three-form GPUI Kit 0.12.0 view for the top-edge paste queue capsule.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::{Selectable, Sizable};
use gpui_kit::{
    Context, Entity, IntoElement, MouseButton, Render, WeakEntity, Window, div, prelude::*, px,
};

use crate::clipboard::ClipboardApplication;
use crate::clipboard::paste_queue::{PasteQueueEntrySnapshot, PasteQueueSnapshot};
use crate::clipboard::queue_capsule::CapsuleForm;
use crate::icons::MaterialIcon;
use crate::theme::Theme;
use crate::ui::metrics::RADIUS_CONTROL;
use crate::ui::typography::{TEXT_BODY, TEXT_LABEL, TEXT_META};

struct InlineEdit {
    uid: u64,
    state: Entity<TextareaState>,
}

pub(crate) struct PasteQueueCapsuleView {
    form: CapsuleForm,
    snapshot: PasteQueueSnapshot,
    pinned: bool,
    application: WeakEntity<ClipboardApplication>,
    inline_edit: Option<InlineEdit>,
    dragging_index: Option<usize>,
    drag_target_index: Option<usize>,
}

impl PasteQueueCapsuleView {
    pub(crate) fn new(
        form: CapsuleForm,
        snapshot: PasteQueueSnapshot,
        pinned: bool,
        application: WeakEntity<ClipboardApplication>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            form,
            snapshot,
            pinned,
            application,
            inline_edit: None,
            dragging_index: None,
            drag_target_index: None,
        }
    }

    pub(crate) fn sync_state(
        &mut self,
        form: CapsuleForm,
        snapshot: PasteQueueSnapshot,
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        self.form = form;
        self.snapshot = snapshot;
        self.pinned = pinned;
        if let Some(edit) = &self.inline_edit
            && !self.snapshot.entries.iter().any(|e| e.uid == edit.uid)
        {
            self.inline_edit = None;
        }
        cx.notify();
    }

    fn begin_inline_edit(
        &mut self,
        uid: u64,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = cx.new(|cx| TextareaState::new(window, cx).default_value(text));
        self.inline_edit = Some(InlineEdit { uid, state });
        let app = self.application.clone();
        cx.defer(move |cx| {
            let _ = app.update(cx, |app, cx| app.set_queue_capsule_editing(true, cx));
        });
        cx.notify();
    }

    fn finish_inline_edit(&mut self, save: bool, cx: &mut Context<Self>) {
        if let Some(edit) = self.inline_edit.take() {
            if save {
                let text = edit.state.read(cx).value().to_string();
                let uid = edit.uid;
                let app = self.application.clone();
                cx.defer(move |cx| {
                    let _ = app.update(cx, |app, cx| app.queue_edit_plain_text(uid, text, cx));
                });
            }
            let app = self.application.clone();
            cx.defer(move |cx| {
                let _ = app.update(cx, |app, cx| app.set_queue_capsule_editing(false, cx));
            });
            cx.notify();
        }
    }

    fn render_minimal(&self, theme: Theme, _cx: &mut Context<Self>) -> impl IntoElement {
        let order_icon = if self.snapshot.reverse {
            MaterialIcon::ExpandLess
        } else {
            MaterialIcon::ExpandMore
        };
        let progress = format!("{}/{}", self.snapshot.cursor, self.snapshot.len);
        let app_click = self.application.clone();
        div()
            .id("paste-queue-capsule-minimal")
            .debug_selector(|| "paste-queue-capsule-minimal".into())
            .size_full()
            .px_2()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                let app = app_click.clone();
                cx.defer(move |cx| {
                    let _ = app.update(cx, |app, cx| app.open_queue_capsule_expanded(cx));
                });
            })
            .child(
                gpui_kit::component::Icon::new(order_icon)
                    .size(px(12.0))
                    .text_color(theme.accent),
            )
            .child(
                Label::new(progress)
                    .text_size(px(TEXT_META))
                    .text_color(theme.text),
            )
            .when(self.snapshot.is_completed, |row| {
                row.child(
                    gpui_kit::component::Icon::new(MaterialIcon::Check)
                        .size(px(12.0))
                        .text_color(theme.success),
                )
            })
            .when(
                self.snapshot.loop_paste && !self.snapshot.is_completed,
                |row| {
                    row.child(
                        gpui_kit::component::Icon::new(MaterialIcon::Undo)
                            .size(px(12.0))
                            .text_color(theme.accent),
                    )
                },
            )
    }

    fn render_compact(&self, theme: Theme, _cx: &mut Context<Self>) -> impl IntoElement {
        let progress = format!("{}/{}", self.snapshot.cursor, self.snapshot.len);
        let preview = if self.snapshot.is_completed {
            "队列已全部粘贴".to_owned()
        } else {
            self.snapshot
                .next_preview
                .clone()
                .unwrap_or_else(|| "待粘贴项".into())
        };
        let app_click = self.application.clone();
        div()
            .id("paste-queue-capsule-compact")
            .debug_selector(|| "paste-queue-capsule-compact".into())
            .size_full()
            .px_3()
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                let app = app_click.clone();
                cx.defer(move |cx| {
                    let _ = app.update(cx, |app, cx| app.open_queue_capsule_expanded(cx));
                });
            })
            .child(Tag::secondary().xsmall().child(progress))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_size(px(TEXT_BODY))
                    .text_color(theme.text)
                    .truncate()
                    .child(preview),
            )
    }

    fn render_expanded(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let app_reverse = self.application.clone();
        let app_swap = self.application.clone();
        let app_reset = self.application.clone();
        let app_loop = self.application.clone();
        let app_pin = self.application.clone();
        let app_fold = self.application.clone();
        let app_close = self.application.clone();
        let app_clear = self.application.clone();
        let pinned = self.pinned;
        let loop_paste = self.snapshot.loop_paste;
        let reverse = self.snapshot.reverse;

        let header = div()
            .w_full()
            .h(px(34.0))
            .px_2()
            .border_b_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Label::new("粘贴队列")
                            .text_size(px(TEXT_LABEL))
                            .text_color(theme.text),
                    )
                    .child(
                        Tag::secondary()
                            .xsmall()
                            .child(format!("{}/{}", self.snapshot.cursor, self.snapshot.len)),
                    ),
            )
            .child(
                Toolbar::new("paste-queue-capsule-header-toolbar")
                    .xsmall()
                    .p_0()
                    .gap(px(2.0))
                    .content(
                        Button::new("capsule-reverse")
                            .ghost()
                            .xsmall()
                            .icon(if reverse {
                                MaterialIcon::ExpandLess
                            } else {
                                MaterialIcon::ExpandMore
                            })
                            .tooltip(if reverse {
                                "倒序（LIFO），点击切换"
                            } else {
                                "顺序（FIFO），点击切换"
                            })
                            .accessibility_label("切换顺序")
                            .on_click(move |_, _, cx| {
                                let app = app_reverse.clone();
                                cx.defer(move |cx| {
                                    let _ = app.update(cx, |a, cx| a.queue_reverse_pending(cx));
                                });
                            }),
                    )
                    .content(
                        Button::new("capsule-swap")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ArrowUpDown)
                            .tooltip("交换接下来两条")
                            .accessibility_label("交换接下来两条")
                            .on_click(move |_, _, cx| {
                                let app = app_swap.clone();
                                cx.defer(move |cx| {
                                    let _ = app.update(cx, |a, cx| a.queue_swap_next_two(cx));
                                });
                            }),
                    )
                    .content(
                        Button::new("capsule-reset")
                            .ghost()
                            .xsmall()
                            .icon(IconName::RotateCcw)
                            .tooltip("回到第一条")
                            .accessibility_label("回到第一条")
                            .on_click(move |_, _, cx| {
                                let app = app_reset.clone();
                                cx.defer(move |cx| {
                                    let _ = app.update(cx, |a, cx| a.queue_reset_cursor(cx));
                                });
                            }),
                    )
                    .content(
                        Button::new("capsule-loop")
                            .ghost()
                            .xsmall()
                            .selected(loop_paste)
                            .icon(IconName::Repeat)
                            .tooltip(if loop_paste {
                                "循环粘贴已开启"
                            } else {
                                "开启循环粘贴"
                            })
                            .accessibility_label("循环粘贴")
                            .on_click(move |_, _, cx| {
                                let app = app_loop.clone();
                                cx.defer(move |cx| {
                                    let _ = app.update(cx, |a, cx| a.queue_toggle_loop(cx));
                                });
                            }),
                    )
                    .content(
                        Button::new("capsule-pin")
                            .ghost()
                            .xsmall()
                            .selected(pinned)
                            .icon(IconName::Pin)
                            .tooltip(if pinned {
                                "取消固定"
                            } else {
                                "固定展开"
                            })
                            .accessibility_label("固定展开")
                            .on_click(move |_, _, cx| {
                                let app = app_pin.clone();
                                cx.defer(move |cx| {
                                    let _ = app.update(cx, |a, cx| {
                                        a.set_queue_capsule_pinned(!pinned, cx)
                                    });
                                });
                            }),
                    )
                    .content(
                        Button::new("capsule-fold")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Minimize2)
                            .tooltip("折叠胶囊")
                            .accessibility_label("折叠胶囊")
                            .on_click(move |_, _, cx| {
                                let app = app_fold.clone();
                                cx.defer(move |cx| {
                                    let _ = app.update(cx, |a, cx| {
                                        a.collapse_queue_capsule_to_minimal(cx)
                                    });
                                });
                            }),
                    )
                    .content(
                        Button::new("capsule-close")
                            .ghost()
                            .xsmall()
                            .icon(MaterialIcon::Close)
                            .tooltip("隐藏胶囊")
                            .accessibility_label("隐藏胶囊")
                            .on_click(move |_, _, cx| {
                                let app = app_close.clone();
                                cx.defer(move |cx| {
                                    let _ = app
                                        .update(cx, |a, cx| a.hide_queue_capsule("user_close", cx));
                                });
                            }),
                    ),
            );

        let body = if let Some(edit) = &self.inline_edit {
            div()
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
                        .child(Textarea::new(&edit.state).size_full()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("capsule-edit-cancel")
                                .outline()
                                .xsmall()
                                .label("取消")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.finish_inline_edit(false, cx);
                                })),
                        )
                        .child(
                            Button::new("capsule-edit-save")
                                .primary()
                                .xsmall()
                                .label("保存")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.finish_inline_edit(true, cx);
                                })),
                        ),
                )
                .into_any_element()
        } else {
            let mut rows = Vec::with_capacity(self.snapshot.entries.len());
            for (index, entry) in self.snapshot.entries.iter().enumerate() {
                rows.push(self.render_entry_row(index, entry, theme, cx));
            }
            div()
                .id("paste-queue-capsule-list")
                .flex_1()
                .min_h_0()
                .p_1()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .overflow_y_scrollbar()
                .children(rows)
                .into_any_element()
        };

        let footer = div()
            .w_full()
            .h(px(34.0))
            .px_2()
            .border_t_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .child(
                Button::new("capsule-clear-all")
                    .outline()
                    .xsmall()
                    .label("清空队列")
                    .on_click(move |_, _, cx| {
                        let app = app_clear.clone();
                        cx.defer(move |cx| {
                            let _ = app.update(cx, |a, cx| a.clear_paste_queue(None, cx));
                        });
                    }),
            )
            .child(
                Label::new("拖动序号改序 · 点击条目直接粘贴")
                    .text_size(px(TEXT_META))
                    .text_color(theme.text_muted),
            );

        div()
            .debug_selector(|| "paste-queue-capsule-expanded".into())
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .child(footer)
    }

    fn render_entry_row(
        &self,
        index: usize,
        entry: &PasteQueueEntrySnapshot,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let uid = entry.uid;
        let is_drop_target =
            self.drag_target_index == Some(index) && self.dragging_index != Some(index);
        let app_paste = self.application.clone();
        let app_remove = self.application.clone();
        let editable_text = entry.editable_text.clone();

        div()
            .id(("capsule-queue-row", uid))
            .w_full()
            .h(px(34.0))
            .px_2()
            .rounded(px(RADIUS_CONTROL))
            .bg(if entry.is_next {
                theme.accent_soft
            } else {
                theme.surface
            })
            .border_1()
            .border_color(if is_drop_target {
                theme.accent
            } else if entry.is_next {
                theme.border_active
            } else {
                theme.border_subtle
            })
            .flex()
            .items_center()
            .gap(px(6.0))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.dragging_index.is_some() && this.drag_target_index != Some(index) {
                    this.drag_target_index = Some(index);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    if let Some(from) = this.dragging_index.take() {
                        let to = this.drag_target_index.take().unwrap_or(index);
                        if from != to {
                            let app = this.application.clone();
                            cx.defer(move |cx| {
                                let _ = app.update(cx, |a, cx| a.queue_move_entry(from, to, cx));
                            });
                        }
                        cx.notify();
                    }
                }),
            )
            .child(
                div()
                    .id(("capsule-queue-handle", uid))
                    .w(px(22.0))
                    .h(px(22.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_CONTROL))
                    .cursor_grab()
                    .text_size(px(TEXT_META))
                    .text_color(if entry.pasted {
                        theme.text_muted
                    } else if entry.is_next {
                        theme.accent_text
                    } else {
                        theme.text_secondary
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.dragging_index = Some(index);
                            this.drag_target_index = Some(index);
                            cx.notify();
                        }),
                    )
                    .child(format!("{}", index + 1)),
            )
            .child(
                div()
                    .id(("capsule-queue-body", uid))
                    .min_w_0()
                    .flex_1()
                    .cursor_pointer()
                    .text_size(px(TEXT_BODY))
                    .text_color(if entry.pasted {
                        theme.text_muted
                    } else {
                        theme.text
                    })
                    .truncate()
                    .on_click(move |_, _, cx| {
                        let app = app_paste.clone();
                        cx.defer(move |cx| {
                            let _ = app.update(cx, |a, cx| a.queue_paste_uid_direct(uid, cx));
                        });
                    })
                    .child(entry.preview.clone()),
            )
            .when_some(editable_text, |row, text| {
                row.child(
                    Button::new(("capsule-row-edit", uid))
                        .ghost()
                        .xsmall()
                        .icon(MaterialIcon::Edit)
                        .tooltip("编辑为纯文本")
                        .accessibility_label("编辑为纯文本")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.begin_inline_edit(uid, text.clone(), window, cx);
                        })),
                )
            })
            .child(
                Button::new(("capsule-row-remove", uid))
                    .ghost()
                    .xsmall()
                    .icon(MaterialIcon::Delete)
                    .tooltip("移除")
                    .accessibility_label("移除")
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let app = app_remove.clone();
                        cx.defer(move |cx| {
                            let _ = app.update(cx, |a, cx| a.queue_remove_uid(uid, cx));
                        });
                    }),
            )
    }
}

impl Render for PasteQueueCapsuleView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::motion::observe_motion(window, cx);
        crate::theme::observe_theme(window, cx);
        let theme = Theme::active(cx);
        let app_hover = self.application.clone();

        div()
            .id("paste-queue-capsule-shell")
            .debug_selector(|| "paste-queue-capsule-shell".into())
            .size_full()
            .overflow_hidden()
            .rounded_b_lg()
            .border_1()
            .border_t_0()
            .border_color(theme.window_border)
            .bg(theme.canvas)
            .text_color(theme.text)
            .on_hover(move |hovered, _, cx| {
                let hovered = *hovered;
                let app = app_hover.clone();
                cx.defer(move |cx| {
                    let _ = app.update(cx, |a, cx| a.set_queue_capsule_hovered(hovered, cx));
                });
            })
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.dragging_index.take().is_some() {
                        this.drag_target_index = None;
                        cx.notify();
                    }
                }),
            )
            .child(match self.form {
                CapsuleForm::Minimal => self.render_minimal(theme, cx).into_any_element(),
                CapsuleForm::Compact => self.render_compact(theme, cx).into_any_element(),
                CapsuleForm::Expanded => self.render_expanded(theme, cx).into_any_element(),
            })
    }
}
