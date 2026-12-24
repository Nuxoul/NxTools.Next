use super::*;
use nxtools_core::{
    ClipboardItemDisplayPreset, ClipboardItemRegionVisibility, ClipboardListLayout,
    ClipboardUiPreferences,
};

fn visibility_label(vis: ClipboardItemRegionVisibility) -> &'static str {
    match vis {
        ClipboardItemRegionVisibility::Always => "常显",
        ClipboardItemRegionVisibility::Hover => "悬停显示",
        ClipboardItemRegionVisibility::Hidden => "隐藏",
    }
}

impl MainWindow {
    fn defer_ui_prefs_update(
        &self,
        mutate: impl FnOnce(&mut ClipboardUiPreferences) + 'static,
        cx: &mut Context<Self>,
    ) {
        let clipboard = self.clipboard.clone();
        cx.defer(move |cx| {
            let _ = clipboard.update(cx, |app, cx| {
                app.update_clipboard_ui_prefs(mutate, cx);
            });
        });
    }

    pub(super) fn render_card_preset_selector(
        &self,
        prefs: &ClipboardUiPreferences,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = prefs.item_display.preset();
        let label = current
            .map(ClipboardItemDisplayPreset::label)
            .unwrap_or("自定义");
        let clipboard = self.clipboard.clone();
        let _ = cx;
        Button::new("clipboard-card-display-preset")
            .outline()
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                ClipboardItemDisplayPreset::ALL.into_iter().fold(
                    menu.min_w(px(164.0)),
                    |menu, preset| {
                        let clipboard = clipboard.clone();
                        menu.item(
                            PopupMenuItem::new(preset.label())
                                .checked(current == Some(preset))
                                .on_click(move |_, _, cx| {
                                    let clipboard = clipboard.clone();
                                    cx.defer(move |cx| {
                                        let _ = clipboard.update(cx, |app, cx| {
                                            app.update_clipboard_ui_prefs(
                                                move |ui| ui.item_display.apply_preset(preset),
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

    pub(super) fn render_region_visibility_selector(
        &self,
        id: &'static str,
        current: ClipboardItemRegionVisibility,
        kind: u8,
    ) -> AnyElement {
        let clipboard = self.clipboard.clone();
        Button::new(id)
            .outline()
            .label(visibility_label(current))
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                ClipboardItemRegionVisibility::ALL.into_iter().fold(
                    menu.min_w(px(148.0)),
                    |menu, vis| {
                        let clipboard = clipboard.clone();
                        menu.item(
                            PopupMenuItem::new(visibility_label(vis))
                                .checked(vis == current)
                                .on_click(move |_, _, cx| {
                                    let clipboard = clipboard.clone();
                                    cx.defer(move |cx| {
                                        let _ = clipboard.update(cx, |app, cx| {
                                            app.update_clipboard_ui_prefs(
                                                move |ui| match kind {
                                                    0 => ui.item_display.info_visibility = vis,
                                                    1 => ui.item_display.toolbar_visibility = vis,
                                                    _ => ui.item_display.actions_visibility = vis,
                                                },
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

    pub(super) fn render_status_border_switches(
        &self,
        prefs: &ClipboardUiPreferences,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pinned_border = prefs.item_display.pinned_border;
        let pasted_border = prefs.item_display.pasted_border;
        let _ = cx;
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap_3()
            .child(
                Switch::new("clipboard-pinned-border")
                    .label("置顶边线")
                    .checked(pinned_border)
                    .on_change(cx.listener(|this, checked, _, cx| {
                        let checked = *checked;
                        this.defer_ui_prefs_update(
                            move |ui| ui.item_display.pinned_border = checked,
                            cx,
                        );
                    })),
            )
            .child(
                Switch::new("clipboard-pasted-border")
                    .label("已粘贴边线")
                    .checked(pasted_border)
                    .on_change(cx.listener(|this, checked, _, cx| {
                        let checked = *checked;
                        this.defer_ui_prefs_update(
                            move |ui| ui.item_display.pasted_border = checked,
                            cx,
                        );
                    })),
            )
            .into_any_element()
    }

    pub(super) fn render_list_layout_selector(&self, current: ClipboardListLayout) -> AnyElement {
        let clipboard = self.clipboard.clone();
        Button::new("clipboard-list-layout")
            .outline()
            .label(current.label())
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                ClipboardListLayout::ALL
                    .into_iter()
                    .fold(menu.min_w(px(164.0)), |menu, layout| {
                        let clipboard = clipboard.clone();
                        menu.item(
                            PopupMenuItem::new(layout.label())
                                .checked(layout == current)
                                .on_click(move |_, _, cx| {
                                    let clipboard = clipboard.clone();
                                    cx.defer(move |cx| {
                                        let _ = clipboard.update(cx, |app, cx| {
                                            app.update_clipboard_ui_prefs(
                                                move |ui| ui.list_layout = layout,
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

    pub(super) fn render_ui_pref_switch(
        &self,
        id: &'static str,
        checked: bool,
        kind: u8,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Switch::new(id)
            .checked(checked)
            .on_change(cx.listener(move |this, val, _, cx| {
                let enabled = *val;
                this.defer_ui_prefs_update(
                    move |ui| match kind {
                        0 => ui.heat_scrollbar_enabled = enabled,
                        1 => ui.smooth_scroll_enabled = enabled,
                        2 => ui.materials_tab_enabled = enabled,
                        _ => ui.horizontal_edge_auto_layout = enabled,
                    },
                    cx,
                );
            }))
            .into_any_element()
    }
}
