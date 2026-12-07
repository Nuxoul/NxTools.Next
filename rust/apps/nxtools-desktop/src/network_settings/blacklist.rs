use super::*;
use crate::ui::components::action::danger_ghost_button_variant;
use crate::ui::metrics::ordinary_rem;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{
    InputGroup, InputGroupAddon, InputGroupAddonAlignment, InputGroupButton,
};
use gpui_kit::component::label::Label;
use gpui_kit::{AnyElement, SharedString};

const CLIPBOARD_COLUMN: f32 = 96.0;
const QUICK_COLUMN: f32 = 80.0;
const ACTION_COLUMN: f32 = 56.0;
const HEADER_HEIGHT: f32 = 30.0;
const ROW_HEIGHT: f32 = 40.0;

fn scope_checkbox(
    id: SharedString,
    checked: bool,
    pending: bool,
    on_change: impl Fn(&bool, &mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    let selector = id.to_string();
    let help = if id.contains("clipboard") {
        "禁用此应用的剪贴板捕获"
    } else {
        "禁用此应用的快速启动"
    };
    div()
        .debug_selector(move || selector.clone())
        .h_8()
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .child(
            Checkbox::new(id.clone())
                .accessibility_label(help)
                .tooltip(help)
                .checked(checked)
                .disabled(pending)
                .on_change(on_change),
        )
        .into_any_element()
}

fn centered_column(
    selector: &'static str,
    width: f32,
    label: &'static str,
    color: gpui_kit::Rgba,
) -> AnyElement {
    div()
        .debug_selector(move || selector.into())
        .w(ordinary_rem(width))
        .flex_none()
        .h(ordinary_rem(HEADER_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .child(Label::new(label).text_xs().text_color(color))
        .into_any_element()
}

fn rule_matches_filter(
    rule: &ProcessBlacklistRule,
    query_lower: &str,
    scope: BlacklistScopeFilter,
) -> bool {
    let scope_ok = match scope {
        BlacklistScopeFilter::All => true,
        BlacklistScopeFilter::Clipboard => rule.disable_clipboard,
        BlacklistScopeFilter::QuickLaunch => rule.disable_quick_launch,
    };
    if !scope_ok {
        return false;
    }
    if query_lower.is_empty() {
        return true;
    }
    let process_lower = rule.process.to_lowercase();
    process_lower.contains(query_lower) || format!("{process_lower}.exe").contains(query_lower)
}

impl NetworkSettingsView {
    pub(super) fn add_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.observe_picker_page(0, cx);
        let correlation_id = uuid::Uuid::new_v4();
        let started_at = Instant::now();
        info!(event = "global.blacklist.draft_started", %correlation_id, rule_count = self.rules.len(), editing = self.editing_rule.is_some(), "application rule edit accepted");
        let rule = match ProcessBlacklistRule::new(
            &self.process_input.read(cx).value(),
            self.new_disable_clipboard,
            self.new_disable_quick_launch,
        ) {
            Ok(rule) => rule,
            Err(error) => {
                self.error = Some(error);
                info!(event = "global.blacklist.draft_failed", %correlation_id, failure_kind = "validation", elapsed_ms = started_at.elapsed().as_millis(), "application rule rejected");
                cx.notify();
                return;
            }
        };
        // Updating a selected row replaces its scopes; duplicates merge only with other rows.
        if let Some(index) = self.editing_rule.take() {
            self.rules.remove(index);
        }
        if let Some(existing) = self
            .rules
            .iter_mut()
            .find(|existing| existing.process == rule.process)
        {
            existing.disable_clipboard |= rule.disable_clipboard;
            existing.disable_quick_launch |= rule.disable_quick_launch;
        } else {
            self.rules.push(rule);
        }
        self.process_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.new_disable_clipboard = true;
        self.new_disable_quick_launch = false;
        self.error = None;
        info!(event = "global.blacklist.draft_completed", %correlation_id, rule_count = self.rules.len(), elapsed_ms = started_at.elapsed().as_millis(), "application rule draft updated");
        cx.notify();
    }

    pub(super) fn cancel_edit_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.editing_rule.is_none() {
            return;
        }
        self.observe_picker_page(0, cx);
        self.editing_rule = None;
        self.process_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.new_disable_clipboard = true;
        self.new_disable_quick_launch = false;
        self.error = None;
        cx.notify();
    }

    fn clear_blacklist_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blacklist_scope_filter = BlacklistScopeFilter::All;
        self.blacklist_filter_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    pub(super) fn render_blacklist_table(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let pending = self.saving;
        let rule_count = self.rules.len();
        let raw_query = self.blacklist_filter_input.read(cx).value().to_string();
        let query_trimmed = raw_query.trim();
        let query_lower = query_trimmed.to_lowercase();
        let scope_filter = self.blacklist_scope_filter;
        let filter_active = !query_lower.is_empty() || scope_filter != BlacklistScopeFilter::All;

        let visible_rules: Vec<(usize, &ProcessBlacklistRule)> = self
            .rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule_matches_filter(rule, &query_lower, scope_filter))
            .collect();
        let visible_count = visible_rules.len();

        let max_viewport = if window.rem_size() > px(16.5) {
            px(106.0)
        } else {
            px(148.0)
        };
        let rows_height = ordinary_rem(if visible_count == 0 {
            76.0
        } else {
            ROW_HEIGHT * visible_count as f32
        })
        .to_pixels(window.rem_size())
        .min(max_viewport);

        let count_badge = if filter_active {
            format!("匹配 {visible_count} / {rule_count} 条")
        } else {
            format!("{rule_count} 条")
        };

        let header = div()
            .w_full()
            .h(ordinary_rem(HEADER_HEIGHT))
            .flex_none()
            .px_3()
            .bg(gpui_kit::Hsla::from(theme.surface).opacity(0.45))
            .border_b_1()
            .border_color(theme.border_subtle)
            .flex()
            .items_center()
            .child(
                div()
                    .debug_selector(|| "global-blacklist-header-app".into())
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div().pl_2().child(
                            Label::new("应用进程")
                                .text_xs()
                                .text_color(theme.text_secondary),
                        ),
                    )
                    .when(rule_count > 0, |col| {
                        col.child(Tag::secondary().xsmall().child(count_badge))
                    }),
            )
            .child(centered_column(
                "global-blacklist-header-clipboard",
                CLIPBOARD_COLUMN,
                "禁用剪贴板",
                theme.text_secondary,
            ))
            .child(centered_column(
                "global-blacklist-header-quick",
                QUICK_COLUMN,
                "禁用速启",
                theme.text_secondary,
            ))
            .child(centered_column(
                "global-blacklist-header-actions",
                ACTION_COLUMN,
                "操作",
                theme.text_secondary,
            ));

        let mut rows = div()
            .id("global-blacklist-scroll")
            .w_full()
            .flex()
            .flex_col();
        for (visible_idx, (index, rule)) in visible_rules.into_iter().enumerate() {
            let process = rule.process.clone();
            let clipboard = rule.disable_clipboard;
            let quick = rule.disable_quick_launch;
            let selected = self.editing_rule == Some(index);
            let app_action =
                Button::new(SharedString::from(format!("global-blacklist-edit-{index}")))
                    .ghost()
                    .small()
                    .w_full()
                    .justify_start()
                    .disabled(pending)
                    .debug_selector(move || format!("global-blacklist-label-{index}"))
                    .child(
                        div()
                            .min_w_0()
                            .w_full()
                            .truncate()
                            .child(format!("{}.exe", rule.process)),
                    )
                    .tooltip(format!("{}.exe · 点击编辑", rule.process))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.saving {
                            return;
                        }
                        this.observe_picker_page(0, cx);
                        this.editing_rule = Some(index);
                        this.new_disable_clipboard = clipboard;
                        this.new_disable_quick_launch = quick;
                        this.process_input.update(cx, |input, cx| {
                            input.focus(window, cx);
                            input.set_value(format!("{process}.exe"), window, cx)
                        });
                        cx.notify();
                    }));
            rows = rows.child(
                div()
                    .debug_selector(move || format!("global-blacklist-row-{index}"))
                    .w_full()
                    .h(ordinary_rem(ROW_HEIGHT))
                    .flex_none()
                    .px_3()
                    .flex()
                    .items_center()
                    .when(visible_idx > 0, |row| {
                        row.border_t_1().border_color(theme.border_subtle)
                    })
                    .when(selected, |row| row.bg(theme.element_selected))
                    .when(!selected, |row| {
                        row.hover(|row| {
                            row.bg(gpui_kit::Hsla::from(theme.surface_hover).opacity(0.45))
                        })
                    })
                    .child(div().flex_1().min_w_0().overflow_hidden().child(app_action))
                    .child(
                        div()
                            .debug_selector(move || {
                                format!("global-blacklist-clipboard-cell-{index}")
                            })
                            .w(ordinary_rem(CLIPBOARD_COLUMN))
                            .flex_none()
                            .child(scope_checkbox(
                                format!("global-blacklist-clipboard-{index}").into(),
                                clipboard,
                                pending,
                                cx.listener(move |this, requested: &bool, _, cx| {
                                    if !this.saving {
                                        this.rules[index].disable_clipboard = *requested;
                                        if this.editing_rule == Some(index) {
                                            this.new_disable_clipboard = *requested;
                                        }
                                        cx.notify();
                                        info!(
                                            event = "global.blacklist.draft_scope_changed",
                                            correlation_id = %uuid::Uuid::new_v4(),
                                            clipboard = true,
                                            disabled = *requested,
                                            elapsed_ms = 0,
                                            "application rule scope updated"
                                        );
                                    }
                                }),
                            )),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("global-blacklist-quick-cell-{index}"))
                            .w(ordinary_rem(QUICK_COLUMN))
                            .flex_none()
                            .child(scope_checkbox(
                                format!("global-blacklist-quick-{index}").into(),
                                quick,
                                pending,
                                cx.listener(move |this, requested: &bool, _, cx| {
                                    if !this.saving {
                                        this.rules[index].disable_quick_launch = *requested;
                                        if this.editing_rule == Some(index) {
                                            this.new_disable_quick_launch = *requested;
                                        }
                                        cx.notify();
                                        info!(
                                            event = "global.blacklist.draft_scope_changed",
                                            correlation_id = %uuid::Uuid::new_v4(),
                                            clipboard = false,
                                            disabled = *requested,
                                            elapsed_ms = 0,
                                            "application rule scope updated"
                                        );
                                    }
                                }),
                            )),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("global-blacklist-remove-cell-{index}"))
                            .w(ordinary_rem(ACTION_COLUMN))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Button::new(SharedString::from(format!(
                                    "global-blacklist-remove-{index}"
                                )))
                                .custom(danger_ghost_button_variant(theme, cx))
                                .small()
                                .label("移除")
                                .disabled(pending)
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        if this.saving {
                                            return;
                                        }
                                        this.observe_picker_page(0, cx);
                                        let removed = this.rules.remove(index);
                                        let was_editing_removed = this.editing_rule == Some(index);
                                        let input_matches_removed = ProcessBlacklistRule::new(
                                            &this.process_input.read(cx).value(),
                                            true,
                                            false,
                                        )
                                        .ok()
                                        .is_some_and(|parsed| parsed.process == removed.process);
                                        if was_editing_removed {
                                            this.editing_rule = None;
                                            this.new_disable_clipboard = true;
                                            this.new_disable_quick_launch = false;
                                        } else if let Some(editing) = this.editing_rule.as_mut()
                                            && *editing > index
                                        {
                                            *editing -= 1;
                                        }
                                        if was_editing_removed || input_matches_removed {
                                            this.process_input.update(cx, |input, cx| {
                                                input.set_value("", window, cx);
                                            });
                                        }
                                        info!(
                                            event = "global.blacklist.draft_removed",
                                            correlation_id = %uuid::Uuid::new_v4(),
                                            rule_count = this.rules.len(),
                                            elapsed_ms = 0,
                                            "application rule removed from draft"
                                        );
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            );
        }

        if self.rules.is_empty() {
            rows = rows.child(
                div()
                    .h(px(76.0))
                    .px_4()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .child(
                        Label::new("暂无应用规则")
                            .text_sm()
                            .text_color(theme.text_secondary),
                    )
                    .child(
                        Label::new("在上方输入进程名或点击「选取窗口」添加规则")
                            .text_xs()
                            .text_color(theme.text_muted),
                    ),
            );
        } else if visible_count == 0 {
            rows = rows.child(
                div()
                    .h(px(76.0))
                    .px_4()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(
                        Label::new("未找到匹配的应用规则")
                            .text_sm()
                            .text_color(theme.text_secondary),
                    )
                    .child(
                        Button::new("global-blacklist-clear-empty-filter")
                            .xsmall()
                            .outline()
                            .label("清除筛选")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.clear_blacklist_filter(window, cx)
                            })),
                    ),
            );
        }

        let fullscreen = Switch::new("global-fullscreen-suppression")
            .tooltip("包含独占全屏和无边框全屏；只限制面板呼出，不影响剪贴板后台记录。保存后生效")
            .checked(self.suppress_in_fullscreen)
            .disabled(self.saving)
            .accessibility_label("全屏时暂不呼出速启和剪贴板")
            .on_change(cx.listener(|this, requested: &bool, _, cx| {
                if !this.saving {
                    this.suppress_in_fullscreen = *requested;
                    cx.notify();
                }
            }))
            .into_any_element();

        let filter_input = self.blacklist_filter_input.clone();
        let clear_filter_input = self.blacklist_filter_input.clone();
        let scope_chip = |id: &'static str,
                          label: &'static str,
                          target: BlacklistScopeFilter,
                          cx: &mut Context<Self>| {
            let active = scope_filter == target;
            let button = Button::new(id).xsmall().label(label).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.blacklist_scope_filter = target;
                    cx.notify();
                },
            ));
            if active {
                button.primary()
            } else {
                button.ghost()
            }
        };

        let filter_bar = (rule_count > 0 || filter_active).then(|| {
            let search_group = InputGroup::new("global-blacklist-filter-group")
                .small()
                .input(Input::new(&filter_input).aria_label("搜索已添加的应用"))
                .addon(
                    InputGroupAddon::new("global-blacklist-filter-icon")
                        .child(Icon::new(MaterialIcon::Search)),
                )
                .when(!raw_query.is_empty(), |group| {
                    let clear_input = clear_filter_input.clone();
                    group.addon(
                        InputGroupAddon::new("global-blacklist-filter-clear-addon")
                            .align(InputGroupAddonAlignment::InlineEnd)
                            .child(
                                InputGroupButton::new("global-blacklist-filter-clear")
                                    .icon(Icon::new(MaterialIcon::Close))
                                    .accessibility_label("清除搜索")
                                    .tooltip("清除搜索")
                                    .on_click(move |_, window, cx| {
                                        clear_input.update(cx, |input, cx| {
                                            input.set_value("", window, cx)
                                        });
                                    }),
                            ),
                    )
                });
            div()
                .debug_selector(|| "global-blacklist-filter-bar".into())
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().child(search_group))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(scope_chip(
                            "global-blacklist-filter-all",
                            "全部",
                            BlacklistScopeFilter::All,
                            cx,
                        ))
                        .child(scope_chip(
                            "global-blacklist-filter-clipboard",
                            "剪贴板",
                            BlacklistScopeFilter::Clipboard,
                            cx,
                        ))
                        .child(scope_chip(
                            "global-blacklist-filter-quick",
                            "速启",
                            BlacklistScopeFilter::QuickLaunch,
                            cx,
                        )),
                )
        });

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .debug_selector(|| "global-setting-9".into())
                    .w_full()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border_subtle)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(Label::new("全屏时暂不呼出速启和剪贴板").text_sm())
                            .child(crate::ui::components::tooltip::description_help(
                                "global-fullscreen-suppression-help",
                                "包含独占全屏和无边框全屏；只限制面板呼出，不影响剪贴板后台记录。保存后生效",
                            )),
                    )
                    .child(fullscreen),
            )
            .when_some(filter_bar, |container, bar| container.child(bar))
            .child(
                div()
                    .debug_selector(|| "global-blacklist-table".into())
                    .w_full()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border_subtle)
                    .overflow_hidden()
                    .child(header)
                    .child(
                        div()
                            .debug_selector(|| "global-blacklist-viewport".into())
                            .h(rows_height)
                            .w_full()
                            .flex_none()
                            .child(
                                div()
                                    .id("global-blacklist-scroll-area")
                                    .size_full()
                                    .overflow_y_scrollbar()
                                    .child(rows),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_blacklist_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let pending = self.saving;
        let editing = self.editing_rule.is_some();
        let editor = div()
            .debug_selector(|| "global-blacklist-new-row".into())
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(|| "global-blacklist-process-field".into())
                    .child(
                        Input::new(&self.process_input)
                            .aria_label("应用进程名")
                            .disabled(pending || self.process_window_pick.is_some()),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "global-blacklist-window-pick".into())
                    .flex_none()
                    .child(
                        Button::new("global-blacklist-window-pick-button")
                            .small()
                            .outline()
                            .icon(Icon::new(MaterialIcon::OpenInNew))
                            .label(if self.process_window_pick.is_some() {
                                "取消选取"
                            } else {
                                "选取窗口"
                            })
                            .disabled(pending)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_process_window_pick(window, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "global-blacklist-add-action".into())
                    .flex_none()
                    .child(
                        Button::new("global-blacklist-add")
                            .small()
                            .primary()
                            .label(if editing { "更新" } else { "添加" })
                            .disabled(pending || self.process_window_pick.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.add_rule(window, cx))),
                    ),
            )
            .when(editing, |row| {
                row.child(
                    div()
                        .debug_selector(|| "global-blacklist-cancel-edit-action".into())
                        .flex_none()
                        .child(
                            Button::new("global-blacklist-cancel-edit")
                                .small()
                                .ghost()
                                .label("取消")
                                .disabled(pending)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.cancel_edit_rule(window, cx)
                                })),
                        ),
                )
            })
            .child(crate::ui::components::tooltip::description_help(
                "global-blacklist-editor-help",
                "填写进程名或选取窗口；添加后可在下方列表勾选禁用剪贴板或速启，点击已有应用可重新编辑。",
            ));
        div()
            .w_full()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(theme.border_subtle)
            .px_3()
            .py_1p5()
            .flex()
            .flex_col()
            .gap_1()
            .when(editing, |card| {
                card.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Label::new("编辑应用规则")
                                .text_xs()
                                .text_color(theme.text_secondary),
                        )
                        .child(Tag::warning().xsmall().child("编辑中")),
                )
            })
            .child(editor)
            .into_any_element()
    }
}
