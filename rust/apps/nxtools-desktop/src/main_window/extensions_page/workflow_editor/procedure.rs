use crate::icons::MaterialIcon;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, Size, StyledExt as _,
    button::{Button, ButtonVariants as _},
    input::Input,
    list::ListItem,
    menu::{PopupMenu, PopupMenuItem},
    toolbar::Toolbar,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, DismissEvent, Entity, Focusable as _, Global,
    InteractiveElement as _, IntoElement, KeyDownEvent, Modifiers, MouseButton, ParentElement as _,
    Pixels, Point, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, anchored, deferred, div, point, prelude::FluentBuilder as _, px,
};
use nxtools_extensions::workflow::{
    MAX_STEPS, StepClipboard, TextBinding, WorkflowEditError, WorkflowStep, context_schema,
};
use uuid::Uuid;

use super::{
    InspectorMode, WorkflowEditor,
    catalog::{Catalog as _, Kind},
    registration::role_label,
    trial::step_state_label,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ChipTone {
    Entry,
    Variable,
    Output,
    Neutral,
}

pub(super) fn render_chip(tone: ChipTone, text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (bg, border, fg) = match tone {
        ChipTone::Entry => (
            theme.info.opacity(0.14),
            theme.info.opacity(0.36),
            theme.foreground,
        ),
        ChipTone::Variable => (
            theme.warning.opacity(0.14),
            theme.warning.opacity(0.36),
            theme.foreground,
        ),
        ChipTone::Output => (
            theme.success.opacity(0.14),
            theme.success.opacity(0.36),
            theme.foreground,
        ),
        ChipTone::Neutral => (theme.secondary, theme.border, theme.muted_foreground),
    };
    div()
        .flex_shrink_0()
        .max_w(px(210.))
        .px(px(6.))
        .py(px(1.5))
        .rounded(px(5.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_xs()
        .text_color(fg)
        .truncate()
        .child(text.into())
        .into_any_element()
}

#[derive(Default)]
struct Clipboard(Option<StepClipboard>);
impl Global for Clipboard {}

#[derive(Clone, Copy)]
enum Drag {
    Palette(Kind),
    Step(Uuid),
}

struct DragLabel(String);
impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        ListItem::new("workflow-drag-label")
            .selected(true)
            .bg(cx.theme().background)
            .child(self.0.clone())
    }
}

#[derive(Clone, Copy)]
enum Command {
    Edit,
    Help,
    Copy,
    Cut,
    Paste(Option<usize>),
    Duplicate,
    Delay(Option<usize>),
    AddElse,
    WrapIf,
    WrapRepeat,
    Test,
    Toggle,
    Delete,
    Undo,
    Redo,
    SelectAll,
    Move(bool),
    Save,
}

pub(super) struct ProcedureMenu {
    popup: Entity<PopupMenu>,
    position: Point<Pixels>,
    _dismiss: Subscription,
}

impl WorkflowEditor {
    pub(super) fn render_palette(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let searching = !query.is_empty();
        let can_add = !self.locked() && self.definition().steps.len() < MAX_STEPS;
        let matched: Vec<_> = Kind::ALL
            .into_iter()
            .filter(|kind| {
                kind.fresh_for(self.role())
                    .action
                    .available_for(self.role())
            })
            .filter(|kind| searching || kind.show_in_palette())
            .filter(|kind| {
                // Searching always scans all categories (matching Quicker ActionToolbox).
                searching
                    || self
                        .palette_category
                        .is_none_or(|category| kind.category() == category)
            })
            .filter(|kind| {
                !searching
                    || [kind.label(), kind.category(), kind.as_str(), kind.help()]
                        .into_iter()
                        .any(|value| value.to_lowercase().contains(&query))
            })
            .collect();
        let mut categories = div()
            .id("workflow-palette-categories")
            .debug_selector(|| "workflow-palette-categories".into())
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_1();
        for (id, category, label) in [
            ("all", None, "全部"),
            ("text", Some("文本处理"), "文本"),
            ("clipboard", Some("剪贴板"), "剪贴板"),
            ("system", Some("系统与宿主"), "系统"),
            ("flow", Some("流程与变量"), "流程"),
        ] {
            let title = category.unwrap_or("全部组件");
            categories = categories.child(
                Button::new(format!("workflow-palette-category-{id}"))
                    .debug_selector(move || format!("workflow-palette-category-{id}"))
                    .label(label)
                    .accessibility_label(title)
                    .tooltip(title)
                    .ghost()
                    .compact()
                    .with_size(Size::XSmall)
                    .flex_1()
                    .selected(!searching && self.palette_category == category)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.palette_category = category;
                        cx.notify();
                    })),
            );
        }
        let (muted, primary) = {
            let theme = cx.theme();
            (theme.muted_foreground, theme.primary)
        };
        let mut list = div()
            .id("workflow-palette-list")
            .debug_selector(|| "workflow-palette-list".into())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.));
        for kind in matched.iter().copied() {
            let click = cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                let index = this.draft.insertion_after_selection();
                this.insert_kind_inline(kind, index, cx);
            });
            let name = kind.label();
            let help = kind.help();
            let icon = kind.icon();
            let focus = self.focus.clone();
            let row = ListItem::new(kind.as_str())
                .flex_shrink_0()
                .h(px(30.))
                .min_w_0()
                .px_2()
                .rounded(px(6.))
                .overflow_hidden()
                .debug_selector(move || format!("workflow-action-{}", kind.as_str()))
                .accessibility_label(name)
                .disabled(!can_add)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .w_full()
                        .min_w_0()
                        .child(
                            Icon::new(icon)
                                .size(px(14.))
                                .text_color(primary.opacity(0.85))
                                .flex_shrink_0(),
                        )
                        .child(div().flex_1().min_w_0().truncate().text_sm().child(name))
                        .child(
                            Button::new(format!("workflow-palette-help-{}", kind.as_str()))
                                .debug_selector(move || {
                                    format!("workflow-palette-help-{}", kind.as_str())
                                })
                                .icon(Icon::new(MaterialIcon::Info).size(px(12.)))
                                .tooltip(help)
                                .ghost()
                                .compact()
                                .with_size(Size::XSmall)
                                .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(|_, _, cx| {
                                    cx.stop_propagation();
                                }),
                        ),
                )
                .on_click(click)
                .when(can_add, |row| {
                    row.on_drag(Drag::Palette(kind), move |_, _, window, cx| {
                        focus.focus(window, cx);
                        cx.new(|_| DragLabel(name.into()))
                    })
                });
            list = list.child(row);
        }
        if matched.is_empty() {
            list = list.child(
                div()
                    .p_3()
                    .text_sm()
                    .text_color(muted)
                    .child("没有匹配的组件"),
            );
        }
        div()
            .id("workflow-palette")
            .debug_selector(|| "workflow-palette".into())
            .w_full()
            .h_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_1()
                    .child(div().text_sm().font_semibold().child("动作组件库"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("{} 项", matched.len())),
                    ),
            )
            .child(
                Input::new(&self.search)
                    .with_size(Size::Small)
                    .cleanable(true)
                    .aria_label("搜索组件"),
            )
            .child(categories)
            .child(list)
            .child(
                div()
                    .flex_shrink_0()
                    .px_1()
                    .text_xs()
                    .text_color(muted)
                    .child("单击添加 · 拖入排序 · 双击步骤宽窗编辑"),
            )
    }

    fn render_source_banner(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (border, primary, info, muted) = {
            let theme = cx.theme();
            (
                theme.border,
                theme.primary,
                theme.info,
                theme.muted_foreground,
            )
        };
        let active = self.inspector_mode == InspectorMode::Entry;
        let fields = context_schema(self.role());
        let trigger = self.trigger_summary();
        let mut chips = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1()
            .child(div().text_xs().text_color(muted).mr_1().child("可用字段"));
        for field in fields.iter().take(4) {
            chips = chips.child(render_chip(ChipTone::Entry, field.label, cx));
        }
        if fields.len() > 4 {
            chips = chips.child(render_chip(
                ChipTone::Neutral,
                format!("+{}", fields.len() - 4),
                cx,
            ));
        }
        div()
            .flex_shrink_0()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .id("workflow-source-banner")
                    .debug_selector(|| "workflow-source-banner".into())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if active { primary } else { info.opacity(0.35) })
                    .bg(if active {
                        primary.opacity(0.10)
                    } else {
                        info.opacity(0.07)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.inspector_mode = InspectorMode::Entry;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(6.))
                                    .py(px(1.5))
                                    .rounded(px(4.))
                                    .bg(info.opacity(0.20))
                                    .border_1()
                                    .border_color(info.opacity(0.45))
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(info)
                                    .child("输入源"),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_sm()
                                    .font_semibold()
                                    .child(role_label(self.role())),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(trigger),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(
                                        super::button("workflow-registration", "更改输入源")
                                            .small()
                                            .debug_selector(|| "workflow-registration".into())
                                            .disabled(self.locked())
                                            .on_click(cx.listener(|editor, _, window, cx| {
                                                editor.edit_registration(window, cx)
                                            })),
                                    ),
                            ),
                    )
                    .child(chips),
            )
    }

    fn render_result_banner(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (border, primary, success, foreground) = {
            let theme = cx.theme();
            (theme.border, theme.primary, theme.success, theme.foreground)
        };
        let active = self.inspector_mode == InspectorMode::Result;
        div()
            .flex_shrink_0()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(border)
            .child(
                div()
                    .id("workflow-result-banner")
                    .debug_selector(|| "workflow-result-banner".into())
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if active {
                        primary
                    } else {
                        success.opacity(0.32)
                    })
                    .bg(if active {
                        primary.opacity(0.08)
                    } else {
                        success.opacity(0.06)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.inspector_mode = InspectorMode::Result;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(6.))
                            .py(px(1.5))
                            .rounded(px(4.))
                            .bg(success.opacity(0.18))
                            .border_1()
                            .border_color(success.opacity(0.42))
                            .text_xs()
                            .font_semibold()
                            .text_color(success)
                            .child("执行结果"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(foreground)
                            .child(self.result_summary()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                super::button("workflow-result-banner-edit", "配置")
                                    .small()
                                    .disabled(self.locked())
                                    .on_click(cx.listener(|editor, _, window, cx| {
                                        editor.inspector_mode = InspectorMode::Result;
                                        editor.edit_result(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    fn matching_block_end(&self, start: usize) -> Option<usize> {
        let steps = &self.definition().steps;
        let open_kind = steps.get(start)?.action.kind();
        let is_if = matches!(open_kind, Kind::If | Kind::IfVariable | Kind::IfValue);
        let is_repeat = open_kind == Kind::Repeat;
        if !is_if && !is_repeat {
            return None;
        }
        let mut depth = 0_usize;
        for (idx, step) in steps.iter().enumerate().skip(start + 1) {
            let k = step.action.kind();
            if is_if {
                if matches!(k, Kind::If | Kind::IfVariable | Kind::IfValue) {
                    depth += 1;
                } else if k == Kind::EndIf {
                    if depth == 0 {
                        return Some(idx);
                    }
                    depth -= 1;
                }
            } else if k == Kind::Repeat {
                depth += 1;
            } else if k == Kind::EndRepeat {
                if depth == 0 {
                    return Some(idx);
                }
                depth -= 1;
            }
        }
        None
    }

    fn if_block_has_else(&self, start: usize) -> bool {
        let steps = &self.definition().steps;
        let Some(end) = self.matching_block_end(start) else {
            return false;
        };
        let mut depth = 0_usize;
        for step in &steps[(start + 1)..end] {
            let k = step.action.kind();
            if matches!(k, Kind::If | Kind::IfVariable | Kind::IfValue) {
                depth += 1;
            } else if k == Kind::EndIf {
                depth = depth.saturating_sub(1);
            } else if k == Kind::Else && depth == 0 {
                return true;
            }
        }
        false
    }

    pub(super) fn render_procedure(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let locked = self.locked();
        let steps = &self.definition().steps;
        let count = steps.len();
        let focus = self.focus.clone();
        let step_filter = self.step_filter.read(cx).value().trim().to_lowercase();
        let filtering = !step_filter.is_empty();
        let highlighted_var = self.highlighted_variable;
        let highlighted_var_name = highlighted_var.and_then(|var_id| {
            self.definition()
                .variables
                .iter()
                .find(|v| v.id == var_id)
                .map(|v| v.name.clone())
        });
        let (line, muted, border, info, warning, success, secondary, list_active, list_hover) = {
            let theme = cx.theme();
            (
                theme.primary,
                theme.muted_foreground,
                theme.border,
                theme.info,
                theme.warning,
                theme.success,
                theme.secondary,
                theme.list_active,
                theme.list_hover,
            )
        };
        let mut rows = div()
            .id("workflow-procedure-rows")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .px_3()
            .py_2()
            .track_scroll(&self.scroll);
        let mut depth = 0_usize;
        let mut block_tones: Vec<ChipTone> = Vec::new();
        let mut skip_until_inclusive: Option<usize> = None;
        for (index, step) in steps.iter().enumerate() {
            if skip_until_inclusive.is_some_and(|end| index <= end) {
                continue;
            }
            let id = step.id;
            let name = display_name(step).to_string();
            let kind = step.action.kind();
            let is_closer = matches!(kind, Kind::EndIf | Kind::EndRepeat);
            let is_branch = matches!(kind, Kind::Else);
            let is_opener = matches!(
                kind,
                Kind::If | Kind::IfVariable | Kind::IfValue | Kind::Repeat
            );
            let block_end = is_opener.then(|| self.matching_block_end(index)).flatten();
            let block_collapsed = block_end.is_some() && self.collapsed_blocks.contains(&id);
            let collapsed_inner_count = block_end
                .filter(|_| block_collapsed)
                .map(|end| end.saturating_sub(index + 1))
                .unwrap_or(0);
            if block_collapsed {
                skip_until_inclusive = block_end;
            }
            let closing_tone = if is_closer { block_tones.pop() } else { None };
            if is_closer || is_branch {
                depth = depth.saturating_sub(1);
            }
            let indentation = depth;
            let rail_tone = if is_closer {
                closing_tone
            } else if is_branch {
                block_tones.last().copied()
            } else if matches!(kind, Kind::If | Kind::IfVariable | Kind::IfValue) {
                Some(ChipTone::Entry)
            } else if matches!(kind, Kind::Repeat) {
                Some(ChipTone::Variable)
            } else {
                block_tones.last().copied()
            };
            if !block_collapsed {
                if matches!(kind, Kind::If | Kind::IfVariable | Kind::IfValue) {
                    depth += 1;
                    block_tones.push(ChipTone::Entry);
                } else if matches!(kind, Kind::Repeat) {
                    depth += 1;
                    block_tones.push(ChipTone::Variable);
                } else if is_branch {
                    depth += 1;
                }
            }
            let selected = self.draft.selection().contains(&id);
            let state = self
                .trial
                .as_ref()
                .filter(|trial| trial.revision == self.authoring_revision())
                .and_then(|trial| trial.states.get(&id))
                .copied()
                .map(step_state_label);
            let input_chip = self.step_input_badge(step);
            let output_chip = self.step_output_badge(step);
            let summary = super::catalog::step_summary(step, self.definition(), self.role());
            let delay_chip = (step.post_delay_ms > 0).then(|| format!("+{}ms", step.post_delay_ms));
            let (var_reads, var_writes) = highlighted_var
                .map(|var_id| Self::step_uses_variable(step, var_id))
                .unwrap_or((false, false));
            let filter_hit = filtering
                && (name.to_lowercase().contains(&step_filter)
                    || step.comment.to_lowercase().contains(&step_filter)
                    || summary
                        .as_deref()
                        .is_some_and(|s| s.to_lowercase().contains(&step_filter))
                    || input_chip
                        .as_ref()
                        .is_some_and(|(_, s)| s.to_lowercase().contains(&step_filter))
                    || output_chip
                        .as_ref()
                        .is_some_and(|(s, _)| s.to_lowercase().contains(&step_filter)));
            let dimmed = (filtering && !filter_hit)
                || (highlighted_var.is_some() && !var_reads && !var_writes);
            let drag_focus = focus.clone();
            let drag_label = if selected && self.draft.selection().len() > 1 {
                format!("{} 个选中的步骤", self.draft.selection().len())
            } else {
                name.clone()
            };
            let rail_color = if var_writes {
                success
            } else if var_reads {
                info
            } else {
                match rail_tone {
                    Some(ChipTone::Entry) => info.opacity(0.45),
                    Some(ChipTone::Variable) => warning.opacity(0.45),
                    _ => border,
                }
            };
            let row_border = if selected || filter_hit {
                line
            } else if var_writes {
                success.opacity(0.7)
            } else if var_reads {
                info.opacity(0.7)
            } else if is_closer {
                border.opacity(0.45)
            } else {
                border.opacity(0.8)
            };
            let card = div()
                .flex_shrink_0()
                .w_full()
                .min_w_0()
                .pl(px(16. * indentation.min(8) as f32))
                .child(
                    div()
                        .id(id.to_string())
                        .debug_selector(move || format!("workflow-step-{index}"))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .rounded(px(7.))
                        .border_1()
                        .border_color(row_border)
                        .when(is_closer, |card| {
                            card.h(px(26.)).px_2().bg(if selected {
                                list_active
                            } else {
                                secondary.opacity(0.14)
                            })
                        })
                        .when(!is_closer, |card| {
                            card.min_h(px(36.)).px_2().py(px(4.)).bg(if selected {
                                list_active
                            } else if filter_hit {
                                line.opacity(0.10)
                            } else {
                                secondary.opacity(0.30)
                            })
                        })
                        .when(
                            (rail_tone.is_some() || var_reads || var_writes) && !selected,
                            |card| card.border_l_2().border_color(rail_color),
                        )
                        .when(!step.enabled || dimmed, |card| {
                            card.opacity(if !step.enabled { 0.52 } else { 0.42 })
                        })
                        .cursor_pointer()
                        .hover(move |style| style.bg(list_hover))
                        .on_click(cx.listener(
                            move |this, event: &gpui_kit::ClickEvent, window, cx| {
                                this.focus.focus(window, cx);
                                if event.modifiers().alt && !is_closer && !this.locked() {
                                    this.select_only(id);
                                    this.command(Command::Toggle, window, cx);
                                    return;
                                }
                                if event.click_count() == 2
                                    && !event.modifiers().control
                                    && !event.modifiers().shift
                                {
                                    this.select_only(id);
                                    if !is_closer {
                                        this.open_edit(id, window, cx);
                                    }
                                } else {
                                    this.select_row(id, event.modifiers());
                                    if this.draft.selection().len() == 1 {
                                        this.inspector_mode =
                                            InspectorMode::Step(this.draft.selection()[0]);
                                    }
                                    cx.notify();
                                }
                            },
                        ))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(
                                move |this, event: &gpui_kit::MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    if !this.draft.selection().contains(&id) {
                                        this.select_only(id);
                                        this.inspector_mode = InspectorMode::Step(id);
                                    }
                                    this.open_menu(event.position, None, window, cx);
                                },
                            ),
                        )
                        .when(!locked, |row| {
                            row.on_drag(Drag::Step(id), move |_, _, window, cx| {
                                drag_focus.focus(window, cx);
                                cx.new(|_| DragLabel(drag_label.clone()))
                            })
                        })
                        .when(block_end.is_some(), |row| {
                            row.child(
                                Button::new(format!("workflow-block-fold-{id}"))
                                    .debug_selector(move || format!("workflow-fold-{index}"))
                                    .icon(
                                        Icon::new(if block_collapsed {
                                            MaterialIcon::ChevronRight
                                        } else {
                                            MaterialIcon::ExpandMore
                                        })
                                        .size(px(13.)),
                                    )
                                    .tooltip(if block_collapsed {
                                        "展开块内步骤"
                                    } else {
                                        "折叠块内步骤"
                                    })
                                    .ghost()
                                    .compact()
                                    .with_size(Size::XSmall)
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if !this.collapsed_blocks.remove(&id) {
                                            this.collapsed_blocks.insert(id);
                                        }
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(!is_closer, |row| {
                            row.child(
                                Icon::new(kind.icon())
                                    .size(px(13.))
                                    .text_color(line.opacity(0.8))
                                    .flex_shrink_0(),
                            )
                        })
                        .child(
                            div()
                                .w(px(20.))
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(muted)
                                .child(format!("{:02}", index + 1)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .max_w(px(150.))
                                .truncate()
                                .when(is_closer, |el| el.text_xs().text_color(muted))
                                .when(!is_closer, |el| el.text_sm().font_semibold())
                                .child(if is_closer {
                                    match kind {
                                        Kind::EndIf => "结束（如果）".to_owned(),
                                        Kind::EndRepeat => "结束（重复）".to_owned(),
                                        _ => name,
                                    }
                                } else {
                                    name
                                }),
                        )
                        .when(block_collapsed && collapsed_inner_count > 0, |row| {
                            row.child(render_chip(
                                ChipTone::Neutral,
                                format!("已折叠 {collapsed_inner_count} 步"),
                                cx,
                            ))
                        })
                        .when(!is_closer, |row| {
                            row.when_some(summary, |row, text| {
                                row.child(
                                    div()
                                        .flex_shrink_1()
                                        .min_w_0()
                                        .max_w(px(210.))
                                        .truncate()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(text),
                                )
                            })
                        })
                        .when_some(input_chip, |row, (tone, label)| {
                            row.child(render_chip(tone, label, cx))
                        })
                        .when_some(output_chip, |row, (label, extra)| {
                            row.child(div().flex_shrink_0().text_xs().text_color(muted).child("⇒"))
                                .child(render_chip(ChipTone::Variable, label, cx))
                                .when(extra > 0, |row| {
                                    row.child(render_chip(
                                        ChipTone::Neutral,
                                        format!("+{extra}"),
                                        cx,
                                    ))
                                })
                        })
                        .when(var_writes, |row| {
                            row.child(render_chip(ChipTone::Output, "写入", cx))
                        })
                        .when(var_reads, |row| {
                            row.child(render_chip(ChipTone::Entry, "读取", cx))
                        })
                        .when_some(delay_chip, |row, delay| {
                            row.child(render_chip(ChipTone::Neutral, delay, cx))
                        })
                        .child(div().flex_1().min_w_0())
                        .when_some(
                            state.or_else(|| (!step.enabled).then_some("已停用")),
                            |row, state| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(state),
                                )
                            },
                        )
                        .when(!is_closer && !locked, |row| {
                            row.child(
                                Button::new(format!("workflow-step-quick-edit-{id}"))
                                    .icon(Icon::new(MaterialIcon::Edit).size(px(12.)))
                                    .tooltip("宽窗编辑步骤（双击）")
                                    .accessibility_label("编辑步骤")
                                    .ghost()
                                    .compact()
                                    .with_size(Size::XSmall)
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.select_only(id);
                                        this.open_edit(id, window, cx);
                                    })),
                            )
                            .child(
                                Button::new(format!("workflow-step-quick-delete-{id}"))
                                    .icon(Icon::new(MaterialIcon::Delete).size(px(12.)))
                                    .tooltip("删除步骤")
                                    .accessibility_label("删除步骤")
                                    .ghost()
                                    .compact()
                                    .with_size(Size::XSmall)
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.select_only(id);
                                        this.command(Command::Delete, window, cx);
                                    })),
                            )
                        }),
                );
            rows = rows
                .child(self.drop_target(index, false, line, cx))
                .child(card);
        }
        rows = rows.child(self.drop_target(count, true, line, cx));
        let filter_bar = div()
            .id("workflow-step-filter-bar")
            .debug_selector(|| "workflow-step-filter-bar".into())
            .flex_shrink_0()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(border.opacity(0.6))
            .flex()
            .items_center()
            .gap_2()
            .child(
                div().w(px(210.)).child(
                    Input::new(&self.step_filter)
                        .with_size(Size::XSmall)
                        .cleanable(true)
                        .aria_label("筛选步骤"),
                ),
            )
            .when_some(highlighted_var_name, |bar, var_name| {
                bar.child(render_chip(
                    ChipTone::Variable,
                    format!("高亮变量：{var_name}"),
                    cx,
                ))
                .child(
                    Button::new("workflow-clear-var-highlight")
                        .label("清除高亮")
                        .ghost()
                        .compact()
                        .with_size(Size::XSmall)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.highlighted_variable = None;
                            cx.notify();
                        })),
                )
            })
            .child(div().flex_1().min_w_0())
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(muted)
                    .child("双击宽窗编辑 · Alt+点击启停 · 右键放入条件/循环"),
            );
        div()
            .id("workflow-procedure")
            .debug_selector(|| "workflow-procedure".into())
            .track_focus(&focus)
            .on_key_down(cx.listener(Self::procedure_key_down))
            .flex()
            .flex_col()
            .flex_1()
            .h_full()
            .min_w_0()
            .min_h_0()
            .child(self.render_source_banner(cx))
            .child(filter_bar)
            .child(rows)
            .child(self.render_result_banner(cx))
    }

    pub(super) fn render_procedure_commands(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let locked = self.locked();
        let mut commands = Toolbar::new("workflow-procedure-toolbar").with_size(Size::Small);
        for (id, command, label, available) in [
            (
                "workflow-undo",
                Command::Undo,
                "撤销",
                !self.history.is_empty(),
            ),
            (
                "workflow-redo",
                Command::Redo,
                "重做",
                !self.future.is_empty(),
            ),
        ] {
            commands = commands.child(
                Button::new(id)
                    .label(label)
                    .disabled(locked || !available)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.command(command, window, cx)),
                    ),
            );
        }
        commands
    }

    pub(super) fn step_input_badge(&self, step: &WorkflowStep) -> Option<(ChipTone, String)> {
        use nxtools_extensions::workflow::{ValueBinding, WorkflowAction, WorkflowTextSource};
        if let Some((_, binding)) = step.action.binding() {
            return Some(match binding {
                TextBinding::Input => (ChipTone::Entry, "功能输入".into()),
                TextBinding::Literal { value } => {
                    let preview: String = value
                        .chars()
                        .map(|c| if c.is_whitespace() { ' ' } else { c })
                        .take(18)
                        .collect();
                    let label = if preview.trim().is_empty() {
                        "固定文本".into()
                    } else {
                        format!("“{preview}”")
                    };
                    (ChipTone::Neutral, label)
                }
                TextBinding::Context { field } => (
                    ChipTone::Entry,
                    format!(
                        "上下文 · {}",
                        field.schema(self.role()).map_or("不适用", |s| s.label)
                    ),
                ),
                TextBinding::StepOutput { step_id, output } => (
                    ChipTone::Output,
                    format!(
                        "步骤「{}」· {}",
                        self.definition()
                            .steps
                            .iter()
                            .find(|s| s.id == *step_id)
                            .map_or("不存在", display_name),
                        super::expansion_parameters::output_label(*output)
                            .trim_end_matches(" → 变量")
                    ),
                ),
                TextBinding::Step { step_id } => (
                    ChipTone::Output,
                    self.definition()
                        .steps
                        .iter()
                        .find(|s| s.id == *step_id)
                        .map_or_else(
                            || "步骤不存在".into(),
                            |s| format!("来自「{}」", display_name(s)),
                        ),
                ),
                TextBinding::Variable { variable_id } => (
                    ChipTone::Variable,
                    self.definition()
                        .variables
                        .iter()
                        .find(|v| v.id == *variable_id)
                        .map_or_else(|| "变量不存在".into(), |v| format!("变量 · {}", v.name)),
                ),
            });
        }
        if let Some(binding) = step.action.value_binding() {
            return Some(match binding {
                ValueBinding::Literal { value } => {
                    (ChipTone::Neutral, super::variables::value_summary(value))
                }
                ValueBinding::Context { field } => (
                    ChipTone::Entry,
                    format!(
                        "上下文 · {}",
                        field.schema(self.role()).map_or("不适用", |s| s.label)
                    ),
                ),
                ValueBinding::StepOutput { step_id, output } => (
                    ChipTone::Output,
                    format!(
                        "步骤「{}」· {}",
                        self.definition()
                            .steps
                            .iter()
                            .find(|s| s.id == *step_id)
                            .map_or("不存在", display_name),
                        super::expansion_parameters::output_label(*output)
                            .trim_end_matches(" → 变量")
                    ),
                ),
                ValueBinding::Variable { variable_id } => (
                    ChipTone::Variable,
                    self.definition()
                        .variables
                        .iter()
                        .find(|v| v.id == *variable_id)
                        .map_or_else(|| "变量不存在".into(), |v| format!("变量 · {}", v.name)),
                ),
            });
        }
        match &step.action {
            WorkflowAction::Delay { milliseconds } => {
                Some((ChipTone::Neutral, format!("{milliseconds} ms")))
            }
            WorkflowAction::Repeat { count } => Some((ChipTone::Variable, format!("{count} 次"))),
            WorkflowAction::GetText { source } => Some((
                ChipTone::Entry,
                match source {
                    WorkflowTextSource::InputHistory => "选中历史文本",
                    WorkflowTextSource::CurrentClipboard => "当前系统剪贴板",
                    WorkflowTextSource::ForegroundSelection => "外部选中文本",
                }
                .into(),
            )),
            WorkflowAction::Join { variable_id, .. }
            | WorkflowAction::SetVariable { variable_id, .. }
            | WorkflowAction::IfVariable { variable_id, .. } => Some((
                ChipTone::Variable,
                self.definition()
                    .variables
                    .iter()
                    .find(|variable| variable.id == *variable_id)
                    .map_or_else(
                        || "请选择变量".into(),
                        |variable| format!("变量 · {}", variable.name),
                    ),
            )),
            _ => None,
        }
    }

    fn step_output_badge(&self, step: &WorkflowStep) -> Option<(String, usize)> {
        let first = step.outputs.first()?;
        let name = self
            .definition()
            .variables
            .iter()
            .find(|v| v.id == first.variable_id)
            .map_or_else(|| "变量不存在".to_owned(), |v| v.name.clone());
        Some((name, step.outputs.len().saturating_sub(1)))
    }

    fn drop_target(
        &self,
        index: usize,
        tail: bool,
        line: gpui_kit::Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let count = self.definition().steps.len();
        let empty = count == 0;
        let (border, secondary, foreground, muted) = {
            let theme = cx.theme();
            (
                theme.border,
                theme.secondary,
                theme.foreground,
                theme.muted_foreground,
            )
        };
        let target = div()
            .id(("workflow-insert-gap", index))
            .debug_selector(move || format!("workflow-gap-{index}"))
            .flex_shrink_0()
            .w_full()
            .when(tail, |this| {
                this.flex_1()
                    .min_h(if empty { px(96.) } else { px(36.) })
                    .mt_1()
            })
            .when(!tail, |this| this.h(px(6.)))
            .when(tail, |this| {
                this.on_click(cx.listener(|editor, _, window, cx| {
                    editor.draft.set_selection(vec![]);
                    editor.anchor = None;
                    editor.focus.focus(window, cx);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(
                        move |editor, event: &gpui_kit::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            editor.open_menu(event.position, Some(index), window, cx);
                        },
                    ),
                )
            })
            .when(empty && tail, |this| {
                this.rounded(px(8.))
                    .border_1()
                    .border_color(border)
                    .bg(secondary.opacity(0.18))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .p_4()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(foreground)
                            .child("从左侧拖入组件，或单击组件开始组合动作"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("上方已显示当前输入源及可用字段，每个步骤都会直接展示数据来源"),
                    )
            })
            .when(!empty && tail, |this| {
                this.flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(border.opacity(0.45))
                    .text_xs()
                    .text_color(muted)
                    .child("拖入组件到此处继续添加")
            });
        target.when(!self.locked(), |this| {
            this.border_t_2()
                .border_color(gpui_kit::transparent_black())
                .drag_over::<Drag>(move |style, drag, _, _| match drag {
                    Drag::Palette(_) if count >= MAX_STEPS => style,
                    _ => style
                        .border_color(line)
                        .bg(line.opacity(0.12))
                        .rounded(px(6.)),
                })
                .on_drop(cx.listener(move |editor, drag: &Drag, window, cx| {
                    editor.drop_at(*drag, index, window, cx)
                }))
        })
    }

    fn drop_at(&mut self, drag: Drag, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() || self.dialog_open {
            return;
        }
        self.focus.focus(window, cx);
        match drag {
            Drag::Palette(kind) => self.insert_kind_inline(kind, index, cx),
            Drag::Step(id) => {
                if !self.draft.selection().contains(&id) {
                    self.select_only(id);
                    cx.notify();
                }
                self.checkpoint = self.snapshot(cx);
                let changed = self.draft.move_selection(index);
                self.record_edit(changed, cx);
            }
        }
    }

    pub(super) fn select_only(&mut self, id: Uuid) {
        self.draft.set_selection(vec![id]);
        self.anchor = Some(id);
    }

    fn select_row(&mut self, id: Uuid, modifiers: Modifiers) {
        if modifiers.shift {
            let steps = &self.definition().steps;
            let from = self
                .anchor
                .and_then(|anchor| steps.iter().position(|step| step.id == anchor));
            let to = steps.iter().position(|step| step.id == id);
            if let Some((from, to)) = from.zip(to) {
                let selection = steps[from.min(to)..=from.max(to)]
                    .iter()
                    .map(|step| step.id)
                    .collect();
                self.draft.set_selection(selection);
                return;
            }
        }
        if modifiers.control {
            let mut selection = self.draft.selection().to_vec();
            if let Some(index) = selection.iter().position(|other| *other == id) {
                selection.remove(index);
            } else {
                selection.push(id);
            }
            self.draft.set_selection(selection);
            self.anchor = Some(id);
        } else {
            self.select_only(id);
        }
    }

    pub(super) fn open_edit(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((index, kind)) = self
            .definition()
            .steps
            .iter()
            .enumerate()
            .find(|(_, step)| step.id == id)
            .map(|(index, step)| (index, step.action.kind()))
        {
            self.select_only(id);
            self.inspector_mode = InspectorMode::Step(id);
            if !matches!(kind, Kind::EndIf | Kind::EndRepeat) {
                self.open_parameters(Some(id), kind, index, window, cx);
            } else {
                cx.notify();
            }
        }
    }

    pub(super) fn invoke_step_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.command(Command::Delete, window, cx);
    }

    pub(super) fn invoke_step_duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.command(Command::Duplicate, window, cx);
    }

    pub(super) fn invoke_step_toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.command(Command::Toggle, window, cx);
    }

    pub(super) fn invoke_step_move(
        &mut self,
        down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.command(Command::Move(down), window, cx);
    }

    fn procedure_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus.is_focused(window)
            || self.dialog_open
            || self.menu.is_some()
            || cx.has_active_drag()
        {
            return;
        }
        let key = &event.keystroke;
        let modifiers = key.modifiers;
        if modifiers.alt || modifiers.platform || modifiers.function {
            return;
        }
        let command = match (key.key.as_str(), modifiers.control, modifiers.shift) {
            ("enter" | "f2", false, false) => Command::Edit,
            ("delete", false, false) => Command::Delete,
            ("s", true, false) => Command::Save,
            ("i", true, false) => Command::WrapIf,
            ("r", true, false) => Command::WrapRepeat,
            ("c", true, false) => Command::Copy,
            ("x", true, false) => Command::Cut,
            ("v", true, false) => Command::Paste(None),
            ("d", true, false) => Command::Duplicate,
            ("d", true, true) => Command::Toggle,
            ("a", true, false) => Command::SelectAll,
            ("z", true, false) => Command::Undo,
            ("y", true, false) | ("z", true, true) => Command::Redo,
            ("up", true, false) => Command::Move(false),
            ("down", true, false) => Command::Move(true),
            ("menu" | "apps" | "contextmenu", false, false) | ("f10", false, true) => {
                let bounds = self.scroll.bounds();
                let selected = self.draft.selection().last().and_then(|id| {
                    self.definition()
                        .steps
                        .iter()
                        .position(|step| step.id == *id)
                });
                let position = selected
                    .and_then(|index| self.scroll.bounds_for_item(index * 2 + 1))
                    .filter(|row| bounds.contains(&row.center()))
                    .map_or(bounds.origin + point(px(8.), px(8.)), |row| {
                        point(row.origin.x + px(20.), row.origin.y + row.size.height)
                    });
                self.open_menu(position, None, window, cx);
                cx.stop_propagation();
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        self.command(command, window, cx);
    }

    fn open_menu(
        &mut self,
        position: Point<Pixels>,
        blank: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog_open {
            return;
        }
        let selected = self.draft.selection();
        let one = selected.len() == 1 && blank.is_none();
        let some = !selected.is_empty() && blank.is_none();
        let locked = self.locked();
        let count = self.definition().steps.len();
        let copied = cx
            .try_global::<Clipboard>()
            .and_then(|clipboard| clipboard.0.as_ref())
            .map_or(0, |clipboard| clipboard.steps().len());
        let first = selected
            .first()
            .and_then(|id| self.definition().steps.iter().find(|step| step.id == *id));
        let can_add_else = one
            && !locked
            && count < MAX_STEPS
            && selected
                .first()
                .and_then(|id| self.definition().steps.iter().position(|s| s.id == *id))
                .is_some_and(|idx| {
                    matches!(
                        self.definition().steps[idx].action.kind(),
                        Kind::If | Kind::IfVariable | Kind::IfValue
                    ) && self.matching_block_end(idx).is_some()
                        && !self.if_block_has_else(idx)
                });
        let can_wrap = some && !locked && count + 2 <= MAX_STEPS;
        let any_enabled = self
            .definition()
            .steps
            .iter()
            .any(|step| selected.contains(&step.id) && step.enabled);
        let focus = self.focus.clone();
        let view = cx.weak_entity();
        focus.focus(window, cx);
        let popup = PopupMenu::build(window, cx, |mut menu, _, _| {
            menu = menu.action_context(focus);
            let mut items: Vec<(&'static str, Command, bool)> = vec![
                ("编辑步骤（宽窗）", Command::Edit, one && !locked),
                ("操作帮助", Command::Help, one),
                (
                    "单步测试",
                    Command::Test,
                    one && !locked && first.is_some_and(|step| step.enabled),
                ),
            ];
            if can_add_else {
                items.push(("增加「否则」分支", Command::AddElse, true));
            }
            items.extend([
                ("放入「如果」块 (Ctrl+I)", Command::WrapIf, can_wrap),
                ("放入「重复」块 (Ctrl+R)", Command::WrapRepeat, can_wrap),
                ("复制", Command::Copy, some),
                ("剪切", Command::Cut, some && !locked),
                (
                    "粘贴",
                    Command::Paste(blank),
                    copied > 0 && !locked && count + copied <= MAX_STEPS,
                ),
                (
                    "创建副本",
                    Command::Duplicate,
                    some && !locked && count + selected.len() <= MAX_STEPS,
                ),
                (
                    "插入等待",
                    Command::Delay(blank),
                    !locked && count < MAX_STEPS,
                ),
                (
                    if any_enabled {
                        "停用 (Alt+点击)"
                    } else {
                        "启用 (Alt+点击)"
                    },
                    Command::Toggle,
                    some && !locked,
                ),
                ("删除", Command::Delete, some && !locked),
            ]);
            for (label, cmd, enabled) in items {
                let view = view.clone();
                menu = menu.item(PopupMenuItem::new(label).disabled(!enabled).on_click(
                    move |_, window, cx| {
                        let view = view.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = view.update(cx, |editor, cx| editor.command(cmd, window, cx));
                        });
                    },
                ));
            }
            menu
        });
        let dismiss = cx.subscribe_in(&popup, window, |editor, popup, _: &DismissEvent, _, cx| {
            if editor
                .menu
                .as_ref()
                .is_some_and(|menu| &menu.popup == popup)
            {
                editor.menu = None;
                cx.notify();
            }
        });
        popup.focus_handle(cx).focus(window, cx);
        self.menu = Some(ProcedureMenu {
            popup,
            position,
            _dismiss: dismiss,
        });
        cx.notify();
    }

    pub(super) fn render_procedure_menu(&self) -> Option<AnyElement> {
        self.menu.as_ref().map(|menu| {
            deferred(
                anchored()
                    .position(menu.position)
                    .snap_to_window_with_margin(px(8.))
                    .child(menu.popup.clone()),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY)
            .into_any_element()
        })
    }

    fn command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_open {
            return;
        }
        self.checkpoint = self.snapshot(cx);
        let selected = self.draft.selection();
        let single = if selected.len() == 1 {
            selected.first().copied()
        } else {
            None
        };
        self.focus.focus(window, cx);
        match command {
            Command::Copy => {
                if let Some(content) = self.draft.copy_selection() {
                    cx.set_global(Clipboard(Some(content)));
                }
            }
            Command::Help => {
                if let Some(step) =
                    single.and_then(|id| self.definition().steps.iter().find(|step| step.id == id))
                {
                    self.show_help(step.action.kind(), window, cx);
                }
            }
            Command::SelectAll => {
                let selection = self.definition().steps.iter().map(|step| step.id).collect();
                self.draft.set_selection(selection);
                cx.notify();
            }
            _ if self.locked() => {}
            Command::Edit => {
                if let Some(id) = single {
                    self.open_edit(id, window, cx);
                }
            }
            Command::Test => {
                if let Some(id) = single {
                    self.open_test(Some(id), window, cx);
                }
            }
            Command::Save => {
                self.save(cx);
            }
            Command::AddElse => {
                if let Some(idx) =
                    single.and_then(|id| self.definition().steps.iter().position(|s| s.id == id))
                    && let Some(end) = self.matching_block_end(idx)
                    && !self.if_block_has_else(idx)
                    && self.definition().steps.len() < MAX_STEPS
                {
                    let else_step = Kind::Else.fresh_for(self.role());
                    let else_id = else_step.id;
                    if self.draft.insert(end, else_step).is_ok() {
                        self.select_only(else_id);
                        self.changed(cx);
                    }
                }
            }
            Command::WrapIf => {
                self.wrap_selection_in_block(Kind::If, Kind::EndIf, cx);
            }
            Command::WrapRepeat => {
                self.wrap_selection_in_block(Kind::Repeat, Kind::EndRepeat, cx);
            }
            Command::Delay(index) => self.insert_kind_inline(
                Kind::Delay,
                index.unwrap_or_else(|| self.draft.insertion_after_selection()),
                cx,
            ),
            Command::Undo => {
                self.history_edit(false, window, cx);
            }
            Command::Redo => {
                self.history_edit(true, window, cx);
            }
            Command::Delete | Command::Toggle => {
                let changed = match command {
                    Command::Delete => self.draft.delete_selection(),
                    Command::Toggle => self.draft.toggle_selection(),
                    _ => unreachable!(),
                };
                self.record_edit(Ok(changed), cx);
            }
            Command::Cut => {
                if let Some(content) = self.draft.cut_selection() {
                    cx.set_global(Clipboard(Some(content)));
                    self.changed(cx);
                }
            }
            Command::Paste(index) => {
                let index = index.unwrap_or_else(|| self.draft.insertion_after_selection());
                let result =
                    cx.default_global::<Clipboard>()
                        .0
                        .as_mut()
                        .map_or(Ok(false), |clipboard| {
                            self.draft
                                .paste(index, clipboard)
                                .map(|ids| !ids.is_empty())
                        });
                self.record_edit(result, cx);
                self.scroll_selection();
            }
            Command::Duplicate => {
                let result = self.draft.duplicate_selection().map(|ids| !ids.is_empty());
                self.record_edit(result, cx);
                self.scroll_selection();
            }
            Command::Move(down) => {
                let steps = &self.definition().steps;
                let index = if down {
                    steps
                        .iter()
                        .rposition(|step| selected.contains(&step.id))
                        .filter(|index| index + 1 < steps.len())
                        .map(|index| index + 2)
                } else {
                    steps
                        .iter()
                        .position(|step| selected.contains(&step.id))
                        .and_then(|index| index.checked_sub(1))
                };
                if let Some(index) = index {
                    let result = self.draft.move_selection(index);
                    self.record_edit(result, cx);
                    self.scroll_selection();
                }
            }
        }
    }

    fn wrap_selection_in_block(
        &mut self,
        open_kind: Kind,
        close_kind: Kind,
        cx: &mut Context<Self>,
    ) {
        let selected = self.draft.selection();
        if selected.is_empty() || self.definition().steps.len() + 2 > MAX_STEPS {
            return;
        }
        let steps = &self.definition().steps;
        let first_idx = steps.iter().position(|s| selected.contains(&s.id));
        let last_idx = steps.iter().rposition(|s| selected.contains(&s.id));
        let (Some(first_idx), Some(last_idx)) = (first_idx, last_idx) else {
            return;
        };
        let open = open_kind.fresh_for(self.role());
        let open_id = open.id;
        let close = close_kind.fresh_for(self.role());
        if self.draft.insert(last_idx + 1, close).is_ok()
            && self.draft.insert(first_idx, open).is_ok()
        {
            self.select_only(open_id);
            self.inspector_mode = InspectorMode::Step(open_id);
            self.inline_step = None;
            self.changed(cx);
            self.scroll_selection();
        }
    }

    pub(super) fn scroll_selection(&self) {
        if let Some(index) = self
            .definition()
            .steps
            .iter()
            .rposition(|step| self.draft.selection().contains(&step.id))
        {
            self.scroll.scroll_to_item(index * 2 + 1);
        }
    }

    fn record_edit(&mut self, result: Result<bool, WorkflowEditError>, cx: &mut Context<Self>) {
        match result {
            Ok(true) => self.changed(cx),
            Ok(false) => {}
            Err(WorkflowEditError::TooManySteps) => {
                self.operation_error = Some("最多可添加 64 个步骤。".into());
                cx.notify();
            }
            Err(_) => {
                self.operation_error = Some("步骤或插入位置已经变化，请重试。".into());
                cx.notify();
            }
        }
    }
}

pub(super) fn display_name(step: &WorkflowStep) -> &str {
    if step.name.is_empty() {
        step.action.kind().label()
    } else {
        &step.name
    }
}

#[cfg(debug_assertions)]
impl WorkflowEditor {
    pub(super) fn show_visual_scene(
        &mut self,
        scene: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if scene.contains("expanded") {
            use nxtools_extensions::workflow::{
                OutputMapping, WorkflowAction, WorkflowDraft, WorkflowOutput, WorkflowTextSource,
                WorkflowValue, WorkflowVariable,
            };
            let mut definition = nxtools_extensions::workflow::WorkflowDefinition::default();
            for (name, default) in [
                ("待读文本", WorkflowValue::Text(String::new())),
                ("URL 编码结果", WorkflowValue::Text(String::new())),
                ("来源网址", WorkflowValue::Text(String::new())),
                ("错误消息", WorkflowValue::Text(String::new())),
                ("是否成功", WorkflowValue::Boolean(false)),
                ("文本列表", WorkflowValue::TextList(Vec::new())),
            ] {
                definition.variables.push(WorkflowVariable {
                    id: Uuid::new_v4(),
                    name: name.into(),
                    default,
                });
            }
            let mut get = Kind::GetText.fresh();
            get.action = WorkflowAction::GetText {
                source: WorkflowTextSource::InputHistory,
            };
            get.outputs = [
                WorkflowOutput::Content,
                WorkflowOutput::UrlEncodedContent,
                WorkflowOutput::SourceUrl,
                WorkflowOutput::ErrorMessage,
                WorkflowOutput::Success,
            ]
            .into_iter()
            .zip(&definition.variables)
            .map(|(output, variable)| OutputMapping {
                output,
                variable_id: variable.id,
            })
            .collect();
            let mut split = Kind::Split.fresh();
            split.action = WorkflowAction::Split {
                text: TextBinding::Variable {
                    variable_id: definition.variables[0].id,
                },
                separator: "\n".into(),
            };
            split.outputs.push(OutputMapping {
                output: WorkflowOutput::Items,
                variable_id: definition.variables[5].id,
            });
            let mut join = Kind::Join.fresh();
            join.action = WorkflowAction::Join {
                variable_id: definition.variables[5].id,
                separator: " · ".into(),
            };
            definition.steps = vec![
                get,
                split,
                join,
                Kind::If.fresh(),
                Kind::UrlEncode.fresh(),
                Kind::EndIf.fresh(),
                Kind::Repeat.fresh(),
                Kind::Delay.fresh(),
                Kind::EndRepeat.fresh(),
            ];
            self.draft = WorkflowDraft::new(definition);
            self.changed(cx);
            if scene.contains("outputs") {
                let first = self.definition().steps[0].id;
                self.select_only(first);
                self.inspector_mode = InspectorMode::Step(first);
            } else if scene.contains("variables") {
                self.inspector_mode = InspectorMode::Variables;
            } else {
                self.inspector_mode = InspectorMode::Entry;
            }
            if scene.contains("variable-dialog") {
                self.open_variable(Some(self.definition().variables[0].id), window, cx);
            }
            return;
        }
        let steps = &self.definition().steps;
        let Some(first) = steps.first().map(|step| step.id) else {
            return;
        };
        let second = steps.get(1).map(|step| step.id);
        if scene.contains("parameter") {
            self.select_only(first);
            let kind = if scene.contains("replace") {
                Some(Kind::Replace)
            } else if scene.contains("notify") {
                Some(Kind::Notify)
            } else if scene.contains("delay") {
                Some(Kind::Delay)
            } else {
                None
            };
            if let Some(kind) = kind {
                self.open_parameters(None, kind, self.definition().steps.len(), window, cx);
            } else {
                self.open_edit(first, window, cx);
            }
        } else if scene.contains("menu") || scene.contains("context") {
            self.select_only(first);
            cx.on_next_frame(window, |editor, window, cx| {
                let bounds = editor.scroll.bounds();
                editor.open_menu(bounds.origin + point(px(36.), px(40.)), None, window, cx);
            });
        } else if scene.contains("multi") || scene.contains("selection") {
            self.draft
                .set_selection(std::iter::once(first).chain(second).collect());
        } else if scene.contains("disabled") {
            let id = second.unwrap_or(first);
            self.select_only(id);
            self.draft.set_selection_enabled(false);
            self.changed(cx);
        } else if scene.contains("error") {
            self.select_only(first);
            if let Some(mut step) = self
                .definition()
                .steps
                .iter()
                .find(|step| step.action.binding().is_some())
                .cloned()
            {
                let id = step.id;
                if let Some(binding) = step.action.binding_mut() {
                    *binding = TextBinding::Step { step_id: id };
                    let _ = self.draft.update(step);
                    self.select_only(id);
                    self.changed(cx);
                }
            }
        } else if scene.contains("test") || scene.contains("trial") {
            self.open_test(None, window, cx);
        }
        cx.notify();
    }
}
