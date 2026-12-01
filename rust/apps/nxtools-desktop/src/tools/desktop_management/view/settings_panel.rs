//! In-panel per-basket settings surface using official GPUI Kit controls.
use super::super::application::PreferencePatch;
use super::*;
use gpui_kit::AnyElement;
use gpui_kit::component::{button::ToggleGroup, switch::Switch};
use nxtools_core::{DesktopBasket, DesktopBasketLayout, DesktopTileSize};

impl DrawerView {
    fn commit_preferences(
        &self,
        build: impl FnOnce(&DesktopBasket) -> PreferencePatch + 'static,
        cx: &mut Context<Self>,
    ) {
        let basket = self.basket;
        self.defer_owner(cx, move |app, cx| {
            let Some(current) = app.settings().baskets.iter().find(|item| item.id == basket) else {
                return;
            };
            let patch = build(current);
            app.edit(Edit::Preferences { basket, patch }, Uuid::new_v4(), cx);
        });
    }

    pub(super) fn render_settings_panel(
        &self,
        basket: &DesktopBasket,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current_layout = basket.layout;
        let tile_sizes = [
            ("desktop-drawer-tile-small", "小", DesktopTileSize::Small),
            ("desktop-drawer-tile-medium", "中", DesktopTileSize::Medium),
            ("desktop-drawer-tile-large", "大", DesktopTileSize::Large),
        ];
        let tile_selector = ToggleGroup::new("desktop-drawer-pref-tile-size")
            .segmented()
            .single()
            .outline()
            .with_size(ControlSize::Small)
            .disabled(busy)
            .children(tile_sizes.map(|(id, label, size)| {
                Toggle::new(id)
                    .label(label)
                    .checked(size == current_layout.tile_size)
            }))
            .on_click(cx.listener(move |view, next, _, cx| {
                if let Some((_, _, selected)) =
                    tile_sizes.iter().zip(next).find_map(|(item, &checked)| {
                        (checked && item.2 != current_layout.tile_size).then_some(*item)
                    })
                {
                    view.commit_preferences(
                        move |basket| PreferencePatch {
                            layout: Some(DesktopBasketLayout {
                                tile_size: selected,
                                ..basket.layout
                            }),
                            ..Default::default()
                        },
                        cx,
                    );
                }
            }));

        let current_edge = basket.edge;
        let edges = [
            ("desktop-drawer-edge-left", "左", DesktopEdge::Left),
            ("desktop-drawer-edge-right", "右", DesktopEdge::Right),
            ("desktop-drawer-edge-top", "顶", DesktopEdge::Top),
            ("desktop-drawer-edge-bottom", "底", DesktopEdge::Bottom),
        ];
        let edge_selector = ToggleGroup::new("desktop-drawer-pref-edge")
            .segmented()
            .single()
            .outline()
            .with_size(ControlSize::Small)
            .disabled(busy)
            .children(edges.map(|(id, label, edge)| {
                Toggle::new(id).label(label).checked(edge == current_edge)
            }))
            .on_click(cx.listener(move |view, next, _, cx| {
                if let Some((_, _, selected)) =
                    edges.iter().zip(next).find_map(|(item, &checked)| {
                        (checked && item.2 != current_edge).then_some(*item)
                    })
                {
                    view.commit_preferences(
                        move |_| PreferencePatch {
                            edge: Some(selected),
                            ..Default::default()
                        },
                        cx,
                    );
                }
            }));

        let current_opacity = basket.panel_opacity;
        let opacities: [(&str, &str, u8); 4] = [
            ("desktop-drawer-opacity-75", "75%", 75),
            ("desktop-drawer-opacity-88", "88%", 88),
            ("desktop-drawer-opacity-94", "94%", 94),
            ("desktop-drawer-opacity-100", "实色", 100),
        ];
        let active_opacity = opacities
            .iter()
            .min_by_key(|(_, _, val)| current_opacity.abs_diff(*val))
            .map_or(94, |(_, _, val)| *val);
        let opacity_selector = ToggleGroup::new("desktop-drawer-pref-opacity")
            .segmented()
            .single()
            .outline()
            .with_size(ControlSize::Small)
            .disabled(busy)
            .children(opacities.map(|(id, label, val)| {
                Toggle::new(id).label(label).checked(val == active_opacity)
            }))
            .on_click(cx.listener(move |view, next, _, cx| {
                if let Some((_, _, selected)) =
                    opacities.iter().zip(next).find_map(|(item, &checked)| {
                        (checked && item.2 != current_opacity).then_some(*item)
                    })
                {
                    view.commit_preferences(
                        move |_| PreferencePatch {
                            panel_opacity: Some(selected),
                            ..Default::default()
                        },
                        cx,
                    );
                }
            }));

        let auto_grid_switch = Switch::new("desktop-drawer-pref-auto-grid")
            .with_size(ControlSize::Small)
            .accessibility_label("自动适配行列")
            .checked(current_layout.auto_grid)
            .disabled(busy)
            .on_change(cx.listener(move |view, requested: &bool, _, cx| {
                let requested = *requested;
                view.commit_preferences(
                    move |basket| PreferencePatch {
                        layout: Some(DesktopBasketLayout {
                            auto_grid: requested,
                            ..basket.layout
                        }),
                        ..Default::default()
                    },
                    cx,
                );
            }));

        let outside_switch = Switch::new("desktop-drawer-pref-auto-outside")
            .with_size(ControlSize::Small)
            .accessibility_label("点击外部自动收回")
            .checked(basket.auto_collapse_on_outside_click)
            .disabled(busy)
            .on_change(cx.listener(|view, requested: &bool, _, cx| {
                let requested = *requested;
                view.commit_preferences(
                    move |_| PreferencePatch {
                        auto_collapse_on_outside_click: Some(requested),
                        ..Default::default()
                    },
                    cx,
                );
            }));

        let open_switch = Switch::new("desktop-drawer-pref-auto-open")
            .with_size(ControlSize::Small)
            .accessibility_label("双击打开后自动收回")
            .checked(basket.auto_collapse_on_open)
            .disabled(busy)
            .on_change(cx.listener(|view, requested: &bool, _, cx| {
                let requested = *requested;
                view.commit_preferences(
                    move |_| PreferencePatch {
                        auto_collapse_on_open: Some(requested),
                        ..Default::default()
                    },
                    cx,
                );
            }));

        let panel_w = basket.panel_width.round().clamp(280.0, 2560.0);
        let panel_h = basket.panel_height.round().clamp(240.0, 1600.0);
        let width_control = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                Button::new("desktop-drawer-pref-width-dec")
                    .label("-")
                    .accessibility_label("减小面板宽度")
                    .outline()
                    .with_size(ControlSize::Small)
                    .disabled(busy || panel_w <= 280.0)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.commit_preferences(
                            |basket| {
                                let w = (basket.panel_width.round() - 40.0).clamp(280.0, 2560.0);
                                let h = basket.panel_height.round().clamp(240.0, 1600.0);
                                PreferencePatch {
                                    panel_size: Some((w, h)),
                                    ..Default::default()
                                }
                            },
                            cx,
                        );
                    })),
            )
            .child(
                Label::new(format!("{} px", panel_w as u32))
                    .text_xs()
                    .min_w(px(50.0))
                    .text_center(),
            )
            .child(
                Button::new("desktop-drawer-pref-width-inc")
                    .label("+")
                    .accessibility_label("增大面板宽度")
                    .outline()
                    .with_size(ControlSize::Small)
                    .disabled(busy || panel_w >= 2560.0)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.commit_preferences(
                            |basket| {
                                let w = (basket.panel_width.round() + 40.0).clamp(280.0, 2560.0);
                                let h = basket.panel_height.round().clamp(240.0, 1600.0);
                                PreferencePatch {
                                    panel_size: Some((w, h)),
                                    ..Default::default()
                                }
                            },
                            cx,
                        );
                    })),
            );
        let height_control = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                Button::new("desktop-drawer-pref-height-dec")
                    .label("-")
                    .accessibility_label("减小面板高度")
                    .outline()
                    .with_size(ControlSize::Small)
                    .disabled(busy || panel_h <= 240.0)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.commit_preferences(
                            |basket| {
                                let w = basket.panel_width.round().clamp(280.0, 2560.0);
                                let h = (basket.panel_height.round() - 40.0).clamp(240.0, 1600.0);
                                PreferencePatch {
                                    panel_size: Some((w, h)),
                                    ..Default::default()
                                }
                            },
                            cx,
                        );
                    })),
            )
            .child(
                Label::new(format!("{} px", panel_h as u32))
                    .text_xs()
                    .min_w(px(50.0))
                    .text_center(),
            )
            .child(
                Button::new("desktop-drawer-pref-height-inc")
                    .label("+")
                    .accessibility_label("增大面板高度")
                    .outline()
                    .with_size(ControlSize::Small)
                    .disabled(busy || panel_h >= 1600.0)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.commit_preferences(
                            |basket| {
                                let w = basket.panel_width.round().clamp(280.0, 2560.0);
                                let h = (basket.panel_height.round() + 40.0).clamp(240.0, 1600.0);
                                PreferencePatch {
                                    panel_size: Some((w, h)),
                                    ..Default::default()
                                }
                            },
                            cx,
                        );
                    })),
            );

        let mut list = div()
            .id("desktop-drawer-settings-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .pr_1()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(setting_row(
                "占位大小",
                tile_selector.into_any_element(),
                cx,
            ))
            .child(setting_row(
                "面板宽度",
                width_control.into_any_element(),
                cx,
            ))
            .child(setting_row(
                "面板高度",
                height_control.into_any_element(),
                cx,
            ))
            .child(setting_row(
                "自动适配行列",
                auto_grid_switch.into_any_element(),
                cx,
            ));

        if !current_layout.auto_grid {
            let cols = current_layout.columns;
            let rows = current_layout.rows;
            let cols_control = div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    Button::new("desktop-drawer-pref-cols-dec")
                        .label("-")
                        .accessibility_label("减少每页列数")
                        .outline()
                        .with_size(ControlSize::Small)
                        .disabled(busy || cols <= 1)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.commit_preferences(
                                |basket| PreferencePatch {
                                    layout: Some(DesktopBasketLayout {
                                        columns: basket.layout.columns.saturating_sub(1).max(1),
                                        ..basket.layout
                                    }),
                                    ..Default::default()
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    Label::new(format!("{cols} 列"))
                        .text_xs()
                        .min_w(px(34.0))
                        .text_center(),
                )
                .child(
                    Button::new("desktop-drawer-pref-cols-inc")
                        .label("+")
                        .accessibility_label("增加每页列数")
                        .outline()
                        .with_size(ControlSize::Small)
                        .disabled(busy || cols >= 8)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.commit_preferences(
                                |basket| PreferencePatch {
                                    layout: Some(DesktopBasketLayout {
                                        columns: (basket.layout.columns + 1).min(8),
                                        ..basket.layout
                                    }),
                                    ..Default::default()
                                },
                                cx,
                            );
                        })),
                );
            let rows_control = div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    Button::new("desktop-drawer-pref-rows-dec")
                        .label("-")
                        .accessibility_label("减少每页行数")
                        .outline()
                        .with_size(ControlSize::Small)
                        .disabled(busy || rows <= 1)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.commit_preferences(
                                |basket| PreferencePatch {
                                    layout: Some(DesktopBasketLayout {
                                        rows: basket.layout.rows.saturating_sub(1).max(1),
                                        ..basket.layout
                                    }),
                                    ..Default::default()
                                },
                                cx,
                            );
                        })),
                )
                .child(
                    Label::new(format!("{rows} 行"))
                        .text_xs()
                        .min_w(px(34.0))
                        .text_center(),
                )
                .child(
                    Button::new("desktop-drawer-pref-rows-inc")
                        .label("+")
                        .accessibility_label("增加每页行数")
                        .outline()
                        .with_size(ControlSize::Small)
                        .disabled(busy || rows >= 8)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.commit_preferences(
                                |basket| PreferencePatch {
                                    layout: Some(DesktopBasketLayout {
                                        rows: (basket.layout.rows + 1).min(8),
                                        ..basket.layout
                                    }),
                                    ..Default::default()
                                },
                                cx,
                            );
                        })),
                );
            list = list
                .child(setting_row("每页列数", cols_control.into_any_element(), cx))
                .child(setting_row("每页行数", rows_control.into_any_element(), cx));
        }

        list = list
            .child(setting_row(
                "停靠边缘",
                edge_selector.into_any_element(),
                cx,
            ))
            .child(setting_row(
                "背景不透明度",
                opacity_selector.into_any_element(),
                cx,
            ))
            .child(setting_row(
                "点击外部自动收回",
                outside_switch.into_any_element(),
                cx,
            ))
            .child(setting_row(
                "双击打开后自动收回",
                open_switch.into_any_element(),
                cx,
            ));
        let footer = div()
            .pt_2()
            .mt_1()
            .border_t_1()
            .border_color(cx.theme().border.opacity(0.45))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .flex_shrink_0()
            .child(
                Button::new("desktop-drawer-pref-reset-size")
                    .label("恢复默认大小")
                    .outline()
                    .with_size(ControlSize::Small)
                    .disabled(
                        busy || (basket.panel_width - 360.0).abs() < 1.0
                            && (basket.panel_height - 320.0).abs() < 1.0,
                    )
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.commit_preferences(
                            |_| PreferencePatch {
                                panel_size: Some((360.0, 320.0)),
                                ..Default::default()
                            },
                            cx,
                        );
                    })),
            )
            .child(
                Button::new("desktop-drawer-pref-done")
                    .label("完成")
                    .primary()
                    .with_size(ControlSize::Small)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.settings_open = false;
                        cx.notify();
                    })),
            );
        div()
            .id("desktop-drawer-settings-panel")
            .debug_selector(|| "desktop-drawer-settings-panel".into())
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(list)
            .child(footer)
            .into_any_element()
    }
}

fn setting_row(label: &'static str, control: AnyElement, cx: &App) -> gpui_kit::Div {
    div()
        .w_full()
        .min_h(px(26.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            Label::new(label)
                .text_xs()
                .text_color(cx.theme().foreground)
                .flex_shrink_0(),
        )
        .child(control)
}
