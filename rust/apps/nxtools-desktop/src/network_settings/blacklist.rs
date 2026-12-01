use super::*;
use crate::ui::metrics::ordinary_rem;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::label::Label;
use gpui_kit::{AnyElement, SharedString};

const CLIPBOARD_COLUMN: f32 = 96.0;
const QUICK_COLUMN: f32 = 80.0;
const ACTION_COLUMN: f32 = 56.0;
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
fn centered_column(selector: &'static str, width: f32, label: &'static str) -> AnyElement {
    div()
        .debug_selector(move || selector.into())
        .w(ordinary_rem(width))
        .flex_none()
        .h(ordinary_rem(ROW_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .child(Label::new(label).text_sm())
        .into_any_element()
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
    pub(super) fn render_blacklist_table(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let pending = self.saving;
        let rows_height = ordinary_rem(if self.rules.is_empty() {
            80.0
        } else {
            ROW_HEIGHT * self.rules.len() as f32
        })
        .to_pixels(window.rem_size())
        .min(px(120.0));
        let header = div()
            .w_full()
            .h(ordinary_rem(ROW_HEIGHT))
            .flex_none()
            .px_3()
            .flex()
            .items_center()
            .child(
                div()
                    .debug_selector(|| "global-blacklist-header-app".into())
                    .flex_1()
                    .min_w_0()
                    .child(Label::new("应用进程").text_sm()),
            )
            .child(centered_column(
                "global-blacklist-header-clipboard",
                CLIPBOARD_COLUMN,
                "禁用剪贴板",
            ))
            .child(centered_column(
                "global-blacklist-header-quick",
                QUICK_COLUMN,
                "禁用速启",
            ))
            .child(centered_column(
                "global-blacklist-header-actions",
                ACTION_COLUMN,
                "操作",
            ));
        let mut rows = div()
            .id("global-blacklist-scroll")
            .w_full()
            .flex()
            .flex_col();
        for (index, rule) in self.rules.iter().enumerate() {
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
            rows = rows.child(div().debug_selector(move || format!("global-blacklist-row-{index}"))
                .w_full().h(ordinary_rem(ROW_HEIGHT)).flex_none().px_3().flex().items_center()
                .when(selected, |row| row.bg(theme.element_selected))
                .child(div().flex_1().min_w_0().overflow_hidden().child(app_action))
                .child(div().debug_selector(move || format!("global-blacklist-clipboard-cell-{index}"))
                    .w(ordinary_rem(CLIPBOARD_COLUMN)).flex_none().child(scope_checkbox(
                        format!("global-blacklist-clipboard-{index}").into(), clipboard, pending,
                        cx.listener(move |this, requested: &bool, _, cx| {
                            if !this.saving {
                                this.rules[index].disable_clipboard = *requested;
                                if this.editing_rule == Some(index) { this.new_disable_clipboard = *requested; }
                                cx.notify();
                                info!(event = "global.blacklist.draft_scope_changed", correlation_id = %uuid::Uuid::new_v4(), clipboard = true, disabled = *requested, elapsed_ms = 0, "application rule scope updated");
                            }
                        }))))
                .child(div().debug_selector(move || format!("global-blacklist-quick-cell-{index}"))
                    .w(ordinary_rem(QUICK_COLUMN)).flex_none().child(scope_checkbox(
                        format!("global-blacklist-quick-{index}").into(), quick, pending,
                        cx.listener(move |this, requested: &bool, _, cx| {
                            if !this.saving {
                                this.rules[index].disable_quick_launch = *requested;
                                if this.editing_rule == Some(index) { this.new_disable_quick_launch = *requested; }
                                cx.notify();
                                info!(event = "global.blacklist.draft_scope_changed", correlation_id = %uuid::Uuid::new_v4(), clipboard = false, disabled = *requested, elapsed_ms = 0, "application rule scope updated");
                            }
                        }))))
                .child(div().debug_selector(move || format!("global-blacklist-remove-cell-{index}"))
                    .w(ordinary_rem(ACTION_COLUMN)).flex_none().child(Button::new(SharedString::from(format!("global-blacklist-remove-{index}")))
                        .ghost().small().label("移除").disabled(pending)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.saving { return; }
                            this.observe_picker_page(0, cx);
                            this.rules.remove(index); this.editing_rule = None;
                            info!(event = "global.blacklist.draft_removed", correlation_id = %uuid::Uuid::new_v4(), rule_count = this.rules.len(), elapsed_ms = 0, "application rule removed from draft");
                            cx.notify();
                        })))));
        }
        if self.rules.is_empty() {
            rows = rows.child(
                div()
                    .h_20()
                    .px_3()
                    .flex()
                    .items_center()
                    .child(Label::new("暂无应用规则。添加应用后选择要禁用的功能。").text_sm()),
            );
        }
        let fullscreen = Switch::new("global-fullscreen-suppression")
            .small()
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
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .debug_selector(|| "global-setting-9".into())
                    .w_full()
                    .min_h_6()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(Label::new("全屏时暂不呼出速启和剪贴板").text_sm())
                    .child(fullscreen),
            )
            .child(
                div()
                    .debug_selector(|| "global-blacklist-table".into())
                    .w_full()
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
                                rows.overflow_y_scrollbar()
                                    .id("global-blacklist-scroll-area"),
                            ),
                    ),
            )
            .into_any_element()
    }
    pub(super) fn render_blacklist_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let pending = self.saving;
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
                            .outline()
                            .label(if self.editing_rule.is_some() {
                                "更新"
                            } else {
                                "添加"
                            })
                            .disabled(pending || self.process_window_pick.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.add_rule(window, cx))),
                    ),
            )
            .when(self.editing_rule.is_some(), |row| {
                row.child(
                    div()
                        .debug_selector(|| "global-blacklist-cancel-edit-action".into())
                        .flex_none()
                        .child(
                            Button::new("global-blacklist-cancel-edit")
                                .small()
                                .outline()
                                .label("取消编辑")
                                .disabled(pending)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.cancel_edit_rule(window, cx)
                                })),
                        ),
                )
            });
        Form::vertical()
            .small()
            .child(
                Field::new()
                    .label(if self.editing_rule.is_some() {
                        "编辑应用"
                    } else {
                        "添加应用"
                    })
                    .description(
                        "填写进程名或选取窗口；添加后在列表中选择禁用范围，点击已有应用可编辑。",
                    )
                    .child(editor),
            )
            .into_any_element()
    }
}
