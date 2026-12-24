use super::*;
use gpui_kit::component::input::{Input, InputState};
use nxtools_clipboard::{CleanupPreviewReport, InvalidFileItemsPreview};
use nxtools_core::{
    CleanupCondition, CleanupField, CleanupOp, CleanupTimeUnit, ClipboardAppRule,
    ClipboardCleanupRule, ClipboardClickModifier, ClipboardDoubleTapConfig, ClipboardDoubleTapKey,
    ClipboardImagePasteFallbackMode, ClipboardMiddleMouseConfig, ClipboardNumberKeyScope,
    ClipboardPasteKeyMode, ClipboardPreviewTrigger, ClipboardQuickPasteSettings,
};

pub(in crate::main_window) struct ClipboardGroup2Editor {
    cleanup_preview: Option<(ClipboardCleanupRule, CleanupPreviewReport)>,
    cleanup_busy: bool,
    invalid_preview: Option<InvalidFileItemsPreview>,
    invalid_busy: bool,
    feedback: Option<String>,
    draft_field: CleanupField,
    draft_op: CleanupOp,
    draft_unit: CleanupTimeUnit,
    draft_match_all: bool,
    draft_keep_pinned: bool,
    draft_keep_favorites: bool,
    draft_keep_tagged: bool,
    draft_keep_noted: bool,
    draft_show_in_menu: bool,
    draft_app_capture: bool,
    draft_app_hotkeys: bool,
    draft_app_edge_hide: bool,
    draft_app_image_path: bool,
}

impl Default for ClipboardGroup2Editor {
    fn default() -> Self {
        Self {
            cleanup_preview: None,
            cleanup_busy: false,
            invalid_preview: None,
            invalid_busy: false,
            feedback: None,
            draft_field: CleanupField::Time,
            draft_op: CleanupOp::Before,
            draft_unit: CleanupTimeUnit::Days,
            draft_match_all: true,
            draft_keep_pinned: true,
            draft_keep_favorites: true,
            draft_keep_tagged: false,
            draft_keep_noted: false,
            draft_show_in_menu: true,
            draft_app_capture: true,
            draft_app_hotkeys: false,
            draft_app_edge_hide: false,
            draft_app_image_path: false,
        }
    }
}

fn middle_mouse_modifier_label(modifier: Option<ClipboardClickModifier>) -> &'static str {
    match modifier {
        None => "无修饰键（直接中键长按）",
        Some(ClipboardClickModifier::Control) => "Ctrl + 中键长按",
        Some(ClipboardClickModifier::Alt) => "Alt + 中键长按",
        Some(ClipboardClickModifier::Shift) => "Shift + 中键长按",
    }
}

fn condition_summary(cond: &CleanupCondition) -> String {
    let unit = cond
        .unit
        .filter(|_| cond.field == CleanupField::Time)
        .map(CleanupTimeUnit::label)
        .unwrap_or("");
    format!(
        "{} {} {}{}",
        cond.field.label(),
        cond.op.label(),
        cond.value,
        unit
    )
}

impl MainWindow {
    fn defer_clipboard_update(
        &self,
        resync_platform: bool,
        dismiss_preview: bool,
        mutate: impl FnOnce(&mut ClipboardSettings) + 'static,
        cx: &mut Context<Self>,
    ) {
        let clipboard = self.clipboard.clone();
        cx.defer(move |cx| {
            let _ = clipboard.update(cx, |app, cx| {
                app.update_clipboard_settings_and_sync(
                    resync_platform,
                    dismiss_preview,
                    mutate,
                    cx,
                );
            });
        });
    }

    pub(super) fn render_preview_trigger_selector(
        &self,
        current: ClipboardPreviewTrigger,
    ) -> AnyElement {
        let clipboard = self.clipboard.clone();
        Button::new("clipboard-preview-trigger")
            .outline()
            .label(current.label())
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                ClipboardPreviewTrigger::ALL.into_iter().fold(
                    menu.min_w(px(196.0)),
                    |menu, trigger| {
                        let clipboard = clipboard.clone();
                        menu.item(
                            PopupMenuItem::new(trigger.label())
                                .checked(trigger == current)
                                .on_click(move |_, _, cx| {
                                    let clipboard = clipboard.clone();
                                    cx.defer(move |cx| {
                                        let _ = clipboard.update(cx, |app, cx| {
                                            app.update_clipboard_settings_and_sync(
                                                false,
                                                true,
                                                |s| s.preview_trigger = trigger,
                                                cx,
                                            );
                                        });
                                    });
                                }),
                        )
                    },
                )
            })
            .into_any_element()
    }

    pub(super) fn render_paste_key_mode_selector(
        &self,
        current: ClipboardPasteKeyMode,
    ) -> AnyElement {
        let clipboard = self.clipboard.clone();
        Button::new("clipboard-paste-key-mode")
            .outline()
            .label(current.label())
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                ClipboardPasteKeyMode::ALL
                    .into_iter()
                    .fold(menu.min_w(px(228.0)), |menu, mode| {
                        let clipboard = clipboard.clone();
                        menu.item(
                            PopupMenuItem::new(mode.label())
                                .checked(mode == current)
                                .on_click(move |_, _, cx| {
                                    let clipboard = clipboard.clone();
                                    cx.defer(move |cx| {
                                        let _ = clipboard.update(cx, |app, cx| {
                                            app.update_clipboard_settings_and_sync(
                                                true,
                                                false,
                                                |s| s.paste_key_mode = mode,
                                                cx,
                                            );
                                        });
                                    });
                                }),
                        )
                    })
            })
            .into_any_element()
    }

    pub(super) fn render_image_paste_fallback_selector(
        &self,
        current: ClipboardImagePasteFallbackMode,
    ) -> AnyElement {
        let clipboard = self.clipboard.clone();
        Button::new("clipboard-image-paste-fallback")
            .outline()
            .label(current.label())
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                ClipboardImagePasteFallbackMode::ALL.into_iter().fold(
                    menu.min_w(px(268.0)),
                    |menu, mode| {
                        let clipboard = clipboard.clone();
                        menu.item(
                            PopupMenuItem::new(mode.label())
                                .checked(mode == current)
                                .on_click(move |_, _, cx| {
                                    let clipboard = clipboard.clone();
                                    cx.defer(move |cx| {
                                        let _ = clipboard.update(cx, |app, cx| {
                                            app.update_clipboard_settings_and_sync(
                                                true,
                                                false,
                                                |s| s.image_paste_fallback = mode,
                                                cx,
                                            );
                                        });
                                    });
                                }),
                        )
                    },
                )
            })
            .into_any_element()
    }

    pub(super) fn render_number_key_scope_selector(
        &self,
        current: ClipboardNumberKeyScope,
    ) -> AnyElement {
        let clipboard = self.clipboard.clone();
        Button::new("clipboard-number-key-scope")
            .outline()
            .label(current.label())
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                ClipboardNumberKeyScope::ALL.into_iter().fold(
                    menu.min_w(px(210.0)),
                    |menu, scope| {
                        let clipboard = clipboard.clone();
                        menu.item(
                            PopupMenuItem::new(scope.label())
                                .checked(scope == current)
                                .on_click(move |_, _, cx| {
                                    let clipboard = clipboard.clone();
                                    cx.defer(move |cx| {
                                        let _ = clipboard.update(cx, |app, cx| {
                                            app.update_clipboard_settings_and_sync(
                                                true,
                                                false,
                                                |s| s.number_key_scope = scope,
                                                cx,
                                            );
                                        });
                                    });
                                }),
                        )
                    },
                )
            })
            .into_any_element()
    }

    pub(super) fn render_quick_paste_controls(
        &self,
        settings: &ClipboardQuickPasteSettings,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let enabled = settings.enabled;
        let visible_items = settings.visible_items;
        let keep_last = settings.keep_last_position;
        let hotkey_display = settings.hotkey.display.clone();
        let owner_toggle = self.clipboard.clone();
        let owner_keep = self.clipboard.clone();
        let owner_minus = self.clipboard.clone();
        let owner_plus = self.clipboard.clone();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_2()
            .child(Tag::secondary().small().child(hotkey_display))
            .child(
                Button::new("clipboard-qp-items-minus")
                    .xsmall()
                    .outline()
                    .icon(gpui_kit::component::IconName::Minus)
                    .disabled(
                        !enabled || visible_items <= ClipboardQuickPasteSettings::MIN_VISIBLE_ITEMS,
                    )
                    .on_click(move |_, _, cx| {
                        let owner = owner_minus.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.update_clipboard_settings_and_sync(
                                    false,
                                    false,
                                    |s| {
                                        s.quick_paste.visible_items =
                                            s.quick_paste.visible_items.saturating_sub(1);
                                    },
                                    cx,
                                );
                            });
                        });
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(UI_MONO_FONT_FAMILY)
                    .text_color(self.theme.text_secondary)
                    .child(format!("{visible_items} 条")),
            )
            .child(
                Button::new("clipboard-qp-items-plus")
                    .xsmall()
                    .outline()
                    .icon(MaterialIcon::Add)
                    .disabled(
                        !enabled || visible_items >= ClipboardQuickPasteSettings::MAX_VISIBLE_ITEMS,
                    )
                    .on_click(move |_, _, cx| {
                        let owner = owner_plus.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.update_clipboard_settings_and_sync(
                                    false,
                                    false,
                                    |s| {
                                        s.quick_paste.visible_items =
                                            s.quick_paste.visible_items.saturating_add(1);
                                    },
                                    cx,
                                );
                            });
                        });
                    }),
            )
            .child(
                Switch::new("clipboard-qp-keep-pos")
                    .label("记住位置")
                    .checked(keep_last)
                    .disabled(!enabled)
                    .on_change(move |checked, _, cx| {
                        let checked = *checked;
                        let owner = owner_keep.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.update_clipboard_settings_and_sync(
                                    false,
                                    false,
                                    |s| s.quick_paste.keep_last_position = checked,
                                    cx,
                                );
                            });
                        });
                    }),
            )
            .child(
                Switch::new("clipboard-qp-enabled")
                    .checked(enabled)
                    .on_change(move |checked, _, cx| {
                        let checked = *checked;
                        let owner = owner_toggle.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.update_clipboard_settings_and_sync(
                                    true,
                                    false,
                                    |s| s.quick_paste.enabled = checked,
                                    cx,
                                );
                            });
                        });
                    }),
            )
            .into_any_element()
    }

    pub(super) fn render_double_tap_controls(
        &self,
        config: ClipboardDoubleTapConfig,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let owner_toggle = self.clipboard.clone();
        let owner_key = self.clipboard.clone();
        let owner_minus = self.clipboard.clone();
        let owner_plus = self.clipboard.clone();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_2()
            .child(
                Button::new("clipboard-double-tap-key")
                    .small()
                    .outline()
                    .disabled(!config.enabled)
                    .label(config.key.label())
                    .dropdown_caret(true)
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        ClipboardDoubleTapKey::ALL.into_iter().fold(
                            menu.min_w(px(188.0)),
                            |menu, key| {
                                let owner = owner_key.clone();
                                menu.item(
                                    PopupMenuItem::new(key.label())
                                        .checked(key == config.key)
                                        .on_click(move |_, _, cx| {
                                            let owner = owner.clone();
                                            cx.defer(move |cx| {
                                                let _ = owner.update(cx, |app, cx| {
                                                    app.update_clipboard_settings_and_sync(
                                                        true,
                                                        false,
                                                        |s| s.double_tap.key = key,
                                                        cx,
                                                    );
                                                });
                                            });
                                        }),
                                )
                            },
                        )
                    }),
            )
            .child(
                Button::new("clipboard-double-tap-ms-minus")
                    .xsmall()
                    .outline()
                    .icon(gpui_kit::component::IconName::Minus)
                    .disabled(
                        !config.enabled
                            || config.interval_ms <= ClipboardDoubleTapConfig::MIN_INTERVAL_MS,
                    )
                    .on_click(move |_, _, cx| {
                        let owner = owner_minus.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.update_clipboard_settings_and_sync(
                                    true,
                                    false,
                                    |s| {
                                        s.double_tap.interval_ms =
                                            s.double_tap.interval_ms.saturating_sub(50);
                                    },
                                    cx,
                                );
                            });
                        });
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(UI_MONO_FONT_FAMILY)
                    .text_color(self.theme.text_secondary)
                    .child(format!("{} ms", config.interval_ms)),
            )
            .child(
                Button::new("clipboard-double-tap-ms-plus")
                    .xsmall()
                    .outline()
                    .icon(MaterialIcon::Add)
                    .disabled(
                        !config.enabled
                            || config.interval_ms >= ClipboardDoubleTapConfig::MAX_INTERVAL_MS,
                    )
                    .on_click(move |_, _, cx| {
                        let owner = owner_plus.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.update_clipboard_settings_and_sync(
                                    true,
                                    false,
                                    |s| {
                                        s.double_tap.interval_ms =
                                            s.double_tap.interval_ms.saturating_add(50);
                                    },
                                    cx,
                                );
                            });
                        });
                    }),
            )
            .child(
                Switch::new("clipboard-double-tap-enabled")
                    .checked(config.enabled)
                    .on_change(move |checked, _, cx| {
                        let checked = *checked;
                        let owner = owner_toggle.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.update_clipboard_settings_and_sync(
                                    true,
                                    false,
                                    |s| s.double_tap.enabled = checked,
                                    cx,
                                );
                            });
                        });
                    }),
            )
            .into_any_element()
    }

    pub(super) fn render_middle_mouse_controls(
        &self,
        config: ClipboardMiddleMouseConfig,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let owner_toggle = self.clipboard.clone();
        let owner_mod = self.clipboard.clone();
        let owner_minus = self.clipboard.clone();
        let owner_plus = self.clipboard.clone();
        let choices = [
            None,
            Some(ClipboardClickModifier::Control),
            Some(ClipboardClickModifier::Alt),
            Some(ClipboardClickModifier::Shift),
        ];
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_2()
            .child(
                Button::new("clipboard-middle-mouse-mod")
                    .small()
                    .outline()
                    .disabled(!config.enabled)
                    .label(middle_mouse_modifier_label(config.modifier))
                    .dropdown_caret(true)
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        choices
                            .into_iter()
                            .fold(menu.min_w(px(204.0)), |menu, choice| {
                                let owner = owner_mod.clone();
                                menu.item(
                                    PopupMenuItem::new(middle_mouse_modifier_label(choice))
                                        .checked(choice == config.modifier)
                                        .on_click(move |_, _, cx| {
                                            let owner = owner.clone();
                                            cx.defer(move |cx| {
                                                let _ = owner.update(cx, |app, cx| {
                                                    app.update_clipboard_settings_and_sync(
                                                        true,
                                                        false,
                                                        |s| s.middle_mouse.modifier = choice,
                                                        cx,
                                                    );
                                                });
                                            });
                                        }),
                                )
                            })
                    }),
            )
            .child(
                Button::new("clipboard-middle-mouse-ms-minus")
                    .xsmall()
                    .outline()
                    .icon(gpui_kit::component::IconName::Minus)
                    .disabled(
                        !config.enabled
                            || config.hold_threshold_ms <= ClipboardMiddleMouseConfig::MIN_HOLD_MS,
                    )
                    .on_click(move |_, _, cx| {
                        let owner = owner_minus.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.update_clipboard_settings_and_sync(
                                    true,
                                    false,
                                    |s| {
                                        s.middle_mouse.hold_threshold_ms =
                                            s.middle_mouse.hold_threshold_ms.saturating_sub(50);
                                    },
                                    cx,
                                );
                            });
                        });
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(UI_MONO_FONT_FAMILY)
                    .text_color(self.theme.text_secondary)
                    .child(format!("{} ms", config.hold_threshold_ms)),
            )
            .child(
                Button::new("clipboard-middle-mouse-ms-plus")
                    .xsmall()
                    .outline()
                    .icon(MaterialIcon::Add)
                    .disabled(
                        !config.enabled
                            || config.hold_threshold_ms >= ClipboardMiddleMouseConfig::MAX_HOLD_MS,
                    )
                    .on_click(move |_, _, cx| {
                        let owner = owner_plus.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.update_clipboard_settings_and_sync(
                                    true,
                                    false,
                                    |s| {
                                        s.middle_mouse.hold_threshold_ms =
                                            s.middle_mouse.hold_threshold_ms.saturating_add(50);
                                    },
                                    cx,
                                );
                            });
                        });
                    }),
            )
            .child(
                Switch::new("clipboard-middle-mouse-enabled")
                    .checked(config.enabled)
                    .on_change(move |checked, _, cx| {
                        let checked = *checked;
                        let owner = owner_toggle.clone();
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |app, cx| {
                                app.update_clipboard_settings_and_sync(
                                    true,
                                    false,
                                    |s| s.middle_mouse.enabled = checked,
                                    cx,
                                );
                            });
                        });
                    }),
            )
            .into_any_element()
    }

    pub(super) fn render_app_rules_section(
        &mut self,
        rules: &[ClipboardAppRule],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let process_input = window
            .use_keyed_state("clipboard-app-rule-process-input", cx, |window, cx| {
                InputState::new(window, cx).placeholder("应用进程名，例如 wechat.exe")
            })
            .clone();
        let add_input = process_input.clone();
        let draft_cap = self.clipboard_group2.draft_app_capture;
        let draft_hk = self.clipboard_group2.draft_app_hotkeys;
        let draft_edge = self.clipboard_group2.draft_app_edge_hide;
        let draft_img_path = self.clipboard_group2.draft_app_image_path;

        let mut container = div().w_full().flex().flex_col().gap_2().child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(div().w(px(180.0)).child(Input::new(&process_input).small()))
                .child(
                    Switch::new("clipboard-app-draft-capture")
                        .label("禁监听")
                        .checked(draft_cap)
                        .on_change(cx.listener(|this, checked, _, cx| {
                            this.clipboard_group2.draft_app_capture = *checked;
                            cx.notify();
                        })),
                )
                .child(
                    Switch::new("clipboard-app-draft-hotkeys")
                        .label("禁热键")
                        .checked(draft_hk)
                        .on_change(cx.listener(|this, checked, _, cx| {
                            this.clipboard_group2.draft_app_hotkeys = *checked;
                            cx.notify();
                        })),
                )
                .child(
                    Switch::new("clipboard-app-draft-edge")
                        .label("禁失焦隐藏")
                        .checked(draft_edge)
                        .on_change(cx.listener(|this, checked, _, cx| {
                            this.clipboard_group2.draft_app_edge_hide = *checked;
                            cx.notify();
                        })),
                )
                .child(
                    Switch::new("clipboard-app-draft-image-path")
                        .label("贴图转路径")
                        .checked(draft_img_path)
                        .on_change(cx.listener(|this, checked, _, cx| {
                            this.clipboard_group2.draft_app_image_path = *checked;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("clipboard-app-rule-add")
                        .small()
                        .primary()
                        .label("添加规则")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let process = add_input.read(cx).value().trim().to_owned();
                            if process.is_empty() {
                                return;
                            }
                            let rule = ClipboardAppRule {
                                process,
                                disable_capture: this.clipboard_group2.draft_app_capture,
                                disable_hotkeys: this.clipboard_group2.draft_app_hotkeys,
                                disable_edge_hide: this.clipboard_group2.draft_app_edge_hide,
                                image_paste_as_path: this.clipboard_group2.draft_app_image_path,
                            };
                            if !rule.disable_capture
                                && !rule.disable_hotkeys
                                && !rule.disable_edge_hide
                                && !rule.image_paste_as_path
                            {
                                return;
                            }
                            add_input.update(cx, |state, cx| state.set_value("", window, cx));
                            this.defer_clipboard_update(
                                true,
                                false,
                                move |s| s.app_rules.push(rule),
                                cx,
                            );
                            cx.notify();
                        })),
                ),
        );

        if rules.is_empty() {
            container = container.child(
                div()
                    .text_xs()
                    .text_color(theme.text_muted)
                    .child("尚未配置按应用细粒度规则；可为指定应用独立关闭剪贴板监听、全局热键、失焦自动隐藏，或固定将图片粘贴为本地路径。"),
            );
        } else {
            for (idx, rule) in rules.iter().enumerate() {
                let proc_cap = rule.process.clone();
                let proc_hk = rule.process.clone();
                let proc_edge = rule.process.clone();
                let proc_img = rule.process.clone();
                let proc_del = rule.process.clone();
                let owner_cap = self.clipboard.clone();
                let owner_hk = self.clipboard.clone();
                let owner_edge = self.clipboard.clone();
                let owner_img = self.clipboard.clone();
                let owner_del = self.clipboard.clone();
                container = container.child(
                    div()
                        .id(gpui_kit::SharedString::from(format!(
                            "clipboard-app-rule-{idx}"
                        )))
                        .px_2p5()
                        .py_1p5()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border_subtle)
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_family(UI_MONO_FONT_FAMILY)
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .child(rule.process.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    Switch::new(gpui_kit::SharedString::from(format!(
                                        "clipboard-app-cap-{idx}"
                                    )))
                                    .label("禁监听")
                                    .checked(rule.disable_capture)
                                    .on_change(
                                        move |checked, _, cx| {
                                            let checked = *checked;
                                            let owner = owner_cap.clone();
                                            let proc_name = proc_cap.clone();
                                            cx.defer(move |cx| {
                                                let _ = owner.update(cx, |app, cx| {
                                                    app.update_clipboard_settings_and_sync(
                                                        true,
                                                        false,
                                                        |s| {
                                                            if let Some(r) = s
                                                                .app_rules
                                                                .iter_mut()
                                                                .find(|r| r.process == proc_name)
                                                            {
                                                                r.disable_capture = checked;
                                                            }
                                                        },
                                                        cx,
                                                    );
                                                });
                                            });
                                        },
                                    ),
                                )
                                .child(
                                    Switch::new(gpui_kit::SharedString::from(format!(
                                        "clipboard-app-hk-{idx}"
                                    )))
                                    .label("禁热键")
                                    .checked(rule.disable_hotkeys)
                                    .on_change(
                                        move |checked, _, cx| {
                                            let checked = *checked;
                                            let owner = owner_hk.clone();
                                            let proc_name = proc_hk.clone();
                                            cx.defer(move |cx| {
                                                let _ = owner.update(cx, |app, cx| {
                                                    app.update_clipboard_settings_and_sync(
                                                        true,
                                                        false,
                                                        |s| {
                                                            if let Some(r) = s
                                                                .app_rules
                                                                .iter_mut()
                                                                .find(|r| r.process == proc_name)
                                                            {
                                                                r.disable_hotkeys = checked;
                                                            }
                                                        },
                                                        cx,
                                                    );
                                                });
                                            });
                                        },
                                    ),
                                )
                                .child(
                                    Switch::new(gpui_kit::SharedString::from(format!(
                                        "clipboard-app-edge-{idx}"
                                    )))
                                    .label("禁失焦隐藏")
                                    .checked(rule.disable_edge_hide)
                                    .on_change(
                                        move |checked, _, cx| {
                                            let checked = *checked;
                                            let owner = owner_edge.clone();
                                            let proc_name = proc_edge.clone();
                                            cx.defer(move |cx| {
                                                let _ = owner.update(cx, |app, cx| {
                                                    app.update_clipboard_settings_and_sync(
                                                        true,
                                                        false,
                                                        |s| {
                                                            if let Some(r) = s
                                                                .app_rules
                                                                .iter_mut()
                                                                .find(|r| r.process == proc_name)
                                                            {
                                                                r.disable_edge_hide = checked;
                                                            }
                                                        },
                                                        cx,
                                                    );
                                                });
                                            });
                                        },
                                    ),
                                )
                                .child(
                                    Switch::new(gpui_kit::SharedString::from(format!(
                                        "clipboard-app-img-path-{idx}"
                                    )))
                                    .label("贴图转路径")
                                    .checked(rule.image_paste_as_path)
                                    .on_change(
                                        move |checked, _, cx| {
                                            let checked = *checked;
                                            let owner = owner_img.clone();
                                            let proc_name = proc_img.clone();
                                            cx.defer(move |cx| {
                                                let _ = owner.update(cx, |app, cx| {
                                                    app.update_clipboard_settings_and_sync(
                                                        true,
                                                        false,
                                                        |s| {
                                                            if let Some(r) = s
                                                                .app_rules
                                                                .iter_mut()
                                                                .find(|r| r.process == proc_name)
                                                            {
                                                                r.image_paste_as_path = checked;
                                                            }
                                                        },
                                                        cx,
                                                    );
                                                });
                                            });
                                        },
                                    ),
                                )
                                .child(
                                    Button::new(gpui_kit::SharedString::from(format!(
                                        "clipboard-app-del-{idx}"
                                    )))
                                    .xsmall()
                                    .ghost()
                                    .danger()
                                    .icon(MaterialIcon::Delete)
                                    .accessibility_label("删除应用规则")
                                    .on_click(
                                        move |_, _, cx| {
                                            let owner = owner_del.clone();
                                            let proc_name = proc_del.clone();
                                            cx.defer(move |cx| {
                                                let _ = owner.update(cx, |app, cx| {
                                                    app.update_clipboard_settings_and_sync(
                                                        true,
                                                        false,
                                                        |s| {
                                                            s.app_rules
                                                                .retain(|r| r.process != proc_name)
                                                        },
                                                        cx,
                                                    );
                                                });
                                            });
                                        },
                                    ),
                                ),
                        ),
                );
            }
        }
        container.into_any_element()
    }

    fn run_cleanup_rule_preview(&mut self, rule: ClipboardCleanupRule, cx: &mut Context<Self>) {
        let Some(worker) = self
            .clipboard
            .upgrade()
            .map(|app| app.read(cx).clipboard_worker_handle())
        else {
            return;
        };
        let spec = crate::clipboard::quick_paste::cleanup_rule_to_spec(&rule);
        let now = nxtools_ipc::unix_time_ms();
        self.clipboard_group2.cleanup_busy = true;
        self.clipboard_group2.cleanup_preview = None;
        self.clipboard_group2.feedback = None;
        cx.notify();
        cx.spawn(async move |owner, cx| {
            let result = worker.preview_cleanup_rule_async(spec, now).await;
            let _ = owner.update(cx, |main, cx| {
                main.clipboard_group2.cleanup_busy = false;
                match result {
                    Ok(report) => {
                        main.clipboard_group2.cleanup_preview = Some((rule, report));
                    }
                    Err(err) => {
                        main.clipboard_group2.feedback = Some(format!("预览失败：{err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_cleanup_rule_preview(&mut self, cx: &mut Context<Self>) {
        let Some((rule, report)) = self.clipboard_group2.cleanup_preview.take() else {
            return;
        };
        let Some(worker) = self
            .clipboard
            .upgrade()
            .map(|app| app.read(cx).clipboard_worker_handle())
        else {
            return;
        };
        let spec = crate::clipboard::quick_paste::cleanup_rule_to_spec(&rule);
        let now = nxtools_ipc::unix_time_ms();
        self.clipboard_group2.cleanup_busy = true;
        cx.notify();
        cx.spawn(async move |owner, cx| {
            let result = worker
                .apply_cleanup_rule_async(spec, report.eligible_ids, now)
                .await;
            let _ = owner.update(cx, |main, cx| {
                main.clipboard_group2.cleanup_busy = false;
                match result {
                    Ok(done) => {
                        if !done.deleted_ids.is_empty() {
                            let clipboard = main.clipboard.clone();
                            let deleted_ids = done.deleted_ids;
                            cx.defer(move |cx| {
                                let _ = clipboard.update(cx, |app, cx| {
                                    app.prune_deleted_items(&deleted_ids, cx);
                                });
                            });
                        }
                        main.clipboard_group2.feedback = Some(format!(
                            "规则「{}」已清理 {} 条记录{}",
                            rule.name,
                            done.soft_deleted,
                            if done.skipped_changed > 0 {
                                format!("（跳过 {} 条已变更项）", done.skipped_changed)
                            } else {
                                String::new()
                            }
                        ));
                        main.request_clipboard_overview(cx);
                    }
                    Err(err) => {
                        main.clipboard_group2.feedback = Some(format!("执行清理失败：{err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_invalid_files_preview(&mut self, cx: &mut Context<Self>) {
        let Some(worker) = self
            .clipboard
            .upgrade()
            .map(|app| app.read(cx).clipboard_worker_handle())
        else {
            return;
        };
        self.clipboard_group2.invalid_busy = true;
        self.clipboard_group2.invalid_preview = None;
        self.clipboard_group2.feedback = None;
        cx.notify();
        cx.spawn(async move |owner, cx| {
            let result = worker.preview_invalid_file_items_async(true, true).await;
            let _ = owner.update(cx, |main, cx| {
                main.clipboard_group2.invalid_busy = false;
                match result {
                    Ok(report) => {
                        main.clipboard_group2.invalid_preview = Some(report);
                    }
                    Err(err) => {
                        main.clipboard_group2.feedback = Some(format!("扫描失效文件失败：{err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_invalid_files_cleanup(&mut self, cx: &mut Context<Self>) {
        let Some(report) = self.clipboard_group2.invalid_preview.take() else {
            return;
        };
        let Some(worker) = self
            .clipboard
            .upgrade()
            .map(|app| app.read(cx).clipboard_worker_handle())
        else {
            return;
        };
        let now = nxtools_ipc::unix_time_ms();
        self.clipboard_group2.invalid_busy = true;
        cx.notify();
        cx.spawn(async move |owner, cx| {
            let result = worker
                .cleanup_invalid_file_items_async(report.invalid_ids, true, true, now)
                .await;
            let _ = owner.update(cx, |main, cx| {
                main.clipboard_group2.invalid_busy = false;
                match result {
                    Ok(done) => {
                        if !done.deleted_ids.is_empty() {
                            let clipboard = main.clipboard.clone();
                            let deleted_ids = done.deleted_ids;
                            cx.defer(move |cx| {
                                let _ = clipboard.update(cx, |app, cx| {
                                    app.prune_deleted_items(&deleted_ids, cx);
                                });
                            });
                        }
                        main.clipboard_group2.feedback =
                            Some(format!("已清理 {} 条失效文件项", done.soft_deleted));
                        main.request_clipboard_overview(cx);
                    }
                    Err(err) => {
                        main.clipboard_group2.feedback = Some(format!("清理失效文件失败：{err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_cleanup_rules_section(
        &mut self,
        rules: &[ClipboardCleanupRule],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let name_input = window
            .use_keyed_state("clipboard-cleanup-rule-name", cx, |window, cx| {
                InputState::new(window, cx).placeholder("规则名称，例如 清理 14 天前日志")
            })
            .clone();
        let value_input = window
            .use_keyed_state("clipboard-cleanup-rule-value", cx, |window, cx| {
                InputState::new(window, cx).placeholder("条件值（天数 / 正则 / 进程名 / 标签名）")
            })
            .clone();

        let draft_field = self.clipboard_group2.draft_field;
        let draft_op = self.clipboard_group2.draft_op;
        let draft_unit = self.clipboard_group2.draft_unit;
        let cleanup_busy = self.clipboard_group2.cleanup_busy;
        let invalid_busy = self.clipboard_group2.invalid_busy;

        let mut body = div().w_full().flex().flex_col().gap_3().child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    Button::new("clipboard-cleanup-add-presets")
                        .small()
                        .outline()
                        .label("添加常用模板")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.defer_clipboard_update(
                                false,
                                false,
                                |s| {
                                    for preset in ClipboardCleanupRule::presets() {
                                        if !s.cleanup_rules.iter().any(|r| r.id == preset.id) {
                                            s.cleanup_rules.push(preset);
                                        }
                                    }
                                },
                                cx,
                            );
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("clipboard-cleanup-scan-invalid-files")
                        .small()
                        .outline()
                        .disabled(invalid_busy)
                        .label(if invalid_busy {
                            "正在扫描失效文件…"
                        } else {
                            "扫描失效文件项"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.run_invalid_files_preview(cx);
                        })),
                ),
        );

        if let Some(feedback) = &self.clipboard_group2.feedback {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(theme.accent)
                    .child(feedback.clone()),
            );
        }

        if let Some(inv) = &self.clipboard_group2.invalid_preview {
            let count = inv.invalid_ids.len();
            body = body.child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_xs().child(format!(
                        "失效文件扫描结果：共 {} 条文件记录，{} 条已失效可清理，{} 条置顶/收藏受保护。",
                        inv.total_file_items, count, inv.protected_count
                    )))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(count > 0, |row| {
                                row.child(
                                    Button::new("clipboard-cleanup-apply-invalid")
                                        .small()
                                        .danger()
                                        .label(format!("确认清理 {count} 条"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.apply_invalid_files_cleanup(cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new("clipboard-cleanup-dismiss-invalid")
                                    .small()
                                    .outline()
                                    .label("关闭")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clipboard_group2.invalid_preview = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }

        if let Some((rule, report)) = &self.clipboard_group2.cleanup_preview {
            let eligible = report.eligible_ids.len();
            body = body.child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.accent)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_xs().child(format!(
                        "预览「{}」：命中 {} 条，将清理 {} 条（受保护：置顶 {} / 收藏 {} / 标签 {} / 备注 {}）。",
                        rule.name,
                        report.total_matched,
                        eligible,
                        report.protected_pinned,
                        report.protected_favorites,
                        report.protected_tagged,
                        report.protected_noted
                    )))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(eligible > 0, |row| {
                                row.child(
                                    Button::new("clipboard-cleanup-apply-rule")
                                        .small()
                                        .danger()
                                        .label(format!("确认清理 {eligible} 条"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.apply_cleanup_rule_preview(cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new("clipboard-cleanup-dismiss-rule")
                                    .small()
                                    .outline()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.clipboard_group2.cleanup_preview = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }

        for (idx, rule) in rules.iter().enumerate() {
            let conds_text = rule
                .conditions
                .iter()
                .map(condition_summary)
                .collect::<Vec<_>>()
                .join(if rule.match_all { " 且 " } else { " 或 " });
            let rule_for_preview = rule.clone();
            let rule_id_menu = rule.id.clone();
            let rule_id_del = rule.id.clone();
            let owner_menu = self.clipboard.clone();
            let owner_del = self.clipboard.clone();
            body = body.child(
                div()
                    .id(gpui_kit::SharedString::from(format!(
                        "clipboard-cleanup-rule-{idx}"
                    )))
                    .px_2p5()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                    .child(rule.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.text_muted)
                                    .child(conds_text),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Switch::new(gpui_kit::SharedString::from(format!(
                                    "clipboard-cleanup-pin-menu-{idx}"
                                )))
                                .label("固定菜单")
                                .checked(rule.show_in_menu)
                                .on_change(
                                    move |checked, _, cx| {
                                        let checked = *checked;
                                        let owner = owner_menu.clone();
                                        let id = rule_id_menu.clone();
                                        cx.defer(move |cx| {
                                            let _ = owner.update(cx, |app, cx| {
                                                app.update_clipboard_settings_and_sync(
                                                    false,
                                                    false,
                                                    |s| {
                                                        if let Some(r) = s
                                                            .cleanup_rules
                                                            .iter_mut()
                                                            .find(|r| r.id == id)
                                                        {
                                                            r.show_in_menu = checked;
                                                        }
                                                    },
                                                    cx,
                                                );
                                            });
                                        });
                                    },
                                ),
                            )
                            .child(
                                Button::new(gpui_kit::SharedString::from(format!(
                                    "clipboard-cleanup-preview-{idx}"
                                )))
                                .small()
                                .outline()
                                .disabled(cleanup_busy)
                                .label("预览命中")
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.run_cleanup_rule_preview(rule_for_preview.clone(), cx);
                                    },
                                )),
                            )
                            .child(
                                Button::new(gpui_kit::SharedString::from(format!(
                                    "clipboard-cleanup-del-{idx}"
                                )))
                                .xsmall()
                                .ghost()
                                .danger()
                                .icon(MaterialIcon::Delete)
                                .accessibility_label("删除清理规则")
                                .on_click(move |_, _, cx| {
                                    let owner = owner_del.clone();
                                    let id = rule_id_del.clone();
                                    cx.defer(move |cx| {
                                        let _ = owner.update(cx, |app, cx| {
                                            app.update_clipboard_settings_and_sync(
                                                false,
                                                false,
                                                |s| s.cleanup_rules.retain(|r| r.id != id),
                                                cx,
                                            );
                                        });
                                    });
                                }),
                            ),
                    ),
            );
        }

        // Compact builder for adding a custom cleanup rule.
        let main_field = cx.entity().downgrade();
        let main_op = cx.entity().downgrade();
        let main_unit = cx.entity().downgrade();
        let save_name_input = name_input.clone();
        let save_value_input = value_input.clone();

        body = body.child(
            div()
                .p_2p5()
                .rounded_md()
                .border_1()
                .border_color(theme.border_subtle)
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .child("新建自定义清理规则"),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(180.0)).child(Input::new(&name_input).small()))
                        .child(
                            Button::new("clipboard-cleanup-draft-field")
                                .small()
                                .outline()
                                .label(draft_field.label())
                                .dropdown_caret(true)
                                .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                                    CleanupField::ALL.into_iter().fold(
                                        menu.min_w(px(140.0)),
                                        |menu, field| {
                                            let main = main_field.clone();
                                            menu.item(
                                                PopupMenuItem::new(field.label())
                                                    .checked(field == draft_field)
                                                    .on_click(move |_, _, cx| {
                                                        let main = main.clone();
                                                        cx.defer(move |cx| {
                                                            let _ = main.update(cx, |m, cx| {
                                                                m.clipboard_group2.draft_field =
                                                                    field;
                                                                m.clipboard_group2.draft_op =
                                                                    field.supported_ops()[0];
                                                                cx.notify();
                                                            });
                                                        });
                                                    }),
                                            )
                                        },
                                    )
                                }),
                        )
                        .child(
                            Button::new("clipboard-cleanup-draft-op")
                                .small()
                                .outline()
                                .label(draft_op.label())
                                .dropdown_caret(true)
                                .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                                    draft_field.supported_ops().iter().copied().fold(
                                        menu.min_w(px(140.0)),
                                        |menu, op| {
                                            let main = main_op.clone();
                                            menu.item(
                                                PopupMenuItem::new(op.label())
                                                    .checked(op == draft_op)
                                                    .on_click(move |_, _, cx| {
                                                        let main = main.clone();
                                                        cx.defer(move |cx| {
                                                            let _ = main.update(cx, |m, cx| {
                                                                m.clipboard_group2.draft_op = op;
                                                                cx.notify();
                                                            });
                                                        });
                                                    }),
                                            )
                                        },
                                    )
                                }),
                        )
                        .child(div().w(px(160.0)).child(Input::new(&value_input).small()))
                        .when(draft_field == CleanupField::Time, |row| {
                            row.child(
                                Button::new("clipboard-cleanup-draft-unit")
                                    .small()
                                    .outline()
                                    .label(draft_unit.label())
                                    .dropdown_caret(true)
                                    .dropdown_menu_with_anchor(
                                        Anchor::TopLeft,
                                        move |menu, _, _| {
                                            CleanupTimeUnit::ALL.into_iter().fold(
                                                menu.min_w(px(110.0)),
                                                |menu, unit| {
                                                    let main = main_unit.clone();
                                                    menu.item(
                                                        PopupMenuItem::new(unit.label())
                                                            .checked(unit == draft_unit)
                                                            .on_click(move |_, _, cx| {
                                                                let main = main.clone();
                                                                cx.defer(move |cx| {
                                                                    let _ =
                                                                        main.update(cx, |m, cx| {
                                                                            m.clipboard_group2
                                                                                .draft_unit = unit;
                                                                            cx.notify();
                                                                        });
                                                                });
                                                            }),
                                                    )
                                                },
                                            )
                                        },
                                    ),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_3()
                        .child(
                            Switch::new("clipboard-cleanup-keep-pinned")
                                .label("保护置顶")
                                .checked(self.clipboard_group2.draft_keep_pinned)
                                .on_change(cx.listener(|this, checked, _, cx| {
                                    this.clipboard_group2.draft_keep_pinned = *checked;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Switch::new("clipboard-cleanup-keep-fav")
                                .label("保护收藏")
                                .checked(self.clipboard_group2.draft_keep_favorites)
                                .on_change(cx.listener(|this, checked, _, cx| {
                                    this.clipboard_group2.draft_keep_favorites = *checked;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Switch::new("clipboard-cleanup-keep-tagged")
                                .label("保护已打标签")
                                .checked(self.clipboard_group2.draft_keep_tagged)
                                .on_change(cx.listener(|this, checked, _, cx| {
                                    this.clipboard_group2.draft_keep_tagged = *checked;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Switch::new("clipboard-cleanup-keep-noted")
                                .label("保护含备注")
                                .checked(self.clipboard_group2.draft_keep_noted)
                                .on_change(cx.listener(|this, checked, _, cx| {
                                    this.clipboard_group2.draft_keep_noted = *checked;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Switch::new("clipboard-cleanup-show-menu")
                                .label("固定到快捷菜单")
                                .checked(self.clipboard_group2.draft_show_in_menu)
                                .on_change(cx.listener(|this, checked, _, cx| {
                                    this.clipboard_group2.draft_show_in_menu = *checked;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("clipboard-cleanup-save-rule")
                                .small()
                                .primary()
                                .label("保存规则")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let name = save_name_input.read(cx).value().trim().to_owned();
                                    let value = save_value_input.read(cx).value().trim().to_owned();
                                    let rule = ClipboardCleanupRule {
                                        id: uuid::Uuid::new_v4().simple().to_string(),
                                        name,
                                        enabled: true,
                                        match_all: this.clipboard_group2.draft_match_all,
                                        conditions: vec![CleanupCondition {
                                            field: this.clipboard_group2.draft_field,
                                            op: this.clipboard_group2.draft_op,
                                            value,
                                            unit: (this.clipboard_group2.draft_field
                                                == CleanupField::Time)
                                                .then_some(this.clipboard_group2.draft_unit),
                                        }],
                                        keep_pinned: this.clipboard_group2.draft_keep_pinned,
                                        keep_favorites: this.clipboard_group2.draft_keep_favorites,
                                        keep_tagged: this.clipboard_group2.draft_keep_tagged,
                                        keep_noted: this.clipboard_group2.draft_keep_noted,
                                        show_in_menu: this.clipboard_group2.draft_show_in_menu,
                                    };
                                    if !rule.is_valid() {
                                        this.clipboard_group2.feedback = Some(
                                            "规则名称或条件值无效（类型请填 text/image/files，时间/次数请填数字）。"
                                                .into(),
                                        );
                                        cx.notify();
                                        return;
                                    }
                                    save_name_input
                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                    save_value_input
                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                    this.clipboard_group2.feedback = Some("已保存清理规则，可点击「预览命中」安全试跑。".into());
                                    this.defer_clipboard_update(
                                        false,
                                        false,
                                        move |s| s.cleanup_rules.push(rule),
                                        cx,
                                    );
                                    cx.notify();
                                })),
                        ),
                ),
        );

        body.into_any_element()
    }
}
