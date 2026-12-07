//! Add / Edit gesture dialog with Quicker-style preset tile grid, left-drag live stroke
//! drawing pad, and real keyboard shortcut capture.

use crate::icons::MaterialIcon;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, Size, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _, Toggle, ToggleGroup, ToggleVariants as _},
    dialog::{Confirm, Dialog, DialogAction, DialogClose, DialogContent, DialogFooter},
    form::{Field, Form},
    input::{Input, InputState},
    label::Label,
    switch::Switch,
    tab::{Tab, TabBar},
    tag::Tag,
};
use gpui_kit::{
    App, Context, Entity, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, SharedString,
    Window, div, prelude::*, px,
};
use nxtools_core::mouse_gestures::{
    CUSTOM_STROKE_SAMPLES, FREEFORM_PRESET_TEMPLATES, MAX_PATTERN_LEN, PRESET_GESTURE_TEMPLATES,
};
use nxtools_core::{
    GestureAction, GestureBuiltinAction, GestureWindowOperation, MouseGestureBinding,
    custom_gesture_pattern_key, custom_stroke_similarity, format_gesture_pattern_arrows,
    freeform_preset_points, is_custom_gesture_pattern, normalize_gesture_pattern,
    normalize_shortcut_key, resample_normalize_stroke, validate_gesture_pattern,
};
use std::collections::HashSet;
use uuid::Uuid;

use super::{ActionKind, BindingDraft, MouseGesturesManager};
use crate::tools::mouse_gestures::{
    preview::{binding_preview_canvas, gesture_preview_canvas, live_pad_stroke_canvas},
    recognizer::StrokeRecorder,
};

const QUICK_SHORTCUTS: [(&str, &str, &[&str], &str); 8] = [
    ("Alt+Left", "后退", &["Alt"], "Left"),
    ("Alt+Right", "前进", &["Alt"], "Right"),
    ("Ctrl+W", "关闭标签页", &["Ctrl"], "W"),
    ("Ctrl+Shift+T", "恢复标签页", &["Ctrl", "Shift"], "T"),
    ("Ctrl+T", "新建标签页", &["Ctrl"], "T"),
    ("F5", "刷新页面", &[], "F5"),
    ("Ctrl+=", "放大页面", &["Ctrl"], "="),
    ("Ctrl+-", "缩小页面", &["Ctrl"], "-"),
];

pub(super) fn capture_keystroke_to_shortcut(event: &KeyDownEvent) -> Option<(Vec<String>, String)> {
    let raw_key = event.keystroke.key.trim();
    if raw_key.is_empty() {
        return None;
    }
    let lower = raw_key.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "control" | "ctrl" | "shift" | "alt" | "option" | "platform" | "meta" | "super" | "win"
    ) {
        return None;
    }
    // GPUI Windows maps VK_BROWSER_BACK to "back" and VK_BACK to "backspace".
    let key = if lower == "back" {
        "BrowserBack".to_owned()
    } else {
        normalize_shortcut_key(raw_key)?
    };
    let mods = event.keystroke.modifiers;
    let mut modifiers = Vec::new();
    if mods.control {
        modifiers.push("Ctrl".to_owned());
    }
    if mods.alt {
        modifiers.push("Alt".to_owned());
    }
    if mods.shift {
        modifiers.push("Shift".to_owned());
    }
    if mods.platform {
        modifiers.push("Win".to_owned());
    }
    if key == "Escape" && modifiers.is_empty() {
        return None;
    }
    Some((modifiers, key))
}

impl MouseGesturesManager {
    pub(super) fn open_binding_dialog(
        &mut self,
        existing: Option<MouseGestureBinding>,
        scene_process: Option<String>,
        is_existing_app_override: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.draft.is_some() && window.has_active_dialog(cx) {
            return;
        }
        let is_editing = existing.is_some();
        let (
            editing_id,
            enabled,
            pattern,
            custom_mode,
            custom_points,
            name,
            kind,
            shortcut_modifiers,
            shortcut_key,
            window_op,
            builtin,
            target,
        ) = if let Some(binding) = existing {
            let is_custom = binding.is_custom_stroke();
            let (kind, modifiers, key, window_op, builtin, target) = match &binding.action {
                GestureAction::Shortcut { modifiers, key, .. } => (
                    ActionKind::Shortcut,
                    modifiers.clone(),
                    key.clone(),
                    GestureWindowOperation::ToggleMaximize,
                    GestureBuiltinAction::OpenClipboard,
                    String::new(),
                ),
                GestureAction::WindowOperation { operation } => (
                    ActionKind::WindowOperation,
                    vec!["Ctrl".into()],
                    "W".into(),
                    *operation,
                    GestureBuiltinAction::OpenClipboard,
                    String::new(),
                ),
                GestureAction::Builtin { action } => (
                    ActionKind::Builtin,
                    vec!["Ctrl".into()],
                    "W".into(),
                    GestureWindowOperation::ToggleMaximize,
                    *action,
                    String::new(),
                ),
                GestureAction::OpenTarget { target } => (
                    ActionKind::OpenTarget,
                    vec!["Ctrl".into()],
                    "W".into(),
                    GestureWindowOperation::ToggleMaximize,
                    GestureBuiltinAction::OpenClipboard,
                    target.clone(),
                ),
            };
            (
                Some(binding.id),
                binding.enabled,
                binding.pattern,
                is_custom,
                binding.custom_points,
                binding.name,
                kind,
                modifiers,
                key,
                window_op,
                builtin,
                target,
            )
        } else {
            (
                None,
                true,
                String::new(),
                false,
                Vec::new(),
                String::new(),
                ActionKind::Shortcut,
                vec!["Ctrl".into()],
                "W".into(),
                GestureWindowOperation::ToggleMaximize,
                GestureBuiltinAction::OpenClipboard,
                String::new(),
            )
        };

        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如：关闭标签页、后退、打开剪贴板")
                .default_value(name)
        });
        let target_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 C:\\Tools\\app.exe 或 https://example.com")
                .default_value(target)
        });
        let hotkey_focus = cx.focus_handle();

        let dialog_id = Uuid::new_v4();
        self.draft = Some(BindingDraft {
            dialog_id,
            scene_process,
            is_existing_app_override,
            editing_id,
            enabled,
            pattern,
            custom_mode,
            custom_points,
            pattern_tab: 0,
            redrawing_pattern: !is_editing,
            recorder: StrokeRecorder::default(),
            pad_origin: None,
            name_input,
            kind,
            shortcut_modifiers,
            shortcut_key,
            hotkey_focus,
            capturing_hotkey: false,
            window_op,
            builtin_action: builtin,
            target_input,
        });
        self.error = None;
        self.set_owner_recording(true, cx);

        let view = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            window.open_dialog(cx, move |dialog, window, cx| {
                let dialog = dialog.bg(crate::theme::overlay_background(cx));
                let Some(view) = view.upgrade() else {
                    return dialog;
                };
                let manager = view.read(cx);
                let Some(draft) = manager
                    .draft
                    .as_ref()
                    .filter(|draft| draft.dialog_id == dialog_id)
                else {
                    return dialog;
                };
                manager.build_binding_dialog(dialog, draft, &view, window, cx)
            });
        });
        cx.notify();
    }

    fn build_binding_dialog(
        &self,
        dialog: Dialog,
        draft: &BindingDraft,
        view: &Entity<Self>,
        window: &Window,
        cx: &App,
    ) -> Dialog {
        let busy = self.pending_save.is_some();
        let dialog_id = draft.dialog_id;
        let title = match (&draft.scene_process, draft.editing_id.is_some()) {
            (Some(app), true) => format!("覆盖 {app}.exe 的手势动作"),
            (Some(app), false) => format!("为 {app}.exe 添加手势"),
            (None, true) => "编辑手势动作".into(),
            (None, false) => "添加手势".into(),
        };

        let used_patterns: HashSet<String> = self
            .owner
            .upgrade()
            .map(|owner| {
                let settings = owner.read(cx).settings();
                let list = match &draft.scene_process {
                    Some(proc_name) => settings
                        .find_app_profile(proc_name)
                        .map(|p| p.bindings.as_slice())
                        .unwrap_or(&[]),
                    None => settings.bindings.as_slice(),
                };
                list.iter()
                    .filter(|b| Some(b.id) != draft.editing_id)
                    .map(|b| b.pattern.clone())
                    .collect()
            })
            .unwrap_or_default();

        let pattern_section = if !draft.redrawing_pattern {
            self.build_compact_pattern_header(draft, view, busy, cx)
        } else {
            self.build_pattern_picker_section(draft, &used_patterns, view, busy, cx)
        };

        let kinds = [
            ("mg-kind-shortcut", "快捷键", ActionKind::Shortcut),
            ("mg-kind-window", "窗口操作", ActionKind::WindowOperation),
            ("mg-kind-builtin", "内置功能", ActionKind::Builtin),
            ("mg-kind-open", "打开目标", ActionKind::OpenTarget),
        ];
        let kind_view = view.downgrade();
        let current_kind = draft.kind;
        let kind_selector = ToggleGroup::new("mouse-gestures-action-kind")
            .segmented()
            .single()
            .outline()
            .with_size(Size::Small)
            .disabled(busy)
            .children(kinds.map(|(id, label, kind)| {
                Toggle::new(id).label(label).checked(kind == current_kind)
            }))
            .on_click(move |next, _, cx| {
                if let Some((_, _, selected)) =
                    kinds.iter().zip(next).find_map(|(item, &checked)| {
                        (checked && item.2 != current_kind).then_some(*item)
                    })
                {
                    let _ = kind_view.update(cx, |this, cx| {
                        if let Some(d) = this.draft.as_mut().filter(|d| d.dialog_id == dialog_id) {
                            d.kind = selected;
                            d.capturing_hotkey = false;
                            this.error = None;
                            cx.notify();
                        }
                    });
                }
            });

        let mut form = Form::vertical()
            .with_size(Size::Medium)
            .child(
                Field::new()
                    .label("手势轨迹")
                    .required(true)
                    .child(pattern_section),
            )
            .child(
                Field::new().label("操作名称").required(true).child(
                    Input::new(&draft.name_input)
                        .aria_label("手势名称")
                        .with_size(Size::Medium)
                        .disabled(busy),
                ),
            );

        if draft.scene_process.is_some() {
            let toggle_view = view.downgrade();
            form = form.child(
                Field::new().label("在本软件中生效").child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Switch::new("mouse-gestures-dialog-app-enabled")
                                .with_size(Size::Small)
                                .accessibility_label("在此软件启用此手势")
                                .checked(draft.enabled)
                                .disabled(busy)
                                .on_change(move |checked, _, cx| {
                                    let checked = *checked;
                                    let _ = toggle_view.update(cx, |this, cx| {
                                        if let Some(d) =
                                            this.draft.as_mut().filter(|d| d.dialog_id == dialog_id)
                                        {
                                            d.enabled = checked;
                                            cx.notify();
                                        }
                                    });
                                }),
                        )
                        .child(
                            Label::new(if draft.enabled {
                                "使用下方动作覆盖全局默认"
                            } else {
                                "在此软件中屏蔽该手势（不触发全局默认）"
                            })
                            .text_xs()
                            .text_color(cx.theme().muted_foreground),
                        ),
                ),
            );
        }

        let copy_view = view.downgrade();
        let mut action_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(kind_selector.into_any_element());
        let mut copy_paste_group = div().flex().items_center().gap_1().flex_shrink_0().child(
            Button::new("mouse-gestures-dialog-copy-action")
                .icon(Icon::new(MaterialIcon::ContentCopy).size(px(12.0)))
                .label("复制动作")
                .outline()
                .with_size(Size::Small)
                .disabled(busy)
                .on_click(move |_, _, cx| {
                    let _ = copy_view.update(cx, |this, cx| {
                        this.copy_draft_action(dialog_id, cx);
                    });
                }),
        );
        if let Some((copied_name, _)) = &self.copied_action {
            let paste_view = view.downgrade();
            let trimmed = copied_name.trim();
            let paste_label = if trimmed.is_empty() {
                "粘贴动作".to_owned()
            } else {
                let mut chars = trimmed.chars();
                let short: String = chars.by_ref().take(6).collect();
                if chars.next().is_some() {
                    format!("粘贴：{short}…")
                } else {
                    format!("粘贴：{short}")
                }
            };
            let paste_tooltip = if trimmed.is_empty() {
                "粘贴已复制的动作".to_owned()
            } else {
                format!("粘贴动作：{trimmed}")
            };
            copy_paste_group = copy_paste_group.child(
                Button::new("mouse-gestures-dialog-paste-action")
                    .icon(Icon::new(MaterialIcon::ContentPaste).size(px(12.0)))
                    .label(paste_label)
                    .tooltip(paste_tooltip)
                    .outline()
                    .with_size(Size::Small)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        let _ = paste_view.update(cx, |this, cx| {
                            this.paste_copied_action_into_draft(dialog_id, window, cx);
                        });
                    }),
            );
        }
        action_row = action_row.child(copy_paste_group);

        form = form.child(Field::new().label("执行操作").child(action_row));

        match draft.kind {
            ActionKind::Shortcut => {
                form = form.child(self.build_shortcut_capture_field(draft, view, busy, window, cx));
            }
            ActionKind::WindowOperation => {
                let ops = [
                    (
                        "mg-win-max",
                        "最大化/还原",
                        GestureWindowOperation::ToggleMaximize,
                    ),
                    ("mg-win-min", "最小化", GestureWindowOperation::Minimize),
                    ("mg-win-close", "关闭窗口", GestureWindowOperation::Close),
                    (
                        "mg-win-top",
                        "切换置顶",
                        GestureWindowOperation::ToggleTopmost,
                    ),
                ];
                let op_view = view.downgrade();
                let current_op = draft.window_op;
                let op_selector = ToggleGroup::new("mouse-gestures-win-op")
                    .segmented()
                    .single()
                    .outline()
                    .with_size(Size::Small)
                    .disabled(busy)
                    .children(ops.map(|(id, label, op)| {
                        Toggle::new(id).label(label).checked(op == current_op)
                    }))
                    .on_click(move |next, window, cx| {
                        if let Some((_, _, selected)) =
                            ops.iter().zip(next).find_map(|(item, &checked)| {
                                (checked && item.2 != current_op).then_some(*item)
                            })
                        {
                            let _ = op_view.update(cx, |this, cx| {
                                if let Some(d) =
                                    this.draft.as_mut().filter(|d| d.dialog_id == dialog_id)
                                {
                                    d.window_op = selected;
                                    if d.name_input.read(cx).value().trim().is_empty() {
                                        let name_input = d.name_input.clone();
                                        let label = selected.label().to_owned();
                                        window.defer(cx, move |window, cx| {
                                            name_input.update(cx, |input, cx| {
                                                input.set_value(label, window, cx);
                                            });
                                        });
                                    }
                                    cx.notify();
                                }
                            });
                        }
                    });
                form = form.child(
                    Field::new()
                        .label("窗口操作")
                        .description("作用于鼠标按下时命中的目标窗口")
                        .child(op_selector.into_any_element()),
                );
            }
            ActionKind::Builtin => {
                let builtins = [
                    (
                        "mg-builtin-clip",
                        "剪贴板",
                        GestureBuiltinAction::OpenClipboard,
                    ),
                    (
                        "mg-builtin-ql",
                        "速启",
                        GestureBuiltinAction::OpenQuickLaunch,
                    ),
                    (
                        "mg-builtin-main",
                        "主窗口",
                        GestureBuiltinAction::OpenMainWindow,
                    ),
                ];
                let builtin_view = view.downgrade();
                let current_builtin = draft.builtin_action;
                let builtin_selector = ToggleGroup::new("mouse-gestures-builtin-action")
                    .segmented()
                    .single()
                    .outline()
                    .with_size(Size::Small)
                    .disabled(busy)
                    .children(builtins.map(|(id, label, action)| {
                        Toggle::new(id)
                            .label(label)
                            .checked(action == current_builtin)
                    }))
                    .on_click(move |next, window, cx| {
                        if let Some((_, _, selected)) =
                            builtins.iter().zip(next).find_map(|(item, &checked)| {
                                (checked && item.2 != current_builtin).then_some(*item)
                            })
                        {
                            let _ = builtin_view.update(cx, |this, cx| {
                                if let Some(d) =
                                    this.draft.as_mut().filter(|d| d.dialog_id == dialog_id)
                                {
                                    d.builtin_action = selected;
                                    if d.name_input.read(cx).value().trim().is_empty() {
                                        let name_input = d.name_input.clone();
                                        let label = selected.label().to_owned();
                                        window.defer(cx, move |window, cx| {
                                            name_input.update(cx, |input, cx| {
                                                input.set_value(label, window, cx);
                                            });
                                        });
                                    }
                                    cx.notify();
                                }
                            });
                        }
                    });
                form = form.child(
                    Field::new()
                        .label("NxTools 内置入口")
                        .child(builtin_selector.into_any_element()),
                );
            }
            ActionKind::OpenTarget => {
                form = form.child(
                    Field::new().label("目标路径或网址").required(true).child(
                        Input::new(&draft.target_input)
                            .aria_label("打开目标")
                            .with_size(Size::Medium)
                            .disabled(busy),
                    ),
                );
            }
        }

        let mut body = div().w_full().min_w_0().flex().flex_col().gap_2();
        if let Some(error) = &self.error {
            body = body.child(Alert::error("mouse-gestures-dialog-error", error.clone()).small());
        }
        body = body.child(form);

        let mut footer = DialogFooter::new();
        if let (Some(proc_name), true) =
            (draft.scene_process.clone(), draft.is_existing_app_override)
        {
            let revert_pattern = draft.pattern.clone();
            let revert_view = view.downgrade();
            footer = footer.child(
                Button::new("mouse-gestures-dialog-revert-global")
                    .label("还原继承全局")
                    .outline()
                    .with_size(Size::Medium)
                    .disabled(busy)
                    .on_click(move |_, _, cx| {
                        let proc_name = proc_name.clone();
                        let revert_pattern = revert_pattern.clone();
                        let _ = revert_view.update(cx, |this, cx| {
                            this.revert_app_override(&proc_name, &revert_pattern, cx);
                        });
                    }),
            );
        }
        footer = footer
            .child(DialogClose::new().trigger(|button| {
                button
                    .label("取消")
                    .outline()
                    .with_size(Size::Medium)
                    .disabled(busy)
            }))
            .child(
                DialogAction::new().child(
                    Button::new("mouse-gestures-dialog-submit")
                        .label("保存")
                        .primary()
                        .with_size(Size::Medium)
                        .disabled(busy)
                        .on_click(|event, window, cx| {
                            if event.is_keyboard() {
                                window.dispatch_action(Box::new(Confirm { secondary: false }), cx);
                            }
                        }),
                ),
            );

        let submit_view = view.downgrade();
        let cancel_view = view.downgrade();
        let close_view = view.downgrade();
        dialog
            .title(title)
            .w(px(540.0))
            .close_button(false)
            .overlay_closable(false)
            .keyboard(!busy && !draft.capturing_hotkey)
            .child(DialogContent::new().child(body))
            .footer(footer)
            .on_ok(move |_, window, cx| {
                let submit_view = submit_view.clone();
                window.defer(cx, move |_, cx| {
                    let _ = submit_view.update(cx, |this, cx| this.submit_draft(dialog_id, cx));
                });
                false
            })
            .on_cancel(move |_, _, cx| {
                cancel_view
                    .upgrade()
                    .is_none_or(|view| view.read(cx).pending_save.is_none())
            })
            .on_close(move |_, _, cx| {
                let close_view = close_view.clone();
                cx.defer(move |cx| {
                    let _ = close_view.update(cx, |this, cx| {
                        if this
                            .draft
                            .as_ref()
                            .is_some_and(|draft| draft.dialog_id == dialog_id)
                            && this.pending_save.is_none()
                        {
                            this.draft = None;
                            this.error = None;
                            this.set_owner_recording(false, cx);
                            cx.notify();
                        }
                    });
                });
            })
    }

    fn build_compact_pattern_header(
        &self,
        draft: &BindingDraft,
        view: &Entity<Self>,
        busy: bool,
        cx: &App,
    ) -> gpui_kit::AnyElement {
        let dialog_id = draft.dialog_id;
        let redraw_view = view.downgrade();
        div()
            .w_full()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .size(px(64.0))
                    .rounded(cx.theme().radius_tokens().md)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary.opacity(0.28))
                    .child(binding_preview_canvas(
                        draft.pattern.clone(),
                        draft.custom_points.clone(),
                        cx.theme().primary,
                        3.0,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        Tag::primary()
                            .small()
                            .child(format_gesture_pattern_arrows(&draft.pattern)),
                    )
                    .when(draft.scene_process.is_none(), |col| {
                        col.child(
                            Button::new("mouse-gestures-dialog-redraw")
                                .label("重绘 / 更换手势轨迹")
                                .outline()
                                .with_size(Size::XSmall)
                                .disabled(busy)
                                .on_click(move |_, _, cx| {
                                    let _ = redraw_view.update(cx, |this, cx| {
                                        if let Some(d) =
                                            this.draft.as_mut().filter(|d| d.dialog_id == dialog_id)
                                        {
                                            d.redrawing_pattern = true;
                                            d.pattern_tab = 1;
                                            cx.notify();
                                        }
                                    });
                                }),
                        )
                    }),
            )
            .into_any_element()
    }

    fn build_pattern_picker_section(
        &self,
        draft: &BindingDraft,
        used_patterns: &HashSet<String>,
        view: &Entity<Self>,
        busy: bool,
        cx: &App,
    ) -> gpui_kit::AnyElement {
        let dialog_id = draft.dialog_id;
        let tab_view = view.downgrade();
        let tabs = TabBar::new("mouse-gestures-pattern-mode-tabs")
            .segmented()
            .with_size(Size::XSmall)
            .selected_index(draft.pattern_tab)
            .on_click(move |index: &usize, _, cx| {
                let index = *index;
                let _ = tab_view.update(cx, |this, cx| {
                    if let Some(d) = this.draft.as_mut().filter(|d| d.dialog_id == dialog_id) {
                        d.pattern_tab = index;
                        cx.notify();
                    }
                });
            })
            .child(Tab::new().label("预定义手势"))
            .child(Tab::new().label("左键手绘录制"));

        let content = if draft.pattern_tab == 0 {
            let mut grid = div().w_full().flex().flex_wrap().gap_1p5();
            for preset in PRESET_GESTURE_TEMPLATES {
                let selected = !draft.custom_mode && draft.pattern == preset.pattern;
                let taken = used_patterns.contains(preset.pattern);
                let pick_view = view.downgrade();
                let preset_pattern = preset.pattern;
                let stroke_color = if selected {
                    cx.theme().primary
                } else if taken {
                    cx.theme().muted_foreground.opacity(0.38)
                } else {
                    cx.theme().foreground.opacity(0.78)
                };
                grid = grid.child(
                    div()
                        .id(SharedString::from(format!(
                            "mouse-gestures-preset-{preset_pattern}"
                        )))
                        .w(px(74.0))
                        .h(px(66.0))
                        .p_1()
                        .rounded(cx.theme().radius_tokens().md)
                        .border_1()
                        .border_color(if selected {
                            cx.theme().primary
                        } else {
                            cx.theme().border.opacity(0.55)
                        })
                        .bg(if selected {
                            cx.theme().primary.opacity(0.12)
                        } else {
                            cx.theme().secondary.opacity(0.22)
                        })
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_0p5()
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            if busy {
                                return;
                            }
                            let _ = pick_view.update(cx, |this, cx| {
                                if let Some(d) =
                                    this.draft.as_mut().filter(|d| d.dialog_id == dialog_id)
                                {
                                    d.custom_mode = false;
                                    d.custom_points.clear();
                                    d.pattern = preset_pattern.to_owned();
                                    this.error = None;
                                    cx.notify();
                                }
                            });
                        })
                        .child(div().size(px(38.0)).child(gesture_preview_canvas(
                            preset_pattern.to_owned(),
                            stroke_color,
                            2.5,
                        )))
                        .child(
                            Label::new(if taken {
                                format!("{}·已用", preset.label)
                            } else {
                                preset.label.to_owned()
                            })
                            .text_xs()
                            .text_color(if selected {
                                cx.theme().primary
                            } else {
                                cx.theme().muted_foreground
                            })
                            .truncate(),
                        ),
                );
            }

            let mut freeform_grid = div().w_full().flex().flex_wrap().gap_1p5();
            for preset in FREEFORM_PRESET_TEMPLATES {
                let pts = freeform_preset_points(preset.key);
                let selected = draft.custom_mode && draft.custom_points == pts;
                let pick_view = view.downgrade();
                let preset_pts = pts.clone();
                let stroke_color = if selected {
                    cx.theme().primary
                } else {
                    cx.theme().foreground.opacity(0.78)
                };
                freeform_grid = freeform_grid.child(
                    div()
                        .id(SharedString::from(format!(
                            "mouse-gestures-freeform-preset-{}",
                            preset.key
                        )))
                        .w(px(74.0))
                        .h(px(66.0))
                        .p_1()
                        .rounded(cx.theme().radius_tokens().md)
                        .border_1()
                        .border_color(if selected {
                            cx.theme().primary
                        } else {
                            cx.theme().border.opacity(0.55)
                        })
                        .bg(if selected {
                            cx.theme().primary.opacity(0.12)
                        } else {
                            cx.theme().secondary.opacity(0.22)
                        })
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_0p5()
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            if busy {
                                return;
                            }
                            let pts_clone = preset_pts.clone();
                            let _ = pick_view.update(cx, |this, cx| {
                                if let Some(d) =
                                    this.draft.as_mut().filter(|d| d.dialog_id == dialog_id)
                                {
                                    d.custom_mode = true;
                                    d.custom_points = pts_clone.clone();
                                    if !is_custom_gesture_pattern(&d.pattern) {
                                        d.pattern = custom_gesture_pattern_key(
                                            d.editing_id.unwrap_or(d.dialog_id),
                                        );
                                    }
                                    this.error = None;
                                    cx.notify();
                                }
                            });
                        })
                        .child(div().size(px(38.0)).child(binding_preview_canvas(
                            String::new(),
                            pts,
                            stroke_color,
                            2.5,
                        )))
                        .child(
                            Label::new(preset.label)
                                .text_xs()
                                .text_color(if selected {
                                    cx.theme().primary
                                } else {
                                    cx.theme().muted_foreground
                                })
                                .truncate(),
                        ),
                );
            }

            div()
                .id("mouse-gestures-preset-scroll")
                .w_full()
                .max_h(px(168.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2()
                .child(grid)
                .child(
                    Label::new("自由形状预设（斜线 / V / Z / C / O，也可切到「左键手绘录制」画任意自定义图形）")
                        .text_xs()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(freeform_grid)
                .into_any_element()
        } else {
            self.build_left_drag_recorder(draft, view, busy, cx)
        };

        let mut header_row = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(tabs);
        if draft.pattern_tab == 1 {
            let mode_view = view.downgrade();
            let current_custom_mode = draft.custom_mode;
            let mode_items = [
                ("mg-draw-directional", "四方向折线", false),
                ("mg-draw-freeform", "自由自定义图形", true),
            ];
            header_row = header_row.child(
                ToggleGroup::new("mouse-gestures-draw-mode")
                    .segmented()
                    .single()
                    .outline()
                    .with_size(Size::XSmall)
                    .disabled(busy)
                    .children(mode_items.map(|(id, label, is_custom)| {
                        Toggle::new(id)
                            .label(label)
                            .checked(is_custom == current_custom_mode)
                    }))
                    .on_click(move |next, _, cx| {
                        if let Some((_, _, selected_custom)) =
                            mode_items.iter().zip(next).find_map(|(item, &checked)| {
                                (checked && item.2 != current_custom_mode).then_some(*item)
                            })
                        {
                            let _ = mode_view.update(cx, |this, cx| {
                                if let Some(d) =
                                    this.draft.as_mut().filter(|d| d.dialog_id == dialog_id)
                                {
                                    d.custom_mode = selected_custom;
                                    if selected_custom {
                                        if d.custom_points.is_empty()
                                            && let Some(pts) =
                                                resample_normalize_stroke(d.recorder.raw_points())
                                        {
                                            d.custom_points = pts;
                                        }
                                        if !is_custom_gesture_pattern(&d.pattern) {
                                            d.pattern = custom_gesture_pattern_key(
                                                d.editing_id.unwrap_or(d.dialog_id),
                                            );
                                        }
                                    } else if is_custom_gesture_pattern(&d.pattern) {
                                        d.pattern.clear();
                                    }
                                    this.error = None;
                                    cx.notify();
                                }
                            });
                        }
                    }),
            );
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(header_row)
            .child(content)
            .into_any_element()
    }

    fn build_left_drag_recorder(
        &self,
        draft: &BindingDraft,
        view: &Entity<Self>,
        busy: bool,
        cx: &App,
    ) -> gpui_kit::AnyElement {
        let dialog_id = draft.dialog_id;
        let (threshold, segment) = self
            .owner
            .upgrade()
            .map(|owner| {
                let settings = owner.read(cx).settings();
                (settings.threshold_dip as f32, settings.segment_dip as f32)
            })
            .unwrap_or((16.0, 28.0));

        let active_pattern = if draft.custom_mode {
            draft.pattern.clone()
        } else if draft.recorder.is_active() && !draft.recorder.pattern().is_empty() {
            draft.recorder.pattern().to_owned()
        } else {
            draft.pattern.clone()
        };
        let active_custom_points = if draft.custom_mode {
            if draft.recorder.is_active() {
                resample_normalize_stroke(draft.recorder.raw_points())
                    .unwrap_or_else(|| draft.custom_points.clone())
            } else {
                draft.custom_points.clone()
            }
        } else {
            Vec::new()
        };
        let has_preview = if draft.custom_mode {
            active_custom_points.len() >= 2
        } else {
            !active_pattern.is_empty() && !is_custom_gesture_pattern(&active_pattern)
        };
        let pattern_active = draft.recorder.is_active();
        let pad_points: Vec<(f32, f32)> = if let Some((ox, oy)) = draft.pad_origin {
            draft
                .recorder
                .raw_points()
                .iter()
                .map(|&(x, y)| (x - ox, y - oy))
                .collect()
        } else {
            Vec::new()
        };

        let pad_view_down = view.downgrade();
        let pad_view_move = view.downgrade();
        let pad_view_up = view.downgrade();
        let pad_view_up_out = view.downgrade();
        let origin_view = view.downgrade();

        let drawing_pad = div()
            .id("mouse-gestures-recorder-pad")
            .debug_selector(|| "mouse-gestures-recorder-pad".into())
            .flex_1()
            .h(px(92.0))
            .relative()
            .overflow_hidden()
            .rounded(cx.theme().radius_tokens().md)
            .border_1()
            .border_color(if pattern_active {
                cx.theme().primary
            } else {
                cx.theme().border
            })
            .bg(if pattern_active {
                cx.theme().primary.opacity(0.08)
            } else {
                cx.theme().secondary.opacity(0.32)
            })
            .child(
                gpui_kit::canvas(
                    move |bounds, _, cx| {
                        let ox = f32::from(bounds.origin.x);
                        let oy = f32::from(bounds.origin.y);
                        let _ = origin_view.update(cx, |this, _| {
                            if let Some(d) =
                                this.draft.as_mut().filter(|d| d.dialog_id == dialog_id)
                            {
                                d.pad_origin = Some((ox, oy));
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .size_full()
                .absolute()
                .inset_0(),
            )
            .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, cx| {
                if busy {
                    return;
                }
                let pos = event.position;
                let _ = pad_view_down.update(cx, |this, cx| {
                    if let Some(d) = this.draft.as_mut().filter(|d| d.dialog_id == dialog_id) {
                        d.recorder.begin(f32::from(pos.x), f32::from(pos.y));
                        cx.notify();
                    }
                });
            })
            .on_mouse_move(move |event: &MouseMoveEvent, _, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                let pos = event.position;
                let _ = pad_view_move.update(cx, |this, cx| {
                    if let Some(d) = this.draft.as_mut().filter(|d| d.dialog_id == dialog_id)
                        && d.recorder.move_to(
                            f32::from(pos.x),
                            f32::from(pos.y),
                            threshold,
                            segment,
                        )
                    {
                        cx.notify();
                    }
                });
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                let _ = pad_view_up.update(cx, |this, cx| {
                    if let Some(d) = this.draft.as_mut().filter(|d| d.dialog_id == dialog_id) {
                        let raw_snapshot = d.recorder.raw_points().to_vec();
                        let recorded = d.recorder.finish();
                        if d.custom_mode {
                            if let Some(pts) = resample_normalize_stroke(&raw_snapshot) {
                                d.custom_points = pts;
                                if !is_custom_gesture_pattern(&d.pattern) {
                                    d.pattern = custom_gesture_pattern_key(
                                        d.editing_id.unwrap_or(d.dialog_id),
                                    );
                                }
                                this.error = None;
                            }
                        } else if let Some(recorded) = recorded {
                            d.custom_points.clear();
                            d.pattern = recorded;
                            this.error = None;
                        }
                        cx.notify();
                    }
                });
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                let _ = pad_view_up_out.update(cx, |this, cx| {
                    if let Some(d) = this.draft.as_mut().filter(|d| d.dialog_id == dialog_id) {
                        let raw_snapshot = d.recorder.raw_points().to_vec();
                        let recorded = d.recorder.finish();
                        if d.custom_mode {
                            if let Some(pts) = resample_normalize_stroke(&raw_snapshot) {
                                d.custom_points = pts;
                                if !is_custom_gesture_pattern(&d.pattern) {
                                    d.pattern = custom_gesture_pattern_key(
                                        d.editing_id.unwrap_or(d.dialog_id),
                                    );
                                }
                                this.error = None;
                            }
                        } else if let Some(recorded) = recorded {
                            d.custom_points.clear();
                            d.pattern = recorded;
                            this.error = None;
                        }
                        cx.notify();
                    }
                });
            })
            .child(if pad_points.len() >= 2 {
                div()
                    .absolute()
                    .inset_0()
                    .child(live_pad_stroke_canvas(pad_points, cx.theme().primary, 3.5))
                    .into_any_element()
            } else {
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_3()
                    .child(
                        Label::new(if draft.custom_mode {
                            "按住鼠标左键绘制任意单笔自定义图形（斜线/弧线/字母/圆圈均可）"
                        } else {
                            "按住鼠标左键在此区域划动录制四方向折线"
                        })
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_normal(),
                    )
                    .into_any_element()
            });

        let preview_box = div()
            .w(px(96.0))
            .h(px(92.0))
            .p_1p5()
            .rounded(cx.theme().radius_tokens().md)
            .border_1()
            .border_color(cx.theme().border.opacity(0.65))
            .bg(cx.theme().secondary.opacity(0.2))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(div().size(px(58.0)).child(if !has_preview {
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Label::new("预览")
                            .text_xs()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .into_any_element()
            } else {
                binding_preview_canvas(
                    active_pattern.clone(),
                    active_custom_points,
                    cx.theme().primary,
                    3.0,
                )
            }))
            .child(
                Label::new(if !has_preview {
                    "未识别".to_owned()
                } else if draft.custom_mode {
                    "自由手势".to_owned()
                } else {
                    format_gesture_pattern_arrows(&active_pattern)
                })
                .text_xs()
                .font_semibold()
                .text_color(if !has_preview {
                    cx.theme().muted_foreground
                } else {
                    cx.theme().primary
                }),
            );

        let dir_buttons = [('U', "↑"), ('D', "↓"), ('L', "←"), ('R', "→")];
        let mut dir_bar = div().flex().items_center().gap_1p5().flex_wrap();
        for (ch, arrow) in dir_buttons {
            let can_append = draft.pattern.len() < MAX_PATTERN_LEN && !draft.pattern.ends_with(ch);
            let btn_view = view.downgrade();
            dir_bar = dir_bar.child(
                Button::new(SharedString::from(format!("mouse-gestures-dir-{ch}")))
                    .label(arrow)
                    .outline()
                    .with_size(Size::XSmall)
                    .disabled(busy || !can_append)
                    .on_click(move |_, _, cx| {
                        let _ = btn_view.update(cx, |this, cx| {
                            if let Some(d) =
                                this.draft.as_mut().filter(|d| d.dialog_id == dialog_id)
                                && d.pattern.len() < MAX_PATTERN_LEN
                                && !d.pattern.ends_with(ch)
                            {
                                d.pattern.push(ch);
                                this.error = None;
                                cx.notify();
                            }
                        });
                    }),
            );
        }
        let back_view = view.downgrade();
        let clear_view = view.downgrade();
        dir_bar = dir_bar
            .child(
                Button::new("mouse-gestures-dir-backspace")
                    .label("退格")
                    .outline()
                    .with_size(Size::XSmall)
                    .disabled(busy || draft.pattern.is_empty())
                    .on_click(move |_, _, cx| {
                        let _ = back_view.update(cx, |this, cx| {
                            if let Some(d) =
                                this.draft.as_mut().filter(|d| d.dialog_id == dialog_id)
                            {
                                d.pattern.pop();
                                cx.notify();
                            }
                        });
                    }),
            )
            .child(
                Button::new("mouse-gestures-dir-clear")
                    .label("清空")
                    .outline()
                    .with_size(Size::XSmall)
                    .disabled(busy || draft.pattern.is_empty())
                    .on_click(move |_, _, cx| {
                        let _ = clear_view.update(cx, |this, cx| {
                            if let Some(d) =
                                this.draft.as_mut().filter(|d| d.dialog_id == dialog_id)
                            {
                                d.recorder.cancel();
                                d.pattern.clear();
                                cx.notify();
                            }
                        });
                    }),
            );

        let mut footer_bar = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_2();
        if !draft.custom_mode {
            footer_bar = footer_bar.child(dir_bar);
        } else {
            let clear_custom_view = view.downgrade();
            footer_bar = footer_bar
                .child(
                    Label::new("松开后自动提取 32 点标准化轮廓，支持任意单笔手势")
                        .text_xs()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    Button::new("mouse-gestures-custom-clear")
                        .label("清空重画")
                        .outline()
                        .with_size(Size::XSmall)
                        .disabled(busy || draft.custom_points.is_empty())
                        .on_click(move |_, _, cx| {
                            let _ = clear_custom_view.update(cx, |this, cx| {
                                if let Some(d) =
                                    this.draft.as_mut().filter(|d| d.dialog_id == dialog_id)
                                {
                                    d.recorder.cancel();
                                    d.custom_points.clear();
                                    cx.notify();
                                }
                            });
                        }),
                );
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_stretch()
                    .gap_2()
                    .child(drawing_pad)
                    .child(preview_box),
            )
            .child(footer_bar)
            .into_any_element()
    }

    fn build_shortcut_capture_field(
        &self,
        draft: &BindingDraft,
        view: &Entity<Self>,
        busy: bool,
        window: &Window,
        cx: &App,
    ) -> Field {
        let dialog_id = draft.dialog_id;
        let is_focused = draft.hotkey_focus.is_focused(window);
        let capturing = draft.capturing_hotkey || is_focused;
        let focus_handle = draft.hotkey_focus.clone();
        let click_focus = focus_handle.clone();
        let click_view = view.downgrade();
        let key_view = view.downgrade();
        let clear_view = view.downgrade();

        let display_shortcut = if draft.shortcut_key.is_empty() {
            String::new()
        } else {
            GestureAction::Shortcut {
                modifiers: draft.shortcut_modifiers.clone(),
                key: draft.shortcut_key.clone(),
                display: String::new(),
            }
            .summary()
        };

        let capture_box = div()
            .id("mouse-gestures-hotkey-capture")
            .debug_selector(|| "mouse-gestures-hotkey-capture".into())
            .track_focus(&focus_handle)
            .flex_1()
            .h(px(36.0))
            .px_3()
            .rounded(cx.theme().radius_tokens().md)
            .border_1()
            .border_color(if capturing {
                cx.theme().primary
            } else {
                cx.theme().border
            })
            .bg(if capturing {
                cx.theme().primary.opacity(0.08)
            } else {
                cx.theme().background
            })
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                if busy {
                    return;
                }
                click_focus.focus(window, cx);
                let _ = click_view.update(cx, |this, cx| {
                    if let Some(d) = this.draft.as_mut().filter(|d| d.dialog_id == dialog_id) {
                        d.capturing_hotkey = true;
                        cx.notify();
                    }
                });
            })
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if busy {
                    return;
                }
                if event.keystroke.key.eq_ignore_ascii_case("escape")
                    && !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.shift
                {
                    cx.stop_propagation();
                    let _ = key_view.update(cx, |this, cx| {
                        if let Some(d) = this.draft.as_mut().filter(|d| d.dialog_id == dialog_id) {
                            d.capturing_hotkey = false;
                            cx.notify();
                        }
                    });
                    return;
                }
                if let Some((mods, key)) = capture_keystroke_to_shortcut(event) {
                    cx.stop_propagation();
                    let _ = key_view.update(cx, |this, cx| {
                        if let Some(d) = this.draft.as_mut().filter(|d| d.dialog_id == dialog_id) {
                            d.shortcut_modifiers = mods;
                            d.shortcut_key = key;
                            d.capturing_hotkey = false;
                            this.error = None;
                            cx.notify();
                        }
                    });
                }
            })
            .child(if display_shortcut.is_empty() {
                Label::new("点击此处后直接按下组合键（如 Ctrl+W、Alt+Left）")
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .children(
                        draft
                            .shortcut_modifiers
                            .iter()
                            .cloned()
                            .chain(std::iter::once(draft.shortcut_key.clone()))
                            .map(|part| Tag::secondary().small().child(part)),
                    )
                    .into_any_element()
            })
            .child(
                Label::new(if capturing {
                    "请按下快捷键…"
                } else {
                    "点击录制"
                })
                .text_xs()
                .text_color(if capturing {
                    cx.theme().primary
                } else {
                    cx.theme().muted_foreground
                }),
            );

        let mut quick_row = div().w_full().flex().items_center().gap_1().flex_wrap();
        for (label, suggested_name, mods, key) in QUICK_SHORTCUTS {
            let quick_view = view.downgrade();
            quick_row = quick_row.child(
                Button::new(SharedString::from(format!("mg-quick-key-{label}")))
                    .label(label)
                    .outline()
                    .with_size(Size::XSmall)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        let _ = quick_view.update(cx, |this, cx| {
                            if let Some(d) =
                                this.draft.as_mut().filter(|d| d.dialog_id == dialog_id)
                            {
                                d.shortcut_modifiers =
                                    mods.iter().map(|s| (*s).to_owned()).collect();
                                d.shortcut_key = key.to_owned();
                                d.capturing_hotkey = false;
                                if d.name_input.read(cx).value().trim().is_empty() {
                                    let name_input = d.name_input.clone();
                                    let suggested = suggested_name.to_owned();
                                    window.defer(cx, move |window, cx| {
                                        name_input.update(cx, |input, cx| {
                                            input.set_value(suggested, window, cx);
                                        });
                                    });
                                }
                                this.error = None;
                                cx.notify();
                            }
                        });
                    }),
            );
        }

        Field::new()
            .label("快捷键组合")
            .required(true)
            .description("点击上方录入框后直接按键盘组合键即可捕获，也可点选下方常用快捷键")
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(capture_box)
                            .child(
                                Button::new("mouse-gestures-hotkey-clear")
                                    .label("清空")
                                    .outline()
                                    .with_size(Size::Small)
                                    .disabled(busy || draft.shortcut_key.is_empty())
                                    .on_click(move |_, _, cx| {
                                        let _ = clear_view.update(cx, |this, cx| {
                                            if let Some(d) = this
                                                .draft
                                                .as_mut()
                                                .filter(|d| d.dialog_id == dialog_id)
                                            {
                                                d.shortcut_modifiers.clear();
                                                d.shortcut_key.clear();
                                                cx.notify();
                                            }
                                        });
                                    }),
                            ),
                    )
                    .child(quick_row),
            )
    }

    pub(super) fn submit_draft(&mut self, dialog_id: Uuid, cx: &mut Context<Self>) {
        if self.pending_save.is_some() {
            return;
        }
        let Some(draft) = self
            .draft
            .clone()
            .filter(|draft| draft.dialog_id == dialog_id)
        else {
            return;
        };
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let binding_id = draft.editing_id.unwrap_or_else(Uuid::new_v4);
        let (normalized_pattern, custom_points) = if draft.custom_mode {
            if draft.custom_points.len() != CUSTOM_STROKE_SAMPLES {
                self.error = Some(
                    "请在手绘区绘制一个完整的自由手势图形，或从「预定义手势」中选择自由形状。"
                        .into(),
                );
                cx.notify();
                return;
            }
            let key = if is_custom_gesture_pattern(&draft.pattern) {
                normalize_gesture_pattern(&draft.pattern)
            } else {
                custom_gesture_pattern_key(binding_id)
            };
            (key, draft.custom_points.clone())
        } else {
            match validate_gesture_pattern(&draft.pattern) {
                Ok(pattern) => (normalize_gesture_pattern(&pattern), Vec::new()),
                Err(message) => {
                    self.error = Some(message);
                    cx.notify();
                    return;
                }
            }
        };
        let name = draft.name_input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.error = Some("请为该手势填写操作名称。".into());
            cx.notify();
            return;
        }
        let action = match draft.kind {
            ActionKind::Shortcut => {
                let mods: Vec<&str> = draft
                    .shortcut_modifiers
                    .iter()
                    .map(String::as_str)
                    .collect();
                GestureAction::shortcut(&mods, &draft.shortcut_key)
            }
            ActionKind::WindowOperation => GestureAction::WindowOperation {
                operation: draft.window_op,
            },
            ActionKind::Builtin => GestureAction::Builtin {
                action: draft.builtin_action,
            },
            ActionKind::OpenTarget => GestureAction::OpenTarget {
                target: draft.target_input.read(cx).value().trim().to_owned(),
            },
        };
        if let Err(message) = action.validate() {
            self.error = Some(message);
            cx.notify();
            return;
        }

        let mut next = owner.read(cx).settings().clone();
        if let Some(proc_name) = &draft.scene_process {
            let Some(profile) = next
                .app_profiles
                .iter_mut()
                .find(|profile| profile.process_name == *proc_name)
            else {
                self.error = Some("目标应用场景已不存在。".into());
                cx.notify();
                return;
            };
            if !draft.custom_mode
                && profile
                    .bindings
                    .iter()
                    .any(|b| b.pattern == normalized_pattern && Some(b.id) != draft.editing_id)
            {
                self.error = Some(format!(
                    "手势 {} 在本软件中已配置覆盖，请直接编辑对应卡片。",
                    format_gesture_pattern_arrows(&normalized_pattern)
                ));
                cx.notify();
                return;
            }
            let binding = MouseGestureBinding {
                id: binding_id,
                enabled: draft.enabled,
                pattern: normalized_pattern.clone(),
                name,
                action,
                custom_points,
            };
            if let Some(existing) = profile
                .bindings
                .iter_mut()
                .find(|item| item.pattern == normalized_pattern || item.id == binding.id)
            {
                *existing = binding;
            } else {
                profile.bindings.push(binding);
            }
        } else {
            if !draft.custom_mode
                && next
                    .bindings
                    .iter()
                    .any(|b| b.pattern == normalized_pattern && Some(b.id) != draft.editing_id)
            {
                self.error = Some(format!(
                    "手势 {} 已被其他规则占用，请换一个方向组合。",
                    format_gesture_pattern_arrows(&normalized_pattern)
                ));
                cx.notify();
                return;
            }
            if draft.custom_mode
                && let Some(similar) = next.bindings.iter().find(|b| {
                    b.is_custom_stroke()
                        && Some(b.id) != draft.editing_id
                        && custom_stroke_similarity(&b.custom_points, &custom_points) >= 0.94
                })
            {
                self.error = Some(format!(
                    "该自由手势与已有规则「{}」过于相似，请换一个更有区分度的图形。",
                    similar.name
                ));
                cx.notify();
                return;
            }
            let binding = MouseGestureBinding {
                id: binding_id,
                enabled: draft.enabled,
                pattern: normalized_pattern,
                name,
                action,
                custom_points,
            };
            if let Some(existing) = next.bindings.iter_mut().find(|item| item.id == binding.id) {
                *existing = binding;
            } else {
                next.bindings.push(binding);
            }
        }

        let correlation = Uuid::new_v4();
        self.pending_save = Some(correlation);
        self.error = None;
        cx.defer(move |cx| {
            owner.update(cx, |app, cx| app.save_settings(next, correlation, cx));
        });
        cx.notify();
    }

    pub(super) fn copy_draft_action(&mut self, dialog_id: Uuid, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.as_ref().filter(|d| d.dialog_id == dialog_id) else {
            return;
        };
        let name = draft.name_input.read(cx).value().trim().to_owned();
        let action = match draft.kind {
            ActionKind::Shortcut => {
                let mods: Vec<&str> = draft
                    .shortcut_modifiers
                    .iter()
                    .map(String::as_str)
                    .collect();
                GestureAction::shortcut(&mods, &draft.shortcut_key)
            }
            ActionKind::WindowOperation => GestureAction::WindowOperation {
                operation: draft.window_op,
            },
            ActionKind::Builtin => GestureAction::Builtin {
                action: draft.builtin_action,
            },
            ActionKind::OpenTarget => GestureAction::OpenTarget {
                target: draft.target_input.read(cx).value().trim().to_owned(),
            },
        };
        self.copied_action = Some((name, action));
        cx.notify();
    }

    pub(super) fn paste_copied_action_into_draft(
        &mut self,
        dialog_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((copied_name, copied_action)) = self.copied_action.clone() else {
            return;
        };
        let Some(draft) = self.draft.as_mut().filter(|d| d.dialog_id == dialog_id) else {
            return;
        };
        match copied_action {
            GestureAction::Shortcut { modifiers, key, .. } => {
                draft.kind = ActionKind::Shortcut;
                draft.shortcut_modifiers = modifiers;
                draft.shortcut_key = key;
                draft.capturing_hotkey = false;
            }
            GestureAction::WindowOperation { operation } => {
                draft.kind = ActionKind::WindowOperation;
                draft.window_op = operation;
            }
            GestureAction::Builtin { action } => {
                draft.kind = ActionKind::Builtin;
                draft.builtin_action = action;
            }
            GestureAction::OpenTarget { target } => {
                draft.kind = ActionKind::OpenTarget;
                let target_input = draft.target_input.clone();
                window.defer(cx, move |window, cx| {
                    target_input.update(cx, |input, cx| input.set_value(target, window, cx));
                });
            }
        }
        if draft.name_input.read(cx).value().trim().is_empty() && !copied_name.is_empty() {
            let name_input = draft.name_input.clone();
            window.defer(cx, move |window, cx| {
                name_input.update(cx, |input, cx| input.set_value(copied_name, window, cx));
            });
        }
        self.error = None;
        cx.notify();
    }

    pub(super) fn revert_app_override(
        &mut self,
        proc_name: &str,
        pattern: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        if self.pending_save.is_some() {
            return;
        }
        let mut next = owner.read(cx).settings().clone();
        if let Some(profile) = next
            .app_profiles
            .iter_mut()
            .find(|profile| profile.process_name == proc_name)
        {
            profile.bindings.retain(|item| item.pattern != pattern);
        }
        let correlation = Uuid::new_v4();
        self.pending_save = Some(correlation);
        self.error = None;
        cx.defer(move |cx| {
            owner.update(cx, |app, cx| app.save_settings(next, correlation, cx));
        });
        cx.notify();
    }
}
