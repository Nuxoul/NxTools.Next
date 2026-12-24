use super::*;
use crate::icons::MaterialIcon;
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName,
    button::ButtonVariants as _,
    menu::{DropdownMenu as _, PopupMenuItem},
    tab::{Tab, TabBar},
};
use gpui_kit::prelude::FluentBuilder as _;

impl WorkflowEditor {
    pub(super) fn render_workbench(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let locked = self.locked();
        let viewport_size = window.viewport_size();
        let viewport = viewport_size.width;
        let palette_width = if viewport < px(1120.) { 224. } else { 240. };
        let inspector_width = if viewport < px(1160.) { 320. } else { 348. };
        let variable_pane_height = if viewport_size.height < px(680.) {
            184.
        } else {
            224.
        };
        let (border, info, foreground, muted, warning) = {
            let theme = cx.theme();
            (
                theme.border,
                theme.info,
                theme.foreground,
                theme.muted_foreground,
                theme.warning,
            )
        };
        let dirty = self.dirty(cx);
        let title_text = {
            let raw = self.name.read(cx).value();
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                "未命名功能".to_owned()
            } else {
                trimmed.to_owned()
            }
        };
        let role_text = registration::role_label(self.role());
        let step_count = self.definition().steps.len();
        let selected_step_for_test = (self.draft.selection().len() == 1)
            .then(|| self.draft.selection()[0])
            .filter(|id| {
                self.definition()
                    .steps
                    .iter()
                    .any(|s| s.id == *id && s.enabled)
            });
        let trial_open = self.trial_panel_open;
        let run_view = cx.weak_entity();
        let top_bar = div()
            .id("workflow-toolbar")
            .h(px(46.))
            .flex_shrink_0()
            .px_3()
            .border_b_1()
            .border_color(border)
            .flex()
            .items_center()
            .gap_2()
            .child(self.render_procedure_commands(cx))
            .child(div().w(px(1.)).h(px(18.)).flex_shrink_0().bg(border))
            .child(
                div()
                    .flex_shrink_1()
                    .min_w_0()
                    .max_w(px(140.))
                    .truncate()
                    .text_sm()
                    .font_semibold()
                    .child(title_text),
            )
            .child(
                div()
                    .id("workflow-top-source-badge")
                    .debug_selector(|| "workflow-top-source-badge".into())
                    .flex_shrink_0()
                    .max_w(px(236.))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .border_1()
                    .border_color(info.opacity(0.42))
                    .bg(info.opacity(0.14))
                    .cursor_pointer()
                    .hover(move |style| style.bg(info.opacity(0.22)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.inspector_mode = InspectorMode::Entry;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .font_semibold()
                            .text_color(info)
                            .child("输入源"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(foreground)
                            .child(role_text),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{step_count} 步")),
            )
            .child(div().flex_1().min_w_0())
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new("workflow-run")
                            .debug_selector(|| "workflow-run".into())
                            .icon(Icon::new(IconName::Play).size(px(13.)))
                            .label("运行")
                            .small()
                            .outline()
                            .disabled(locked)
                            .tooltip("测试运行当前功能")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_test(None, window, cx)),
                            ),
                    )
                    .child(
                        Button::new("workflow-run-menu")
                            .debug_selector(|| "workflow-run-menu".into())
                            .icon(Icon::new(MaterialIcon::ExpandMore).size(px(14.)))
                            .small()
                            .outline()
                            .disabled(locked)
                            .tooltip("更多调试与测试选项")
                            .dropdown_menu(move |menu, _, _| {
                                let v1 = run_view.clone();
                                let v2 = run_view.clone();
                                let v3 = run_view.clone();
                                menu.item(PopupMenuItem::new("配置入口样本并运行…").on_click(
                                    move |_, window, cx| {
                                        let v = v1.clone();
                                        window.defer(cx, move |window, cx| {
                                            let _ = v.update(cx, |editor, cx| {
                                                editor.open_context_test(None, window, cx)
                                            });
                                        });
                                    },
                                ))
                                .item(
                                    PopupMenuItem::new("测试当前选中步骤")
                                        .disabled(selected_step_for_test.is_none())
                                        .on_click(move |_, window, cx| {
                                            if let Some(step_id) = selected_step_for_test {
                                                let v = v2.clone();
                                                window.defer(cx, move |window, cx| {
                                                    let _ = v.update(cx, |editor, cx| {
                                                        editor.open_test(Some(step_id), window, cx)
                                                    });
                                                });
                                            }
                                        }),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new(if trial_open {
                                        "收起测试结果面板"
                                    } else {
                                        "展开测试结果面板"
                                    })
                                    .on_click(
                                        move |_, _, cx| {
                                            let v = v3.clone();
                                            cx.defer(move |cx| {
                                                let _ = v.update(cx, |editor, cx| {
                                                    editor.trial_panel_open =
                                                        !editor.trial_panel_open;
                                                    cx.notify();
                                                });
                                            });
                                        },
                                    ),
                                )
                            }),
                    )
                    .when(self.running(), |row| {
                        row.child(
                            Button::new("workflow-stop")
                                .debug_selector(|| "workflow-stop".into())
                                .label("停止")
                                .small()
                                .danger()
                                .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                        )
                    })
                    .child(
                        Button::new("workflow-trial-toggle")
                            .debug_selector(|| "workflow-trial-toggle".into())
                            .label(if self.trial_panel_open {
                                "收起结果"
                            } else {
                                "测试结果"
                            })
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.trial_panel_open = !this.trial_panel_open;
                                cx.notify();
                            })),
                    )
                    .child(
                        button("workflow-starter-templates", "模板")
                            .small()
                            .debug_selector(|| "workflow-starter-templates".into())
                            .tooltip("从内置入门模板套用工作流")
                            .disabled(locked || self.dialog_open)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_starter_template_picker(window, cx)
                            })),
                    ),
            )
            .child(div().w(px(1.)).h(px(18.)).flex_shrink_0().bg(border))
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(if dirty { warning } else { muted })
                    .child(if dirty { "未保存" } else { "已保存" }),
            )
            .child(
                Button::new("workflow-save")
                    .label("保存")
                    .small()
                    .when(dirty, |btn| btn.primary())
                    .when(!dirty, |btn| btn.outline())
                    .debug_selector(|| "workflow-save".into())
                    .tooltip("保存更改 (Ctrl+S)")
                    .loading(self.pending_save.is_some())
                    .disabled(locked || self.application.read(cx).busy)
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
            .child(
                button("workflow-back", "关闭")
                    .small()
                    .debug_selector(|| "workflow-back".into())
                    .disabled(self.pending_save.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx))),
            );
        let mut canvas = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(self.render_procedure(cx));
        if self.trial_panel_open {
            canvas = canvas.child(self.render_trial_dock(cx));
        }
        div()
            .id("workflow-editor")
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .on_key_down(
                cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" && cx.stop_active_drag(window) {
                        cx.stop_propagation();
                    } else if event.keystroke.modifiers.control
                        && !event.keystroke.modifiers.shift
                        && !event.keystroke.modifiers.alt
                        && event.keystroke.key.eq_ignore_ascii_case("s")
                        && !this.dialog_open
                        && !this.locked()
                    {
                        this.save(cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .child(top_bar)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(
                        div()
                            .w(px(palette_width))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .border_r_1()
                            .border_color(border)
                            .child(self.render_palette(cx)),
                    )
                    .child(canvas)
                    .child(
                        div()
                            .w(px(inspector_width))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .border_l_1()
                            .border_color(border)
                            .child(
                                div()
                                    .h(px(variable_pane_height))
                                    .flex_shrink_0()
                                    .min_h_0()
                                    .border_b_1()
                                    .border_color(border)
                                    .child(self.render_variables(cx)),
                            )
                            .child(self.render_inspector(cx)),
                    ),
            )
            .children(self.render_procedure_menu())
    }

    fn render_inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_tab = match self.inspector_mode {
            InspectorMode::Entry => 0,
            #[cfg(debug_assertions)]
            InspectorMode::Variables => 0,
            InspectorMode::Step(_) => 1,
            InspectorMode::Result => 2,
        };
        let error = self
            .operation_error
            .clone()
            .or_else(|| self.validation_error.clone());
        let body: gpui_kit::AnyElement = match self.inspector_mode {
            InspectorMode::Entry => self.render_entry_inspector(cx).into_any_element(),
            #[cfg(debug_assertions)]
            InspectorMode::Variables => self.render_entry_inspector(cx).into_any_element(),
            InspectorMode::Step(step_id) => {
                self.render_step_inspector(step_id, cx).into_any_element()
            }
            InspectorMode::Result => self.render_result_inspector(cx).into_any_element(),
        };
        div()
            .id("workflow-inspector")
            .debug_selector(|| "workflow-inspector".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(
                TabBar::new("workflow-inspector-tabs")
                    .underline()
                    .small()
                    .selected_index(selected_tab)
                    .child(
                        Tab::new()
                            .label("基本与接入")
                            .debug_selector(|| "workflow-properties-tab".into()),
                    )
                    .child(
                        Tab::new()
                            .label("步骤参数")
                            .debug_selector(|| "workflow-step-tab".into()),
                    )
                    .child(
                        Tab::new()
                            .label("返回结果")
                            .debug_selector(|| "workflow-io-tab".into()),
                    )
                    .on_click(cx.listener(|this, index: &usize, _, cx| {
                        this.inspector_mode = match *index {
                            0 => InspectorMode::Entry,
                            1 => this
                                .draft
                                .selection()
                                .first()
                                .copied()
                                .or_else(|| this.definition().steps.first().map(|s| s.id))
                                .map_or(InspectorMode::Step(Uuid::nil()), InspectorMode::Step),
                            _ => InspectorMode::Result,
                        };
                        cx.notify();
                    })),
            )
            .children(error.map(|error| {
                div()
                    .id("workflow-inspector-error")
                    .flex_shrink_0()
                    .max_h(px(88.))
                    .overflow_y_scroll()
                    .px_2()
                    .pt_2()
                    .child(Alert::error("workflow-error", error).small())
            }))
            .child(body)
    }

    fn render_entry_inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let locked = self.locked();
        let info = cx.theme().info;
        div()
            .id("workflow-inspector-body")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(info.opacity(0.35))
                    .bg(info.opacity(0.08))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(info)
                                    .child("当前输入源 / 触发入口"),
                            )
                            .child(
                                button("workflow-entry-change", "更改")
                                    .small()
                                    .disabled(locked)
                                    .on_click(cx.listener(|editor, _, window, cx| {
                                        editor.edit_registration(window, cx)
                                    })),
                            ),
                    )
                    .child(self.render_registration(cx)),
            )
            .child(
                Form::new()
                    .columns(1)
                    .child(
                        Field::new()
                            .label("功能名称")
                            .required(true)
                            .child(Input::new(&self.name).disabled(locked)),
                    )
                    .child(
                        Field::new().label("说明").child(
                            div()
                                .debug_selector(|| "workflow-description".into())
                                .w_full()
                                .child(
                                    Textarea::new(&self.description).h(px(68.)).disabled(locked),
                                ),
                        ),
                    ),
            )
            .child(self.render_context(cx))
    }

    fn render_result_inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("workflow-inspector-result-body")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.render_result(cx))
            .child(self.render_context(cx))
    }

    fn render_step_inspector(&self, step_id: Uuid, cx: &mut Context<Self>) -> impl IntoElement {
        let (border, secondary, muted) = {
            let theme = cx.theme();
            (theme.border, theme.secondary, theme.muted_foreground)
        };
        let locked = self.locked();
        let selected_count = self.draft.selection().len();
        if selected_count > 1 {
            return div()
                .id("workflow-inspector-multi")
                .flex_1()
                .min_h_0()
                .p_3()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .child(format!("已选中 {selected_count} 个步骤")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("可拖动步骤排序，或对选中步骤执行批量操作："),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            button("workflow-multi-up", "上移")
                                .small()
                                .disabled(locked)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.invoke_step_move(false, window, cx)
                                })),
                        )
                        .child(
                            button("workflow-multi-down", "下移")
                                .small()
                                .disabled(locked)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.invoke_step_move(true, window, cx)
                                })),
                        )
                        .child(
                            button("workflow-multi-toggle", "启用／停用")
                                .small()
                                .disabled(locked)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.invoke_step_toggle(window, cx)
                                })),
                        )
                        .child(
                            button("workflow-multi-duplicate", "复制")
                                .small()
                                .disabled(locked)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.invoke_step_duplicate(window, cx)
                                })),
                        )
                        .child(
                            Button::new("workflow-multi-delete")
                                .label("删除选中")
                                .small()
                                .danger()
                                .disabled(locked)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.invoke_step_delete(window, cx)
                                })),
                        ),
                )
                .into_any_element();
        }
        let Some((index, step)) = self
            .definition()
            .steps
            .iter()
            .enumerate()
            .find(|(_, step)| step.id == step_id)
        else {
            return div()
                .id("workflow-inspector-step-empty")
                .flex_1()
                .min_h_0()
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().font_semibold().child("未选中步骤"))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("单击中间画布中的任意步骤即可在此直接配置参数，无需弹窗。"),
                )
                .into_any_element();
        };
        let kind = step.action.kind();
        let step_name = procedure::display_name(step).to_owned();
        let step_enabled = step.enabled;
        let input_badge = self.step_input_badge(step);
        let inline = self
            .inline_step
            .as_ref()
            .filter(|inline| inline.step_id == step_id);
        let pending_new_var = inline.is_some_and(|i| i.params.has_pending_new_variable(cx));
        let inline_error = inline.and_then(|i| i.error.clone());
        let weak = cx.weak_entity();
        div()
            .id("workflow-inline-step")
            .debug_selector(|| "workflow-inline-step".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(
                div()
                    .flex_shrink_0()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(border)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(secondary)
                                    .text_xs()
                                    .text_color(muted)
                                    .child(format!("{:02}", index + 1)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_semibold()
                                    .child(step_name),
                            )
                            .child(
                                Button::new("workflow-inline-step-open-dialog")
                                    .debug_selector(|| "workflow-inline-step-open-dialog".into())
                                    .icon(Icon::new(MaterialIcon::OpenInFull).size(px(12.)))
                                    .label("宽窗")
                                    .xsmall()
                                    .outline()
                                    .disabled(locked)
                                    .tooltip("打开宽栏步骤参数编辑窗（双击步骤也可打开）")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_edit(step_id, window, cx)
                                    })),
                            )
                            .child(
                                button("workflow-inline-step-help", "帮助")
                                    .xsmall()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.show_help(kind, window, cx)
                                    })),
                            ),
                    )
                    .when_some(input_badge, |header, (tone, label)| {
                        header.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("当前输入源"),
                                )
                                .child(procedure::render_chip(tone, label, cx)),
                        )
                    }),
            )
            .child(
                div()
                    .id("workflow-inline-step-form")
                    .debug_selector(|| "workflow-inline-step-form".into())
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_y_scroll()
                    .p_3()
                    .children(inline.map(|i| i.params.form_for_inline(weak, cx))),
            )
            .children(inline_error.map(|error| {
                div()
                    .flex_shrink_0()
                    .px_3()
                    .pb_2()
                    .child(Alert::error("workflow-inline-step-error", error).small())
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(pending_new_var, |bar| {
                        bar.child(
                            Button::new("workflow-inline-step-apply")
                                .debug_selector(|| "workflow-inline-step-apply".into())
                                .label("创建变量并应用")
                                .small()
                                .primary()
                                .disabled(locked)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.apply_inline_step(true, cx)),
                                ),
                        )
                    })
                    .child(
                        button("workflow-inline-step-test", "单步测试")
                            .small()
                            .disabled(locked || !step_enabled)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_test(Some(step_id), window, cx)
                            })),
                    )
                    .child(
                        button("workflow-inline-step-duplicate", "复制")
                            .small()
                            .disabled(locked)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.invoke_step_duplicate(window, cx)
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("workflow-inline-step-delete")
                            .debug_selector(|| "workflow-inline-step-delete".into())
                            .label("删除")
                            .small()
                            .ghost()
                            .disabled(locked)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.invoke_step_delete(window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_trial_dock(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.render_trial(cx).unwrap_or_else(|| {
            div()
                .p_3()
                .text_color(cx.theme().muted_foreground)
                .child("尚未测试。选择测试运行或入口样本后，实际结果将显示在这里。")
                .into_any_element()
        });
        div()
            .id("workflow-trial-dock")
            .debug_selector(|| "workflow-trial-dock".into())
            .h(px(200.))
            .flex_shrink_0()
            .min_w_0()
            .border_t_1()
            .border_color(cx.theme().border)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .child(div().flex_1().font_semibold().child("测试结果"))
                    .child(button("workflow-trial-collapse", "收起").small().on_click(
                        cx.listener(|this, _, _, cx| {
                            this.trial_panel_open = false;
                            cx.notify();
                        }),
                    )),
            )
            .child(
                div()
                    .id("workflow-trial-content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content),
            )
    }
}
