//! Tag management & per-item note editing overlays inside ClipboardPanel.

use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::form::{Field, Form};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{Context, Hsla, Window, div, prelude::*, px};
use nxtools_clipboard::{ClipboardTag, DEFAULT_TAG_COLOR, TAG_COLOR_PALETTE};

use super::*;

pub(super) fn tag_hsla(hex: &str) -> Hsla {
    if let Some(parsed) = nxtools_clipboard::parse_color_literal(hex) {
        gpui_kit::rgba(
            ((parsed.r as u32) << 24)
                | ((parsed.g as u32) << 16)
                | ((parsed.b as u32) << 8)
                | (parsed.a as u32),
        )
        .into()
    } else {
        gpui_kit::rgba(0x3b82f6ff).into()
    }
}

impl ClipboardPanel {
    pub(super) fn open_tag_manager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.category_editor = None;
        self.editing_item_id = None;
        self.note_editor_item_id = None;
        self.new_favorite_open = false;
        self.tag_manager_open = true;
        self.tag_create_open = self.tags.is_empty();
        self.tag_search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.tag_name_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        if self.tag_create_open {
            self.tag_name_input.focus_handle(cx).focus(window, cx);
        } else {
            self.tag_search_input.focus_handle(cx).focus(window, cx);
        }
        self.reload_tags(cx);
        cx.notify();
    }

    pub(super) fn close_tag_manager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tag_manager_open = false;
        self.tag_create_open = false;
        self.search_input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(super) fn reload_tags(&mut self, cx: &mut Context<Self>) {
        let worker = self.history_worker.clone();
        cx.spawn(async move |panel, cx| {
            if let Ok(tags) = worker.tags_async().await {
                let _ = panel.update(cx, |panel, cx| {
                    panel.tags = Rc::new(tags);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn create_new_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.tag_name_input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.set_operation_status(PanelStatus::Error("请输入标签名称".into()), cx);
            return;
        }
        let color = if self.tag_selected_color.is_empty() {
            DEFAULT_TAG_COLOR.to_owned()
        } else {
            self.tag_selected_color.clone()
        };
        self.tag_name_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.tag_create_open = false;
        let worker = self.history_worker.clone();
        let now = nxtools_ipc::unix_time_ms();
        cx.spawn(async move |panel, cx| {
            let created = worker.create_tag_async(name, color, now).await;
            let tags = worker.tags_async().await.ok();
            let _ = panel.update(cx, |panel, cx| {
                if let Some(tags) = tags {
                    panel.tags = Rc::new(tags);
                }
                match created {
                    Ok(tag) => {
                        panel.set_operation_status(
                            PanelStatus::Notice(format!("已创建标签「{}」", tag.name)),
                            cx,
                        );
                    }
                    Err(err) => {
                        panel.set_operation_status(
                            PanelStatus::Error(format!("创建标签失败：{err}")),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn delete_tag_by_id(&mut self, tag_id: String, cx: &mut Context<Self>) {
        let worker = self.history_worker.clone();
        cx.spawn(async move |panel, cx| {
            let deleted = worker.delete_tag_async(tag_id.clone()).await;
            let tags = worker.tags_async().await.ok();
            let _ = panel.update(cx, |panel, cx| {
                if let Some(tags) = tags {
                    panel.tags = Rc::new(tags);
                }
                if deleted.unwrap_or(false) {
                    panel
                        .history_filters
                        .query
                        .tag_ids
                        .retain(|id| id != &tag_id);
                    panel.set_operation_status(PanelStatus::Notice("已删除标签".into()), cx);
                    panel.refresh_entries(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn toggle_item_tag(&mut self, item_id: i64, tag_id: String, cx: &mut Context<Self>) {
        let worker = self.history_worker.clone();
        let now = nxtools_ipc::unix_time_ms();
        cx.spawn(async move |panel, cx| {
            let toggled = worker.toggle_item_tag_async(item_id, tag_id, now).await;
            let tags = worker.tags_async().await.ok();
            let _ = panel.update(cx, |panel, cx| {
                if let Some(tags) = tags {
                    panel.tags = Rc::new(tags);
                }
                if let Ok(added) = toggled {
                    panel.set_operation_status(
                        PanelStatus::Notice(if added {
                            "已添加标签".into()
                        } else {
                            "已移除标签".into()
                        }),
                        cx,
                    );
                    panel.refresh_entries(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn batch_apply_tag_to_selection(&mut self, tag_id: String, cx: &mut Context<Self>) {
        let ids = self.multi_select.selected_ids.clone();
        if ids.is_empty() {
            return;
        }
        let worker = self.history_worker.clone();
        let now = nxtools_ipc::unix_time_ms();
        cx.spawn(async move |panel, cx| {
            let result = worker.batch_add_tag_async(ids, tag_id, now).await;
            let tags = worker.tags_async().await.ok();
            let _ = panel.update(cx, |panel, cx| {
                if let Some(tags) = tags {
                    panel.tags = Rc::new(tags);
                }
                if let Ok(added) = result {
                    panel.set_operation_status(
                        PanelStatus::Notice(format!("已为选中条目批量打标签（新增 {added} 项）")),
                        cx,
                    );
                    panel.refresh_entries(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn begin_note_edit(
        &mut self,
        item_id: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.category_editor = None;
        self.editing_item_id = None;
        self.tag_manager_open = false;
        self.note_editor_item_id = Some(item_id);
        let existing = self.item_notes.get(&item_id).cloned().unwrap_or_default();
        self.note_editor_input
            .update(cx, |state, cx| state.set_value(existing, window, cx));
        self.note_editor_input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(super) fn cancel_note_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.note_editor_item_id = None;
        self.search_input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(super) fn save_note_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item_id) = self.note_editor_item_id.take() else {
            return;
        };
        let note = self.note_editor_input.read(cx).value().to_string();
        self.search_input.focus_handle(cx).focus(window, cx);
        let worker = self.history_worker.clone();
        cx.spawn(async move |panel, cx| {
            let saved = worker.set_item_note_async(item_id, note).await;
            let _ = panel.update(cx, |panel, cx| {
                match saved {
                    Ok(normalized) => {
                        if normalized.is_empty() {
                            Rc::make_mut(&mut panel.item_notes).remove(&item_id);
                            panel
                                .set_operation_status(PanelStatus::Notice("已清空备注".into()), cx);
                        } else {
                            Rc::make_mut(&mut panel.item_notes).insert(item_id, normalized);
                            panel
                                .set_operation_status(PanelStatus::Notice("备注已保存".into()), cx);
                        }
                        panel.refresh_entries(cx);
                    }
                    Err(err) => {
                        panel.set_operation_status(
                            PanelStatus::Error(format!("保存备注失败：{err}")),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_tag_manager_overlay(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let selected_color = self.tag_selected_color.clone();
        let multi_active = self.multi_select.is_active();
        let multi_count = self.multi_select.len();
        let active_filter_tags = self.history_filters.query.tag_ids.clone();
        let has_active_tags = !active_filter_tags.is_empty();
        let create_open = self.tag_create_open || self.tags.is_empty();
        let tag_query = self.tag_search_input.read(cx).value().trim().to_lowercase();

        let swatches = TAG_COLOR_PALETTE.into_iter().map(|hex| {
            let is_selected = selected_color.eq_ignore_ascii_case(hex);
            let panel = cx.entity().downgrade();
            div()
                .id(gpui_kit::SharedString::from(format!("tag-swatch-{hex}")))
                .w(px(16.0))
                .h(px(16.0))
                .rounded_full()
                .cursor_pointer()
                .bg(tag_hsla(hex))
                .border_2()
                .border_color(if is_selected {
                    Hsla::from(theme.text)
                } else {
                    gpui_kit::transparent_black()
                })
                .on_mouse_down(gpui_kit::MouseButton::Left, move |_, _, app| {
                    app.stop_propagation();
                    let hex_owned = hex.to_owned();
                    schedule_entity_update(
                        panel.clone(),
                        move |panel, cx| {
                            panel.tag_selected_color = hex_owned;
                            cx.notify();
                        },
                        app,
                    );
                })
        });

        let filtered_tags: Vec<&ClipboardTag> = self
            .tags
            .iter()
            .filter(|tag| tag_query.is_empty() || tag.name.to_lowercase().contains(&tag_query))
            .collect();

        let tag_chips = filtered_tags.into_iter().map(|tag| {
            let tag_id_action = tag.id.clone();
            let tag_id_delete = tag.id.clone();
            let is_filtered = active_filter_tags.iter().any(|id| id == &tag.id);
            let panel_action = cx.entity().downgrade();
            let panel_delete = cx.entity().downgrade();
            let chip_group = gpui_kit::SharedString::from(format!("tag-chip-{}", tag.id));
            let dot_color = tag_hsla(&tag.color);
            div()
                .id(gpui_kit::SharedString::from(format!(
                    "tag-manager-row-{}",
                    tag.id
                )))
                .group(chip_group.clone())
                .px(px(8.0))
                .py(px(4.0))
                .rounded_full()
                .cursor_pointer()
                .bg(if is_filtered {
                    theme.accent_soft
                } else {
                    theme.surface
                })
                .border_1()
                .border_color(if is_filtered {
                    theme.accent
                } else {
                    theme.border_subtle
                })
                .hover(move |s| {
                    if is_filtered {
                        s.bg(theme.accent_soft)
                    } else {
                        s.bg(theme.surface_hover)
                    }
                })
                .flex()
                .items_center()
                .gap(px(5.0))
                .on_click(move |_, window, app| {
                    app.stop_propagation();
                    let id = tag_id_action.clone();
                    if multi_active {
                        schedule_entity_update(
                            panel_action.clone(),
                            move |panel, cx| panel.batch_apply_tag_to_selection(id, cx),
                            app,
                        );
                    } else {
                        let _ = panel_action.update(app, |panel, cx| {
                            panel.toggle_tag_filter(id, window, cx);
                        });
                    }
                })
                .child(
                    div()
                        .w(px(7.0))
                        .h(px(7.0))
                        .flex_none()
                        .rounded_full()
                        .bg(dot_color),
                )
                .child(
                    div()
                        .max_w(px(140.0))
                        .truncate()
                        .text_size(px(TEXT_META))
                        .text_color(if is_filtered {
                            theme.accent_text
                        } else {
                            theme.text
                        })
                        .child(tag.name.clone()),
                )
                .when(tag.item_count > 0, |chip| {
                    chip.child(
                        div()
                            .text_size(px(TEXT_META))
                            .text_color(theme.text_muted)
                            .child(format!("{}", tag.item_count)),
                    )
                })
                .child(
                    div()
                        .id(gpui_kit::SharedString::from(format!(
                            "tag-row-delete-{}",
                            tag.id
                        )))
                        .w(px(14.0))
                        .h(px(14.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .invisible()
                        .group_hover(chip_group, |s| s.visible())
                        .hover(move |s| s.bg(theme.surface_pressed))
                        .tooltip(|window, cx| Tooltip::new("删除标签").build(window, cx))
                        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(move |_, _, app| {
                            app.stop_propagation();
                            let id = tag_id_delete.clone();
                            schedule_entity_update(
                                panel_delete.clone(),
                                move |panel, cx| {
                                    panel.delete_tag_by_id(id, cx);
                                },
                                app,
                            );
                        })
                        .child(
                            Icon::new(MaterialIcon::Close)
                                .size(px(10.0))
                                .text_color(theme.text_muted),
                        ),
                )
        });

        let panel_toggle_create = cx.entity().downgrade();
        let panel_clear = cx.entity().downgrade();
        let panel_create = cx.entity().downgrade();
        let panel_close = cx.entity().downgrade();

        div()
            .debug_selector(|| "clipboard-tag-manager".into())
            .absolute()
            .top(px(66.0))
            .right_2()
            .left_2()
            .max_h(px(320.0))
            .p_3()
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_raised)
            .shadow_lg()
            .occlude()
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Label::new("标签")
                                    .text_size(px(TEXT_BODY))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(theme.text),
                            )
                            .when(multi_active, |row| {
                                row.child(
                                    div()
                                        .text_size(px(TEXT_META))
                                        .text_color(theme.accent_text)
                                        .child(format!("点击贴到已选 {multi_count} 项")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Button::new("clipboard-tag-toggle-create")
                                    .ghost()
                                    .xsmall()
                                    .selected(create_open)
                                    .icon(MaterialIcon::Add)
                                    .tooltip("新建标签")
                                    .accessibility_label("新建标签")
                                    .on_click(move |_, window, app| {
                                        app.stop_propagation();
                                        let _ = panel_toggle_create.update(app, |panel, cx| {
                                            panel.tag_create_open = !panel.tag_create_open;
                                            if panel.tag_create_open {
                                                panel
                                                    .tag_name_input
                                                    .focus_handle(cx)
                                                    .focus(window, cx);
                                            }
                                            cx.notify();
                                        });
                                    }),
                            )
                            .when(has_active_tags, |row| {
                                row.child(
                                    Button::new("clipboard-tag-clear-filter")
                                        .ghost()
                                        .xsmall()
                                        .label("重置")
                                        .tooltip("清除已选标签筛选")
                                        .on_click(move |_, window, app| {
                                            app.stop_propagation();
                                            let _ = panel_clear.update(app, |panel, cx| {
                                                panel.history_filters.query.tag_ids.clear();
                                                panel.refresh_entries(cx);
                                                if panel.panel_prefs.ui_prefs.list_layout
                                                    != nxtools_core::ClipboardListLayout::Single
                                                {
                                                    panel.refresh_favorites_split_pane(cx);
                                                }
                                                panel.focus_search_input(window, cx);
                                                cx.notify();
                                            });
                                        }),
                                )
                            })
                            .child(
                                Button::new("clipboard-tag-manager-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(MaterialIcon::Close)
                                    .accessibility_label("关闭标签面板")
                                    .on_click(move |_, window, app| {
                                        app.stop_propagation();
                                        let _ = panel_close.update(app, |panel, cx| {
                                            panel.close_tag_manager(window, cx)
                                        });
                                    }),
                            ),
                    ),
            )
            .when(!self.tags.is_empty(), |box_el| {
                box_el.child(Input::new(&self.tag_search_input).small())
            })
            .when(create_open, |box_el| {
                box_el
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.tag_name_input).small()),
                            )
                            .child(
                                Button::new("clipboard-tag-create")
                                    .primary()
                                    .small()
                                    .label("新建")
                                    .on_click(move |_, window, app| {
                                        app.stop_propagation();
                                        let _ = panel_create.update(app, |panel, cx| {
                                            panel.create_new_tag(window, cx)
                                        });
                                    }),
                            ),
                    )
                    .child(div().flex().items_center().gap_2().children(swatches))
            })
            .child(
                div()
                    .id("clipboard-tag-manager-list")
                    .max_h(px(184.0))
                    .overflow_y_scrollbar()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .when(self.tags.is_empty(), |list| {
                                list.child(
                                    div()
                                        .py_2()
                                        .text_size(px(TEXT_META))
                                        .text_color(theme.text_muted)
                                        .child("还没有标签，输入名称并选色即可创建；搜索支持 tag:名称。"),
                                )
                            })
                            .children(tag_chips),
                    ),
            )
    }

    pub(super) fn render_note_editor_overlay(&self, cx: &mut Context<Self>) -> Div {
        let theme = self.theme;
        let panel_cancel = cx.entity().downgrade();
        let panel_save = cx.entity().downgrade();
        div()
            .debug_selector(|| "clipboard-note-editor".into())
            .absolute()
            .top(px(72.0))
            .left_2()
            .right_2()
            .p_3()
            .rounded(px(RADIUS_CONTROL))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_raised)
            .shadow_lg()
            .occlude()
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .flex()
            .flex_col()
            .gap_2()
            .child(
                Form::vertical().small().child(
                    Field::new()
                        .label("编辑条目标注（备注）")
                        .child(
                            div()
                                .h(px(96.0))
                                .child(Textarea::new(&self.note_editor_input).size_full()),
                        )
                        .description(
                            "清空文本并保存可移除备注；支持在搜索框使用 note:关键词 检索。",
                        ),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("clipboard-note-cancel")
                            .outline()
                            .small()
                            .label("取消")
                            .on_click(move |_, window, app| {
                                app.stop_propagation();
                                let _ = panel_cancel
                                    .update(app, |panel, cx| panel.cancel_note_edit(window, cx));
                            }),
                    )
                    .child(
                        Button::new("clipboard-note-save")
                            .primary()
                            .small()
                            .label("保存备注")
                            .on_click(move |_, window, app| {
                                app.stop_propagation();
                                let _ = panel_save
                                    .update(app, |panel, cx| panel.save_note_edit(window, cx));
                            }),
                    ),
            )
    }
}
