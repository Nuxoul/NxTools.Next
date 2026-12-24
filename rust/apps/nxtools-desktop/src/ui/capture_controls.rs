//! One header icon; runtime status remains a snapshot of the native capture owner.
use super::*;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{ButtonVariants as _, Toggle};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Sizable as _, label::Label};

impl ClipboardPanel {
    #[cfg(test)]
    pub(crate) fn capture_pause_test_snapshot(&self) -> crate::clipboard::CapturePauseSnapshot {
        self.capture_pause.clone()
    }
    pub(crate) fn with_capture_pause(
        mut self,
        snapshot: crate::clipboard::CapturePauseSnapshot,
    ) -> Self {
        self.capture_pause = snapshot;
        self
    }
    pub(crate) fn update_capture_pause(
        &mut self,
        snapshot: crate::clipboard::CapturePauseSnapshot,
        cx: &mut Context<Self>,
    ) {
        self.capture_pause = snapshot;
        cx.notify();
    }
    pub(crate) fn with_ocr_available(mut self, available: bool) -> Self {
        self.ocr_available = available;
        self
    }
    pub(crate) fn update_ocr_available(&mut self, available: bool, cx: &mut Context<Self>) {
        if self.ocr_available == available {
            return;
        }
        self.ocr_available = available;
        cx.notify();
    }
    fn request_capture_pause(&mut self, paused: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.capture_pause.pending {
            return;
        }
        self.dismiss_preview_for_input("capture_toggle", cx);
        // Block a second click immediately; never claim native application before its ACK.
        self.capture_pause.requested = paused;
        self.capture_pause.pending = true;
        self.capture_pause.failed = false;
        self.capture_pause.timed = false;
        self.focus_search_input(window, cx);
        schedule_entity_update(
            self.application.clone(),
            move |owner, cx| owner.set_capture_pause(paused, false, cx),
            cx,
        );
        cx.notify();
    }
    pub(super) fn render_capture_controls(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let snapshot = &self.capture_pause;
        let paused = snapshot.requested || snapshot.applied == Some(true);
        let label = if snapshot.failed {
            if snapshot.requested {
                "重试暂停记录"
            } else {
                "重试继续记录"
            }
        } else if paused {
            "继续记录"
        } else {
            "暂停记录"
        };
        let requested = if snapshot.failed {
            snapshot.requested
        } else {
            !paused
        };
        let panel = cx.entity().downgrade();
        let search_panel = cx.entity().downgrade();
        let split_panel = cx.entity().downgrade();
        let cleanup_panel = cx.entity().downgrade();
        let more_panel = cx.entity().downgrade();
        let pinned_rules = self.panel_prefs.pinned_cleanup_rules.clone();
        let current_layout = self.panel_prefs.ui_prefs.list_layout;
        let current_preset = self.panel_prefs.ui_prefs.item_display.preset();
        let heat_enabled = self.panel_prefs.ui_prefs.heat_scrollbar_enabled;
        let smooth_enabled = self.panel_prefs.ui_prefs.smooth_scroll_enabled;
        let materials_enabled = self.panel_prefs.ui_prefs.materials_tab_enabled;
        let multi_active = self.multi_select.is_visible();
        let search_open = self.search_bar_visible(cx);
        let category_panel = cx.entity().downgrade();
        div()
            .id("clipboard-capture-control-slot")
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation()
            })
            .child(
                Button::new("clipboard-header-search")
                    .debug_selector(|| "clipboard-header-search".into())
                    .small()
                    .ghost()
                    .selected(search_open)
                    .icon(IconName::Search)
                    .accessibility_label("搜索历史")
                    .tooltip(if search_open {
                        "收起搜索 (Esc)"
                    } else {
                        "搜索筛选 (Ctrl+F)"
                    })
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ = search_panel.update(cx, |panel, cx| {
                            panel.toggle_search_bar(window, cx);
                        });
                    }),
            )
            .child(
                Button::new("clipboard-split-layout-toggle")
                    .debug_selector(|| "clipboard-split-layout-toggle".into())
                    .small()
                    .ghost()
                    .selected(current_layout != nxtools_core::ClipboardListLayout::Single)
                    .icon(match current_layout {
                        nxtools_core::ClipboardListLayout::Single => {
                            IconName::SquareSplitHorizontal
                        }
                        nxtools_core::ClipboardListLayout::SideBySide => IconName::Columns2,
                        nxtools_core::ClipboardListLayout::Stacked => IconName::Rows2,
                    })
                    .accessibility_label("切换分栏布局")
                    .tooltip(format!("分栏：{}", current_layout.label()))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let next = current_layout.next();
                        let _ = split_panel.update(cx, |panel, cx| {
                            panel.set_list_layout(next, cx);
                        });
                    }),
            )
            .child(
                div()
                    .debug_selector(|| "clipboard-fixed-display".into())
                    .child(
                        Toggle::new("clipboard-fixed-display-toggle")
                            .small()
                            .checked(self.fixed_display)
                            .icon(IconName::Pin)
                            .tooltip(if self.fixed_display {
                                "取消置顶"
                            } else {
                                "置顶窗口"
                            })
                            .on_click(cx.listener(|panel, checked, _, cx| {
                                panel.fixed_display = *checked;
                                panel.dismiss_preview_for_input("fixed_display_toggle", cx);
                                info!(event = "clipboard.panel.fixed_changed", session_id = %panel.session_id, enabled = *checked);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                Button::new("clipboard-quick-cleanup")
                    .debug_selector(|| "clipboard-quick-cleanup".into())
                    .small()
                    .ghost()
                    .icon(IconName::Ellipsis)
                    .accessibility_label("更多操作")
                    .tooltip("更多操作")
                    .dropdown_menu_with_anchor(
                        gpui_kit::Anchor::TopRight,
                        move |mut menu, _window, _cx| {
                            menu = menu.min_w(px(212.0));
                            for preset in nxtools_core::ClipboardItemDisplayPreset::ALL {
                                let panel_handle = more_panel.clone();
                                let label = if current_preset == Some(preset) {
                                    format!("✓ 卡片预设：{}", preset.label())
                                } else {
                                    format!("卡片预设：{}", preset.label())
                                };
                                menu = menu.item(PopupMenuItem::new(label).on_click(
                                    move |_, _, cx| {
                                        let panel_handle = panel_handle.clone();
                                        cx.defer(move |cx| {
                                            let _ = panel_handle.update(cx, |panel, cx| {
                                                panel.apply_item_display_preset(preset, cx);
                                            });
                                        });
                                    },
                                ));
                            }
                            menu = menu.separator();
                            {
                                let panel_handle = more_panel.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(if heat_enabled {
                                        "✓ 热度滚动条"
                                    } else {
                                        "热度滚动条"
                                    })
                                    .on_click(move |_, _, cx| {
                                        let panel_handle = panel_handle.clone();
                                        cx.defer(move |cx| {
                                            let _ = panel_handle.update(cx, |panel, cx| {
                                                panel.toggle_heat_scrollbar(cx);
                                            });
                                        });
                                    }),
                                );
                            }
                            {
                                let panel_handle = more_panel.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(if smooth_enabled {
                                        "✓ 平滑滚轮"
                                    } else {
                                        "平滑滚轮"
                                    })
                                    .on_click(move |_, _, cx| {
                                        let panel_handle = panel_handle.clone();
                                        cx.defer(move |cx| {
                                            let _ = panel_handle.update(cx, |panel, cx| {
                                                panel.toggle_smooth_scroll(cx);
                                            });
                                        });
                                    }),
                                );
                            }
                            {
                                let panel_handle = more_panel.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(if materials_enabled {
                                        "✓ 素材标签页（Emoji/符号/图库）"
                                    } else {
                                        "素材标签页（Emoji/符号/图库）"
                                    })
                                    .on_click(move |_, _, cx| {
                                        let panel_handle = panel_handle.clone();
                                        cx.defer(move |cx| {
                                            let _ = panel_handle.update(cx, |panel, cx| {
                                                panel.toggle_materials_tab(cx);
                                            });
                                        });
                                    }),
                                );
                            }
                            {
                                let panel_handle = more_panel.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(if multi_active {
                                        "✓ 退出多选模式"
                                    } else {
                                        "进入多选模式"
                                    })
                                    .on_click(move |_, _, cx| {
                                        let panel_handle = panel_handle.clone();
                                        cx.defer(move |cx| {
                                            let _ = panel_handle.update(cx, |panel, cx| {
                                                panel.toggle_multi_select_mode(cx);
                                            });
                                        });
                                    }),
                                );
                            }
                            {
                                let panel_handle = category_panel.clone();
                                menu = menu.item(
                                    PopupMenuItem::new("新建来源应用分类…").on_click(
                                        move |_, window, cx| {
                                            let panel_handle = panel_handle.clone();
                                            let win = window.window_handle();
                                            cx.defer(move |cx| {
                                                let _ = win.update(cx, |_, window, app| {
                                                    let _ = panel_handle.update(app, |panel, cx| {
                                                        panel.begin_category_editor(
                                                            None, window, cx,
                                                        );
                                                    });
                                                });
                                            });
                                        },
                                    ),
                                );
                            }
                            menu = menu.separator();
                            for rule in &pinned_rules {
                                let rule_clone = rule.clone();
                                let panel_handle = cleanup_panel.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(rule.name.clone()).on_click(
                                        move |_, window, cx| {
                                            let panel_handle = panel_handle.clone();
                                            let rule_clone = rule_clone.clone();
                                            let win = window.window_handle();
                                            cx.defer(move |cx| {
                                                let _ = win.update(cx, |_, window, app| {
                                                    let _ = panel_handle.update(app, |panel, cx| {
                                                        panel.preview_and_confirm_cleanup_rule(
                                                            rule_clone, window, cx,
                                                        );
                                                    });
                                                });
                                            });
                                        },
                                    ),
                                );
                            }
                            let invalid_panel = cleanup_panel.clone();
                            menu.item(
                                PopupMenuItem::new("清理失效文件项…").on_click(
                                    move |_, window, cx| {
                                        let panel_handle = invalid_panel.clone();
                                        let win = window.window_handle();
                                        cx.defer(move |cx| {
                                            let _ = win.update(cx, |_, window, app| {
                                                let _ = panel_handle.update(app, |panel, cx| {
                                                    panel.preview_and_confirm_invalid_files(
                                                        window, cx,
                                                    );
                                                });
                                            });
                                        });
                                    },
                                ),
                            )
                        },
                    ),
            )
            .child(
                Button::new("clipboard-capture-pause")
                    .debug_selector(|| "clipboard-capture-pause".into())
                    .small()
                    .ghost()
                    .icon(if paused {
                        IconName::Play
                    } else {
                        IconName::Pause
                    })
                    .accessibility_label(label)
                    .tooltip(format!("{} · {label}", snapshot.label()))
                    .disabled(snapshot.pending)
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        let _ = panel.update(cx, |panel, cx| {
                            panel.request_capture_pause(requested, window, cx)
                        });
                    }),
            )
    }
    pub(super) fn render_capture_failure(&self) -> gpui_kit::Div {
        div().when(self.capture_pause.failed, |row| {
            row.debug_selector(|| "clipboard-capture-failure".into())
                .mb_2()
                .child(
                    Label::new(format!(
                        "{}，点击右上角图标重试",
                        self.capture_pause.label()
                    ))
                    .text_sm(),
                )
        })
    }
}
