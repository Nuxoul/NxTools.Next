//! Quicker-inspired management surface hosted inside the Mouse Gestures FeatureSettingsWindow:
//! - Tab 0 ("手势管理"): Left per-app scene rail + right visual vector arrow-polyline card grid.
//! - Tab 1 ("手势设置"): Trigger button, live track & hint placement, stroke width & sensitivity.

use crate::icons::MaterialIcon;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, Size, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariants as _, Toggle, ToggleGroup, ToggleVariants as _},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
    input::{Input, InputEvent, InputState},
    label::Label,
    list::ListItem,
    switch::Switch,
    tab::{Tab, TabBar},
    tag::Tag,
};
use gpui_kit::{
    App, Context, Entity, FocusHandle, IntoElement, MouseButton, Render, SharedString,
    Subscription, WeakEntity, Window, div, prelude::*, px,
};
use nxtools_core::mouse_gestures::{
    MAX_SEGMENT_DIP, MAX_STROKE_WIDTH, MAX_THRESHOLD_DIP, MIN_SEGMENT_DIP, MIN_STROKE_WIDTH,
    MIN_THRESHOLD_DIP,
};
use nxtools_core::{
    AppGestureProfile, GestureAction, GestureBuiltinAction, GestureTriggerButton,
    GestureWindowOperation, MouseGestureBinding, MouseGesturesSettings,
    format_gesture_pattern_arrows, normalize_excluded_process,
};
use uuid::Uuid;

use super::{
    application::MouseGesturesApplication,
    preview::{binding_preview_canvas, parse_hex_hsla},
    recognizer::StrokeRecorder,
};

const BLACKLIST_QUICK_APPS: [&str; 6] = [
    "msedge.exe",
    "chrome.exe",
    "firefox.exe",
    "blender.exe",
    "acad.exe",
    "photoshop.exe",
];

const VALID_STROKE_SWATCHES: [(&str, &str, &str); 6] = [
    ("mg-valid-blue", "主题蓝", "#2563EB"),
    ("mg-valid-emerald", "翠绿", "#10B981"),
    ("mg-valid-amber", "琥珀橙", "#F59E0B"),
    ("mg-valid-rose", "玫瑰红", "#E11D48"),
    ("mg-valid-violet", "紫罗兰", "#7C3AED"),
    ("mg-valid-white", "亮白", "#F8FAFC"),
];

const INVALID_STROKE_SWATCHES: [(&str, &str, &str); 4] = [
    ("mg-invalid-gray", "中性灰", "#9CA3AF"),
    ("mg-invalid-coral", "淡珊瑚", "#F87171"),
    ("mg-invalid-amber", "淡琥珀", "#FBBF24"),
    ("mg-invalid-slate", "深灰蓝", "#64748B"),
];

mod dialog;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ActionKind {
    Shortcut,
    WindowOperation,
    Builtin,
    OpenTarget,
}

#[derive(Clone)]
pub(super) struct BindingDraft {
    pub dialog_id: Uuid,
    pub scene_process: Option<String>,
    pub is_existing_app_override: bool,
    pub editing_id: Option<Uuid>,
    pub enabled: bool,
    pub pattern: String,
    pub custom_mode: bool,
    pub custom_points: Vec<[i16; 2]>,
    pub pattern_tab: usize,
    pub redrawing_pattern: bool,
    pub recorder: StrokeRecorder,
    pub pad_origin: Option<(f32, f32)>,
    pub name_input: Entity<InputState>,
    pub kind: ActionKind,
    pub shortcut_modifiers: Vec<String>,
    pub shortcut_key: String,
    pub hotkey_focus: FocusHandle,
    pub capturing_hotkey: bool,
    pub window_op: GestureWindowOperation,
    pub builtin_action: GestureBuiltinAction,
    pub target_input: Entity<InputState>,
}

pub(crate) struct MouseGesturesManager {
    owner: WeakEntity<MouseGesturesApplication>,
    tab: usize,
    /// `None` = Global default scene; `Some(normalized_process)` = Per-app scene.
    selected_scene: Option<String>,
    scene_input: Option<Entity<InputState>>,
    _scene_input_subscription: Option<Subscription>,
    blacklist_input: Option<Entity<InputState>>,
    _blacklist_input_subscription: Option<Subscription>,
    copied_action: Option<(String, GestureAction)>,
    draft: Option<BindingDraft>,
    pending_save: Option<Uuid>,
    error: Option<String>,
    close_dialog_requested: bool,
    _subscription: Subscription,
}

impl MouseGesturesManager {
    pub(crate) fn new(owner: Entity<MouseGesturesApplication>, cx: &mut Context<Self>) -> Self {
        let view = cx.weak_entity();
        let subscription = cx.observe(&owner, move |_, _, cx| {
            let view = view.clone();
            cx.defer(move |cx| {
                let _ = view.update(cx, |this, cx| {
                    this.reconcile(cx);
                    cx.notify();
                });
            });
        });
        Self {
            owner: owner.downgrade(),
            tab: 0,
            selected_scene: None,
            scene_input: None,
            _scene_input_subscription: None,
            blacklist_input: None,
            _blacklist_input_subscription: None,
            copied_action: None,
            draft: None,
            pending_save: None,
            error: None,
            close_dialog_requested: false,
            _subscription: subscription,
        }
    }

    fn submit_blacklist_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(blacklist_input) = self.blacklist_input.clone() else {
            return;
        };
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        if owner.read(cx).busy() || owner.read(cx).picking_window() || self.pending_save.is_some() {
            return;
        }
        let raw = blacklist_input.read(cx).value().to_string();
        let normalized = match normalize_excluded_process(&raw) {
            Ok(name) => name,
            Err(message) => {
                self.error = Some(message);
                cx.notify();
                return;
            }
        };
        self.error = None;
        window.defer(cx, move |window, cx| {
            blacklist_input.update(cx, |input, cx| input.set_value(String::new(), window, cx));
        });
        self.add_process_to_blacklist(normalized, cx);
    }

    fn add_process_to_blacklist(&mut self, normalized: String, cx: &mut Context<Self>) {
        self.mutate_settings(
            move |settings| {
                if let Some(profile) = settings
                    .app_profiles
                    .iter_mut()
                    .find(|p| p.process_name == normalized)
                {
                    profile.disabled = true;
                } else {
                    settings.app_profiles.push(AppGestureProfile {
                        process_name: normalized,
                        disabled: true,
                        bindings: Vec::new(),
                    });
                }
            },
            cx,
        );
    }

    fn remove_process_from_blacklist(&mut self, normalized: String, cx: &mut Context<Self>) {
        self.mutate_settings(
            move |settings| {
                settings
                    .excluded_processes
                    .retain(|item| item != &normalized);
                if let Some(pos) = settings
                    .app_profiles
                    .iter()
                    .position(|p| p.process_name == normalized)
                {
                    if settings.app_profiles[pos].bindings.is_empty() {
                        settings.app_profiles.remove(pos);
                    } else {
                        settings.app_profiles[pos].disabled = false;
                    }
                }
            },
            cx,
        );
    }

    fn submit_scene_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scene_input) = self.scene_input.clone() else {
            return;
        };
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        if owner.read(cx).busy() || owner.read(cx).picking_window() || self.pending_save.is_some() {
            return;
        }
        let raw = scene_input.read(cx).value().to_string();
        let normalized = match normalize_excluded_process(&raw) {
            Ok(name) => name,
            Err(message) => {
                self.error = Some(message);
                cx.notify();
                return;
            }
        };
        if owner
            .read(cx)
            .settings()
            .find_app_profile(&normalized)
            .is_some()
        {
            self.selected_scene = Some(normalized);
            self.error = None;
            window.defer(cx, move |window, cx| {
                scene_input.update(cx, |input, cx| input.set_value(String::new(), window, cx));
            });
            cx.notify();
            return;
        }
        self.selected_scene = Some(normalized.clone());
        self.error = None;
        window.defer(cx, move |window, cx| {
            scene_input.update(cx, |input, cx| input.set_value(String::new(), window, cx));
        });
        self.mutate_settings(
            move |settings| {
                settings.app_profiles.push(AppGestureProfile {
                    process_name: normalized,
                    disabled: false,
                    bindings: Vec::new(),
                });
            },
            cx,
        );
    }

    fn reconcile(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.upgrade() else {
            self.pending_save = None;
            return;
        };
        if let Some(pending) = self.pending_save
            && let Some((completed, success)) = owner.read(cx).last_edit()
            && completed == pending
        {
            self.pending_save = None;
            if success {
                self.error = None;
                if self.draft.is_some() {
                    self.close_dialog_requested = true;
                }
            } else if let Some(err) = owner.read(cx).error() {
                self.error = Some(err.to_owned());
            }
        }
        let is_busy = owner.read(cx).busy();
        if !is_busy && self.pending_save.is_none() {
            if let Some(app_name) = owner.read(cx).last_picked_app().map(str::to_owned) {
                if self.tab == 0 {
                    self.selected_scene = Some(app_name);
                }
                let clear_owner = owner.downgrade();
                cx.defer(move |cx| {
                    let _ = clear_owner.update(cx, |app, _| {
                        let _ = app.take_last_picked_app();
                    });
                });
            }
            if let Some(selected) = &self.selected_scene
                && owner
                    .read(cx)
                    .settings()
                    .find_app_profile(selected)
                    .is_none()
            {
                self.selected_scene = None;
            }
        }
    }

    pub(super) fn set_owner_recording(&self, recording: bool, cx: &mut Context<Self>) {
        let owner = self.owner.clone();
        cx.defer(move |cx| {
            let _ = owner.update(cx, |app, cx| app.set_recording(recording, cx));
        });
    }

    fn mutate_settings(
        &mut self,
        mutate: impl FnOnce(&mut MouseGesturesSettings) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        if owner.read(cx).busy() || self.pending_save.is_some() {
            return;
        }
        let mut next = owner.read(cx).settings().clone();
        mutate(&mut next);
        let correlation = Uuid::new_v4();
        self.pending_save = Some(correlation);
        self.error = None;
        cx.defer(move |cx| {
            owner.update(cx, |app, cx| app.save_settings(next, correlation, cx));
        });
        cx.notify();
    }

    fn render_manage_tab(
        &mut self,
        owner: &Entity<MouseGesturesApplication>,
        settings: &MouseGesturesSettings,
        busy: bool,
        picking: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let scene_input = self.scene_input.as_ref().expect("scene input").clone();
        let pick_owner = owner.downgrade();

        let mut scene_list = div().w_full().flex().flex_col().gap_1();
        let is_global_selected = self.selected_scene.is_none();
        scene_list = scene_list.child(
            ListItem::new("mouse-gestures-scene-global")
                .debug_selector(|| "mouse-gestures-scene-global".into())
                .accessibility_label("全局默认手势场景")
                .w_full()
                .px_2p5()
                .py_1p5()
                .rounded(cx.theme().radius_tokens().md)
                .border_1()
                .border_color(if is_global_selected {
                    cx.theme().primary
                } else {
                    cx.theme().border.opacity(0.35)
                })
                .bg(if is_global_selected {
                    cx.theme().primary.opacity(0.12)
                } else {
                    cx.theme().secondary.opacity(0.16)
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.selected_scene = None;
                        this.error = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(Label::new("全局默认").text_xs().font_semibold().text_color(
                            if is_global_selected {
                                cx.theme().primary
                            } else {
                                cx.theme().foreground
                            },
                        ))
                        .child(
                            Tag::secondary()
                                .xsmall()
                                .child(format!("{}", settings.bindings.len())),
                        ),
                ),
        );

        for profile in &settings.app_profiles {
            let proc_name = profile.process_name.clone();
            let select_name = proc_name.clone();
            let remove_name = proc_name.clone();
            let remove_owner = owner.downgrade();
            let selected = self.selected_scene.as_deref() == Some(proc_name.as_str());
            let badge = if profile.disabled {
                Tag::danger().xsmall().child("禁用")
            } else if !profile.bindings.is_empty() {
                Tag::primary()
                    .xsmall()
                    .child(format!("覆盖 {}", profile.bindings.len()))
            } else {
                Tag::secondary().xsmall().child("继承")
            };

            scene_list = scene_list.child(
                ListItem::new(SharedString::from(format!(
                    "mouse-gestures-scene-{proc_name}"
                )))
                .accessibility_label(format!("应用场景 {proc_name}"))
                .w_full()
                .px_2p5()
                .py_1p5()
                .rounded(cx.theme().radius_tokens().md)
                .border_1()
                .border_color(if selected {
                    cx.theme().primary
                } else {
                    cx.theme().border.opacity(0.35)
                })
                .bg(if selected {
                    cx.theme().primary.opacity(0.12)
                } else {
                    cx.theme().secondary.opacity(0.12)
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.selected_scene = Some(select_name.clone());
                        this.error = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(
                            div().flex_1().min_w_0().overflow_hidden().child(
                                Label::new(format!("{proc_name}.exe"))
                                    .text_xs()
                                    .font_medium()
                                    .truncate(),
                            ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .flex_shrink_0()
                                .child(badge)
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "mouse-gestures-scene-remove-{proc_name}"
                                    )))
                                    .icon(Icon::new(MaterialIcon::Close).size(px(11.0)))
                                    .accessibility_label(format!("移除应用场景 {proc_name}"))
                                    .ghost()
                                    .with_size(Size::XSmall)
                                    .disabled(busy)
                                    .on_click(
                                        move |_, _, cx| {
                                            cx.stop_propagation();
                                            let remove_name = remove_name.clone();
                                            let remove_owner = remove_owner.clone();
                                            cx.defer(move |cx| {
                                                let _ = remove_owner.update(cx, |app, cx| {
                                                    app.remove_app_profile(&remove_name, cx);
                                                });
                                            });
                                        },
                                    ),
                                ),
                        ),
                ),
            );
        }

        let left_rail = div()
            .id("mouse-gestures-scene-rail")
            .debug_selector(|| "mouse-gestures-scene-rail".into())
            .w(px(204.0))
            .flex_shrink_0()
            .p_2p5()
            .rounded(cx.theme().radius_tokens().lg)
            .border_1()
            .border_color(cx.theme().border.opacity(0.55))
            .bg(cx.theme().secondary.opacity(0.18))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(Label::new("应用场景").text_xs().font_semibold())
                    .child(
                        Button::new("mouse-gestures-scene-pick")
                            .label(if picking {
                                "取消拾取"
                            } else {
                                "点选窗口"
                            })
                            .outline()
                            .with_size(Size::XSmall)
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                let source = window.window_handle();
                                let hwnd =
                                    crate::ui::native_window_handle(window).unwrap_or_default();
                                let pick_owner = pick_owner.clone();
                                cx.defer(move |cx| {
                                    let _ = pick_owner.update(cx, |app, cx| {
                                        app.start_scene_window_pick(source, hwnd, false, cx);
                                    });
                                });
                            }),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&scene_input)
                                .aria_label("添加应用场景进程名")
                                .with_size(Size::XSmall)
                                .disabled(busy || picking),
                        ),
                    )
                    .child(
                        Button::new("mouse-gestures-scene-add")
                            .label("添加")
                            .outline()
                            .with_size(Size::XSmall)
                            .disabled(busy || picking)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_scene_input(window, cx);
                            })),
                    ),
            )
            .child(scene_list);

        let right_pane = if let Some(selected_proc) = self.selected_scene.clone() {
            self.render_app_scene_grid(&selected_proc, settings, busy, cx)
        } else {
            self.render_global_grid(settings, busy, cx)
        };

        div()
            .w_full()
            .min_w_0()
            .flex()
            .items_start()
            .gap_3()
            .child(left_rail)
            .child(div().flex_1().min_w_0().child(right_pane))
            .into_any_element()
    }

    fn render_global_grid(
        &self,
        settings: &MouseGesturesSettings,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        if settings.bindings.is_empty() {
            return Empty::new()
                .py_6()
                .px_4()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border.opacity(0.45))
                .header(
                    EmptyHeader::new()
                        .media(
                            EmptyMedia::new()
                                .with_variant(EmptyMediaVariant::Icon)
                                .child(Icon::new(MaterialIcon::OpenInFull).size(px(20.0))),
                        )
                        .title(EmptyTitle::new().child("还没有全局手势"))
                        .description(EmptyDescription::new().child(
                            "点击右上角「添加手势」选择预定义图形或左键手绘，或点击「恢复默认」。",
                        )),
                )
                .into_any_element();
        }

        let mut grid = div()
            .id("mouse-gestures-card-grid")
            .debug_selector(|| "mouse-gestures-card-grid".into())
            .w_full()
            .flex()
            .flex_wrap()
            .items_start()
            .gap_2p5();

        for binding in &settings.bindings {
            let binding_id = binding.id;
            let edit_binding = binding.clone();
            let arrows = format_gesture_pattern_arrows(&binding.pattern);
            let summary = binding.action.summary();
            let stroke_color = if binding.enabled {
                cx.theme().primary
            } else {
                cx.theme().muted_foreground.opacity(0.45)
            };

            grid = grid.child(
                ListItem::new(SharedString::from(format!(
                    "mouse-gesture-rule-{binding_id}"
                )))
                .accessibility_label(format!("手势规则：{}", binding.name))
                .w(px(152.0))
                .h(px(154.0))
                .p_2()
                .rounded(cx.theme().radius_tokens().lg)
                .border_1()
                .border_color(if binding.enabled {
                    cx.theme().border.opacity(0.65)
                } else {
                    cx.theme().border.opacity(0.35)
                })
                .bg(if binding.enabled {
                    cx.theme().secondary.opacity(0.24)
                } else {
                    cx.theme().secondary.opacity(0.10)
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.open_binding_dialog(
                            Some(edit_binding.clone()),
                            None,
                            false,
                            window,
                            cx,
                        );
                    }),
                )
                .child(
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_1()
                                .child(
                                    div().flex_1().min_w_0().overflow_hidden().child(
                                        Label::new(arrows)
                                            .text_xs()
                                            .font_semibold()
                                            .text_color(if binding.enabled {
                                                cx.theme().primary
                                            } else {
                                                cx.theme().muted_foreground
                                            })
                                            .truncate(),
                                    ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_0p5()
                                        .flex_shrink_0()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .child(
                                            Switch::new(SharedString::from(format!(
                                                "mouse-gesture-toggle-{binding_id}"
                                            )))
                                            .with_size(Size::XSmall)
                                            .accessibility_label("启用此手势")
                                            .checked(binding.enabled)
                                            .disabled(busy)
                                            .on_change(cx.listener(
                                                move |this, requested: &bool, _, cx| {
                                                    let requested = *requested;
                                                    this.mutate_settings(
                                                        move |settings| {
                                                            if let Some(item) = settings
                                                                .bindings
                                                                .iter_mut()
                                                                .find(|item| item.id == binding_id)
                                                            {
                                                                item.enabled = requested;
                                                            }
                                                        },
                                                        cx,
                                                    );
                                                },
                                            )),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "mouse-gesture-delete-{binding_id}"
                                            )))
                                            .icon(Icon::new(MaterialIcon::Close).size(px(12.0)))
                                            .tooltip("删除规则")
                                            .accessibility_label("删除规则")
                                            .ghost()
                                            .with_size(Size::XSmall)
                                            .disabled(busy)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.mutate_settings(
                                                    move |settings| {
                                                        settings
                                                            .bindings
                                                            .retain(|item| item.id != binding_id);
                                                    },
                                                    cx,
                                                );
                                            })),
                                        ),
                                ),
                        )
                        .child(div().size(px(58.0)).child(binding_preview_canvas(
                            binding.pattern.clone(),
                            binding.custom_points.clone(),
                            stroke_color,
                            3.0,
                        )))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .items_center()
                                .child(
                                    div().w_full().min_w_0().overflow_hidden().child(
                                        Label::new(binding.name.clone())
                                            .text_xs()
                                            .font_semibold()
                                            .truncate(),
                                    ),
                                )
                                .child(
                                    div().w_full().min_w_0().overflow_hidden().child(
                                        Label::new(summary)
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .truncate(),
                                    ),
                                ),
                        ),
                ),
            );
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                Label::new("点击手势卡片即可编辑动作或更换轨迹；蓝线表示已启用，灰线表示已停用。可在左侧添加软件单独覆盖或禁用。")
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .whitespace_normal(),
            )
            .child(grid)
            .into_any_element()
    }

    fn render_app_scene_grid(
        &self,
        proc_name: &str,
        settings: &MouseGesturesSettings,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let Some(profile) = settings.find_app_profile(proc_name) else {
            return div().into_any_element();
        };
        let proc_for_toggle = proc_name.to_owned();
        let header_bar = div()
            .id("mouse-gestures-app-header-bar")
            .debug_selector(|| "mouse-gestures-app-header-bar".into())
            .w_full()
            .min_w_0()
            .px_3()
            .py_2()
            .rounded(cx.theme().radius_tokens().lg)
            .border_1()
            .border_color(cx.theme().border.opacity(0.6))
            .bg(cx.theme().secondary.opacity(0.2))
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().overflow_hidden().child(
                            Label::new(format!("{proc_name}.exe"))
                                .text_sm()
                                .font_semibold()
                                .truncate(),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_shrink_0()
                            .child(Label::new("在此软件下禁用手势").text_xs())
                            .child(
                                Switch::new(SharedString::from(format!(
                                    "mouse-gestures-app-disable-{proc_name}"
                                )))
                                .with_size(Size::Small)
                                .accessibility_label(format!("在 {proc_name} 下禁用手势"))
                                .checked(profile.disabled)
                                .disabled(busy)
                                .on_change(cx.listener(move |this, requested: &bool, _, cx| {
                                    let requested = *requested;
                                    let target = proc_for_toggle.clone();
                                    this.mutate_settings(
                                        move |settings| {
                                            if let Some(p) = settings
                                                .app_profiles
                                                .iter_mut()
                                                .find(|p| p.process_name == target)
                                            {
                                                p.disabled = requested;
                                            }
                                        },
                                        cx,
                                    );
                                })),
                            ),
                    ),
            )
            .child(
                Label::new("开启上方开关或将其加入「黑名单」后，此软件下所有鼠标按键直接放行，适合 CAD、游戏与自带手势浏览器")
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .whitespace_normal(),
            );

        if profile.disabled {
            return div()
                .w_full()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(header_bar)
                .child(
                    Alert::info(
                        "mouse-gestures-app-disabled-info",
                        format!(
                            "已在 {proc_name}.exe 下禁用鼠标手势：系统钩子会直接放行原始鼠标按下与拖动，零拦截延迟。"
                        ),
                    )
                    .small(),
                )
                .into_any_element();
        }

        // Compose visual cards: every global pattern (showing inherited vs overridden vs suppressed)
        // plus any app-only pattern.
        let mut combined: Vec<(MouseGestureBinding, bool)> = Vec::new();
        for global in &settings.bindings {
            if let Some(override_binding) = profile
                .bindings
                .iter()
                .find(|item| item.pattern == global.pattern)
            {
                combined.push((override_binding.clone(), true));
            } else {
                combined.push((global.clone(), false));
            }
        }
        for extra in &profile.bindings {
            if !settings
                .bindings
                .iter()
                .any(|item| item.pattern == extra.pattern)
            {
                combined.push((extra.clone(), true));
            }
        }

        let mut grid = div()
            .id("mouse-gestures-app-card-grid")
            .w_full()
            .flex()
            .flex_wrap()
            .items_start()
            .gap_2p5();

        for (binding, is_override) in combined {
            let scene_owned = proc_name.to_owned();
            let toggle_scene = proc_name.to_owned();
            let revert_scene = proc_name.to_owned();
            let toggle_binding = binding.clone();
            let revert_pattern = binding.pattern.clone();
            let edit_binding = binding.clone();
            let arrows = format_gesture_pattern_arrows(&binding.pattern);
            let summary = if !binding.enabled {
                "在此软件已屏蔽".to_owned()
            } else {
                binding.action.summary()
            };
            let stroke_color = if !binding.enabled {
                cx.theme().muted_foreground.opacity(0.4)
            } else if is_override {
                cx.theme().primary
            } else {
                cx.theme().primary.opacity(0.65)
            };
            let card_bg = if is_override {
                cx.theme().primary.opacity(0.08)
            } else {
                cx.theme().secondary.opacity(0.24)
            };
            let status_tag = if is_override && !binding.enabled {
                Tag::danger().xsmall().child("已屏蔽")
            } else if is_override {
                Tag::primary().xsmall().child("已覆盖")
            } else {
                Tag::secondary().xsmall().child("继承")
            };

            let mut card_controls = div()
                .flex()
                .items_center()
                .gap_0p5()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(
                    Switch::new(SharedString::from(format!(
                        "mouse-gesture-app-toggle-{proc_name}-{}",
                        binding.pattern
                    )))
                    .with_size(Size::XSmall)
                    .accessibility_label(format!("在 {proc_name} 中切换手势 {}", binding.name))
                    .checked(binding.enabled)
                    .disabled(busy)
                    .on_change(cx.listener(
                        move |this, requested: &bool, _, cx| {
                            let requested = *requested;
                            let target_proc = toggle_scene.clone();
                            let base = toggle_binding.clone();
                            this.mutate_settings(
                                move |settings| {
                                    let matches_global = settings.bindings.iter().any(|g| {
                                        g.pattern == base.pattern
                                            && g.enabled == requested
                                            && g.name == base.name
                                            && g.action == base.action
                                            && g.custom_points == base.custom_points
                                    });
                                    let Some(profile) = settings
                                        .app_profiles
                                        .iter_mut()
                                        .find(|p| p.process_name == target_proc)
                                    else {
                                        return;
                                    };
                                    if matches_global {
                                        profile.bindings.retain(|b| b.pattern != base.pattern);
                                    } else if let Some(existing) = profile
                                        .bindings
                                        .iter_mut()
                                        .find(|b| b.pattern == base.pattern)
                                    {
                                        existing.enabled = requested;
                                    } else {
                                        profile.bindings.push(MouseGestureBinding {
                                            id: Uuid::new_v4(),
                                            enabled: requested,
                                            pattern: base.pattern,
                                            name: base.name,
                                            action: base.action,
                                            custom_points: base.custom_points,
                                        });
                                    }
                                },
                                cx,
                            );
                        },
                    )),
                );
            if is_override {
                card_controls = card_controls.child(
                    Button::new(SharedString::from(format!(
                        "mouse-gesture-app-revert-{proc_name}-{}",
                        binding.pattern
                    )))
                    .icon(Icon::new(MaterialIcon::Undo).size(px(12.0)))
                    .tooltip("还原继承全局")
                    .accessibility_label(format!(
                        "还原 {proc_name} 的 {} 为全局默认",
                        binding.pattern
                    ))
                    .ghost()
                    .with_size(Size::XSmall)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.revert_app_override(&revert_scene, &revert_pattern, cx);
                    })),
                );
            }

            grid = grid.child(
                ListItem::new(SharedString::from(format!(
                    "mouse-gesture-app-{proc_name}-{}",
                    binding.pattern
                )))
                .accessibility_label(format!("{proc_name} 手势：{}", binding.name))
                .w(px(152.0))
                .h(px(154.0))
                .p_2()
                .rounded(cx.theme().radius_tokens().lg)
                .border_1()
                .border_color(if is_override {
                    cx.theme().primary.opacity(0.55)
                } else {
                    cx.theme().border.opacity(0.55)
                })
                .bg(card_bg)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.open_binding_dialog(
                            Some(edit_binding.clone()),
                            Some(scene_owned.clone()),
                            is_override,
                            window,
                            cx,
                        );
                    }),
                )
                .child(
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_1()
                                .child(
                                    div().flex_1().min_w_0().overflow_hidden().child(
                                        Label::new(arrows)
                                            .text_xs()
                                            .font_semibold()
                                            .text_color(stroke_color)
                                            .truncate(),
                                    ),
                                )
                                .child(card_controls.flex_shrink_0()),
                        )
                        .child(div().size(px(54.0)).child(binding_preview_canvas(
                            binding.pattern.clone(),
                            binding.custom_points.clone(),
                            stroke_color,
                            3.0,
                        )))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_0p5()
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .gap_1()
                                        .child(
                                            div().min_w_0().overflow_hidden().child(
                                                Label::new(binding.name.clone())
                                                    .text_xs()
                                                    .font_semibold()
                                                    .truncate(),
                                            ),
                                        )
                                        .child(status_tag),
                                )
                                .child(
                                    div().w_full().min_w_0().overflow_hidden().child(
                                        Label::new(summary)
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .truncate(),
                                    ),
                                ),
                        ),
                ),
            );
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(header_bar)
            .child(
                Label::new("点击任意卡片可为当前软件单独覆盖动作、屏蔽该手势或还原继承全局默认。")
                    .text_xs()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(grid)
            .into_any_element()
    }

    fn render_settings_tab(
        &self,
        settings: &MouseGesturesSettings,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let triggers = [
            ("mg-trig-right", "鼠标右键", GestureTriggerButton::Right),
            ("mg-trig-middle", "鼠标中键", GestureTriggerButton::Middle),
            ("mg-trig-x1", "侧键后退", GestureTriggerButton::X1),
            ("mg-trig-x2", "侧键前进", GestureTriggerButton::X2),
        ];
        let current_trigger = settings.trigger_button;
        let trigger_group = ToggleGroup::new("mouse-gestures-trigger-button")
            .segmented()
            .single()
            .outline()
            .with_size(Size::Small)
            .disabled(busy)
            .children(triggers.map(|(id, label, trigger)| {
                Toggle::new(id)
                    .label(label)
                    .checked(trigger == current_trigger)
            }))
            .on_click(cx.listener(move |this, next: &Vec<bool>, _, cx| {
                if let Some((_, _, selected)) =
                    triggers.iter().zip(next).find_map(|(item, &checked)| {
                        (checked && item.2 != current_trigger).then_some(*item)
                    })
                {
                    this.mutate_settings(move |settings| settings.trigger_button = selected, cx);
                }
            }));

        let hint_modes = [
            ("mg-hint-follow", "跟随鼠标", false),
            ("mg-hint-fixed", "屏幕底部居中", true),
        ];
        let current_fixed = settings.fixed_hint_position;
        let hint_mode_group = ToggleGroup::new("mouse-gestures-hint-position")
            .segmented()
            .single()
            .outline()
            .with_size(Size::Small)
            .disabled(busy || !settings.show_hint)
            .children(hint_modes.map(|(id, label, fixed)| {
                Toggle::new(id).label(label).checked(fixed == current_fixed)
            }))
            .on_click(cx.listener(move |this, next: &Vec<bool>, _, cx| {
                if let Some((_, _, selected)) =
                    hint_modes.iter().zip(next).find_map(|(item, &checked)| {
                        (checked && item.2 != current_fixed).then_some(*item)
                    })
                {
                    this.mutate_settings(
                        move |settings| settings.fixed_hint_position = selected,
                        cx,
                    );
                }
            }));

        let trigger_card = section_card(
            "触发与兼容",
            cx,
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(setting_row(
                    "触发按键",
                    "按住此键划动绘制手势，短按保持原按键功能",
                    trigger_group.into_any_element(),
                    cx,
                ))
                .child(setting_row(
                    "激活轨迹起点窗口",
                    "执行快捷键前将鼠标按下位置的窗口切换为当前活动窗口",
                    Switch::new("mouse-gestures-activate-start-switch")
                        .with_size(Size::Small)
                        .accessibility_label("激活轨迹起点窗口")
                        .checked(settings.activate_start_window)
                        .disabled(busy)
                        .on_change(cx.listener(|this, requested: &bool, _, cx| {
                            let requested = *requested;
                            this.mutate_settings(
                                move |settings| settings.activate_start_window = requested,
                                cx,
                            );
                        }))
                        .into_any_element(),
                    cx,
                ))
                .child(setting_row(
                    "全屏应用自动暂停",
                    "全屏游戏、视频播放器运行时自动直通鼠标按键",
                    Switch::new("mouse-gestures-fullscreen-switch")
                        .with_size(Size::Small)
                        .accessibility_label("全屏应用自动暂停")
                        .checked(settings.suppress_in_fullscreen)
                        .disabled(busy)
                        .on_change(cx.listener(|this, requested: &bool, _, cx| {
                            let requested = *requested;
                            this.mutate_settings(
                                move |settings| settings.suppress_in_fullscreen = requested,
                                cx,
                            );
                        }))
                        .into_any_element(),
                    cx,
                )),
        );

        let stroke_width = settings.stroke_width;
        let valid_color_row = {
            let mut row = div().flex().items_center().gap_1().flex_wrap();
            for (id, label, hex) in VALID_STROKE_SWATCHES {
                let active = settings.valid_stroke_color.eq_ignore_ascii_case(hex);
                let dot_color = parse_hex_hsla(hex, 1.0, cx.theme().primary);
                row = row.child(
                    Button::new(id)
                        .outline()
                        .with_size(Size::XSmall)
                        .disabled(busy || !settings.show_track)
                        .border_color(if active {
                            cx.theme().primary
                        } else {
                            cx.theme().border
                        })
                        .bg(if active {
                            cx.theme().primary.opacity(0.14)
                        } else {
                            cx.theme().background.opacity(0.0)
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .size(px(10.0))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(cx.theme().border.opacity(0.6))
                                        .bg(dot_color),
                                )
                                .child(Label::new(label).text_xs()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.mutate_settings(
                                move |settings| settings.valid_stroke_color = hex.to_owned(),
                                cx,
                            );
                        })),
                );
            }
            row
        };
        let invalid_color_row = {
            let mut row = div().flex().items_center().gap_1().flex_wrap();
            for (id, label, hex) in INVALID_STROKE_SWATCHES {
                let active = settings.invalid_stroke_color.eq_ignore_ascii_case(hex);
                let dot_color = parse_hex_hsla(hex, 1.0, cx.theme().muted_foreground);
                row = row.child(
                    Button::new(id)
                        .outline()
                        .with_size(Size::XSmall)
                        .disabled(busy || !settings.show_track)
                        .border_color(if active {
                            cx.theme().primary
                        } else {
                            cx.theme().border
                        })
                        .bg(if active {
                            cx.theme().primary.opacity(0.14)
                        } else {
                            cx.theme().background.opacity(0.0)
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .size(px(10.0))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(cx.theme().border.opacity(0.6))
                                        .bg(dot_color),
                                )
                                .child(Label::new(label).text_xs()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.mutate_settings(
                                move |settings| settings.invalid_stroke_color = hex.to_owned(),
                                cx,
                            );
                        })),
                );
            }
            row
        };

        let visual_card = section_card(
            "轨迹与提示",
            cx,
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(setting_row(
                    "显示实时手势轨迹",
                    "划动时在屏幕透明层实时绘出轨迹线（命中动作切换有效色，不抢焦点）",
                    Switch::new("mouse-gestures-track-switch")
                        .with_size(Size::Small)
                        .accessibility_label("显示实时手势轨迹")
                        .checked(settings.show_track)
                        .disabled(busy)
                        .on_change(cx.listener(|this, requested: &bool, _, cx| {
                            let requested = *requested;
                            this.mutate_settings(
                                move |settings| settings.show_track = requested,
                                cx,
                            );
                        }))
                        .into_any_element(),
                    cx,
                ))
                .child(setting_row(
                    "轨迹线宽",
                    "实时轨迹线条粗细（2–12 px）",
                    stepper_control(
                        "mouse-gestures-stroke-width",
                        format!("{stroke_width} px"),
                        busy || !settings.show_track || stroke_width <= MIN_STROKE_WIDTH,
                        busy || !settings.show_track || stroke_width >= MAX_STROKE_WIDTH,
                        cx.listener(|this, _, _, cx| {
                            this.mutate_settings(
                                |settings| {
                                    settings.stroke_width = settings
                                        .stroke_width
                                        .saturating_sub(1)
                                        .max(MIN_STROKE_WIDTH);
                                },
                                cx,
                            );
                        }),
                        cx.listener(|this, _, _, cx| {
                            this.mutate_settings(
                                |settings| {
                                    settings.stroke_width =
                                        (settings.stroke_width + 1).min(MAX_STROKE_WIDTH);
                                },
                                cx,
                            );
                        }),
                    ),
                    cx,
                ))
                .child(setting_row(
                    "识别成功轨迹颜色",
                    "当前手势命中已启用规则时显示的轨迹颜色",
                    valid_color_row.into_any_element(),
                    cx,
                ))
                .child(setting_row(
                    "未识别轨迹颜色",
                    "当前手势尚未匹配任何动作时显示的轨迹颜色",
                    invalid_color_row.into_any_element(),
                    cx,
                ))
                .child(setting_row(
                    "显示动作名称提示",
                    "划动时同步提示当前识别到的手势方向、操作名称及可继续划动的候选手势",
                    Switch::new("mouse-gestures-hint-switch")
                        .with_size(Size::Small)
                        .accessibility_label("显示动作名称提示")
                        .checked(settings.show_hint)
                        .disabled(busy)
                        .on_change(cx.listener(|this, requested: &bool, _, cx| {
                            let requested = *requested;
                            this.mutate_settings(
                                move |settings| settings.show_hint = requested,
                                cx,
                            );
                        }))
                        .into_any_element(),
                    cx,
                ))
                .child(setting_row(
                    "提示显示位置",
                    "可选跟随鼠标指针右下方，或固定在屏幕底部居中",
                    hint_mode_group.into_any_element(),
                    cx,
                )),
        );

        let threshold = settings.threshold_dip;
        let segment = settings.segment_dip;
        let sensitivity_card = section_card(
            "识别灵敏度",
            cx,
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(setting_row(
                    "触发距离阈值",
                    "低于此位移的短按或手抖按原鼠标点击放行",
                    stepper_control(
                        "mouse-gestures-threshold",
                        format!("{threshold} px"),
                        busy || threshold <= MIN_THRESHOLD_DIP,
                        busy || threshold >= MAX_THRESHOLD_DIP,
                        cx.listener(|this, _, _, cx| {
                            this.mutate_settings(
                                |settings| {
                                    settings.threshold_dip = settings
                                        .threshold_dip
                                        .saturating_sub(2)
                                        .max(MIN_THRESHOLD_DIP);
                                },
                                cx,
                            );
                        }),
                        cx.listener(|this, _, _, cx| {
                            this.mutate_settings(
                                |settings| {
                                    settings.threshold_dip =
                                        (settings.threshold_dip + 2).min(MAX_THRESHOLD_DIP);
                                },
                                cx,
                            );
                        }),
                    ),
                    cx,
                ))
                .child(setting_row(
                    "拐弯段长阈值",
                    "识别下一段转弯方向所需的最小划动距离",
                    stepper_control(
                        "mouse-gestures-segment",
                        format!("{segment} px"),
                        busy || segment <= MIN_SEGMENT_DIP,
                        busy || segment >= MAX_SEGMENT_DIP,
                        cx.listener(|this, _, _, cx| {
                            this.mutate_settings(
                                |settings| {
                                    settings.segment_dip =
                                        settings.segment_dip.saturating_sub(4).max(MIN_SEGMENT_DIP);
                                },
                                cx,
                            );
                        }),
                        cx.listener(|this, _, _, cx| {
                            this.mutate_settings(
                                |settings| {
                                    settings.segment_dip =
                                        (settings.segment_dip + 4).min(MAX_SEGMENT_DIP);
                                },
                                cx,
                            );
                        }),
                    ),
                    cx,
                )),
        );

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .child(trigger_card)
            .child(visual_card)
            .child(sensitivity_card)
            .into_any_element()
    }

    fn render_blacklist_tab(
        &self,
        owner: &Entity<MouseGesturesApplication>,
        settings: &MouseGesturesSettings,
        busy: bool,
        picking: bool,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let blacklist_input = self
            .blacklist_input
            .as_ref()
            .expect("blacklist input")
            .clone();
        let pick_owner = owner.downgrade();
        let excluded = settings.effective_excluded_processes();

        let add_bar = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&blacklist_input)
                        .aria_label("黑名单应用进程名")
                        .with_size(Size::Small)
                        .disabled(busy || picking),
                ),
            )
            .child(
                Button::new("mouse-gestures-blacklist-add")
                    .label("加入黑名单")
                    .primary()
                    .with_size(Size::Small)
                    .disabled(busy || picking)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.submit_blacklist_input(window, cx);
                    })),
            )
            .child(
                Button::new("mouse-gestures-blacklist-pick")
                    .label(if picking {
                        "取消拾取"
                    } else {
                        "点选窗口加入"
                    })
                    .outline()
                    .with_size(Size::Small)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        let source = window.window_handle();
                        let hwnd = crate::ui::native_window_handle(window).unwrap_or_default();
                        let pick_owner = pick_owner.clone();
                        cx.defer(move |cx| {
                            let _ = pick_owner.update(cx, |app, cx| {
                                app.start_scene_window_pick(source, hwnd, true, cx);
                            });
                        });
                    }),
            );

        let available_quick: Vec<&str> = BLACKLIST_QUICK_APPS
            .into_iter()
            .filter(|exe| {
                normalize_excluded_process(exe)
                    .ok()
                    .is_some_and(|norm| !excluded.contains(&norm))
            })
            .collect();
        let mut add_card_content = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2p5()
            .child(
                Label::new("加入黑名单的软件下，鼠标手势钩子会直接放行原始鼠标按下与拖动（零拦截延迟），适合自带手势浏览器、CAD/3D 建模软件与游戏。此列表与「手势管理」中各软件的禁用开关保持同步。")
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .whitespace_normal(),
            )
            .child(add_bar);

        if !available_quick.is_empty() {
            let mut quick_row = div()
                .w_full()
                .flex()
                .items_center()
                .flex_wrap()
                .gap_1p5()
                .child(
                    Label::new("常用快捷加入:")
                        .text_xs()
                        .text_color(cx.theme().muted_foreground),
                );
            for exe in available_quick {
                let Ok(norm) = normalize_excluded_process(exe) else {
                    continue;
                };
                quick_row = quick_row.child(
                    Button::new(SharedString::from(format!(
                        "mouse-gestures-blacklist-quick-{norm}"
                    )))
                    .label(format!("+ {exe}"))
                    .outline()
                    .with_size(Size::XSmall)
                    .disabled(busy || picking)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.add_process_to_blacklist(norm.clone(), cx);
                    })),
                );
            }
            add_card_content = add_card_content.child(quick_row);
        }

        let list_section = if excluded.is_empty() {
            Empty::new()
                .py_5()
                .px_4()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border.opacity(0.45))
                .header(
                    EmptyHeader::new()
                        .media(
                            EmptyMedia::new()
                                .with_variant(EmptyMediaVariant::Icon)
                                .child(Icon::new(MaterialIcon::OpenInFull).size(px(18.0))),
                        )
                        .title(EmptyTitle::new().child("当前黑名单为空"))
                        .description(EmptyDescription::new().child(
                            "输入进程名或点击「点选窗口加入」，即可在这些软件中完全禁用鼠标手势。",
                        )),
                )
                .into_any_element()
        } else {
            let mut list = div()
                .id("mouse-gestures-blacklist-list")
                .debug_selector(|| "mouse-gestures-blacklist-list".into())
                .w_full()
                .flex()
                .flex_col()
                .gap_1p5();
            for proc_name in excluded {
                let remove_proc = proc_name.clone();
                list =
                    list.child(
                        ListItem::new(SharedString::from(format!(
                            "mouse-gestures-blacklist-item-{proc_name}"
                        )))
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded(cx.theme().radius_tokens().md)
                        .border_1()
                        .border_color(cx.theme().border.opacity(0.5))
                        .bg(cx.theme().secondary.opacity(0.18))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div().min_w_0().overflow_hidden().child(
                                                Label::new(format!("{proc_name}.exe"))
                                                    .text_sm()
                                                    .font_medium()
                                                    .truncate(),
                                            ),
                                        )
                                        .child(Tag::danger().xsmall().child("已禁用手势")),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "mouse-gestures-blacklist-remove-{proc_name}"
                                    )))
                                    .label("移出黑名单")
                                    .outline()
                                    .with_size(Size::XSmall)
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_process_from_blacklist(remove_proc.clone(), cx);
                                    })),
                                ),
                        ),
                    );
            }
            list.into_any_element()
        };

        div()
            .id("mouse-gestures-blacklist-tab")
            .debug_selector(|| "mouse-gestures-blacklist-tab".into())
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_card(
                "黑名单软件（禁用鼠标手势）",
                cx,
                add_card_content,
            ))
            .child(list_section)
            .into_any_element()
    }
}

impl Render for MouseGesturesManager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.scene_input.is_none() {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder("进程名，如 msedge.exe"));
            let subscription =
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.submit_scene_input(window, cx);
                    }
                });
            self.scene_input = Some(input);
            self._scene_input_subscription = Some(subscription);
        }
        if self.blacklist_input.is_none() {
            let input = cx.new(|cx| {
                InputState::new(window, cx).placeholder("输入进程名，如 blender.exe、msedge.exe")
            });
            let subscription =
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.submit_blacklist_input(window, cx);
                    }
                });
            self.blacklist_input = Some(input);
            self._blacklist_input_subscription = Some(subscription);
        }
        if self.close_dialog_requested {
            self.close_dialog_requested = false;
            let view = cx.weak_entity();
            let dialog_id = self.draft.as_ref().map(|d| d.dialog_id);
            window.defer(cx, move |window, cx| {
                window.close_dialog(cx);
                let _ = view.update(cx, |this, cx| {
                    if this.draft.as_ref().map(|d| d.dialog_id) == dialog_id {
                        this.draft = None;
                        this.set_owner_recording(false, cx);
                        cx.notify();
                    }
                });
            });
        }

        let mut body = div()
            .id("mouse-gestures-manager")
            .debug_selector(|| "mouse-gestures-manager".into())
            .w_full()
            .min_w_0()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border.opacity(0.45))
            .flex()
            .flex_col()
            .gap_3();

        let Some(owner) = self.owner.upgrade() else {
            return body
                .child(Alert::error(
                    "mouse-gestures-unavailable",
                    "鼠标手势模块尚未准备好，请稍后重新打开。",
                ))
                .into_any_element();
        };

        let app = owner.read(cx);
        let settings = app.settings().clone();
        let paused = app.paused();
        let picking = app.picking_window();
        let busy = app.busy() || self.pending_save.is_some();
        let hook_warning = app.hook_warning().map(str::to_owned);
        let error = self
            .error
            .clone()
            .or_else(|| app.error().map(str::to_owned));

        if let Some(warning) = hook_warning {
            body = body.child(Alert::warning("mouse-gestures-hook-warning", warning).small());
        }
        if let Some(error) = error {
            body = body.child(Alert::error("mouse-gestures-error", error).small());
        }
        if settings.enabled && paused {
            body = body.child(
                Alert::info(
                    "mouse-gestures-paused-banner",
                    "鼠标手势已临时暂停（重启后自动恢复），当前鼠标操作全部直通原应用。",
                )
                .small(),
            );
        }

        let blacklist_count = settings.effective_excluded_processes().len();
        let tabs = TabBar::new("mouse-gestures-tabs")
            .segmented()
            .with_size(Size::Small)
            .selected_index(self.tab)
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.tab = *index;
                this.error = None;
                cx.notify();
            }))
            .child(Tab::new().label(format!("手势管理 ({})", settings.bindings.len())))
            .child(Tab::new().label(format!("黑名单 ({blacklist_count})")))
            .child(Tab::new().label("手势设置"));

        let mut header_actions = div().flex().items_center().gap_2().flex_shrink_0();
        if settings.enabled {
            let pause_owner = owner.downgrade();
            header_actions = header_actions.child(
                Button::new("mouse-gestures-pause-toggle")
                    .label(if paused {
                        "恢复手势"
                    } else {
                        "暂停手势"
                    })
                    .outline()
                    .with_size(Size::Small)
                    .disabled(busy)
                    .on_click(move |_, _, cx| {
                        let pause_owner = pause_owner.clone();
                        cx.defer(move |cx| {
                            let _ = pause_owner.update(cx, |app, cx| app.toggle_paused(cx));
                        });
                    }),
            );
        }
        if self.tab == 0 {
            if self.selected_scene.is_none() {
                let reset_owner = owner.downgrade();
                header_actions = header_actions.child(
                    Button::new("mouse-gestures-reset-defaults")
                        .label("恢复默认")
                        .outline()
                        .with_size(Size::Small)
                        .disabled(busy)
                        .on_click(move |_, _, cx| {
                            let reset_owner = reset_owner.clone();
                            cx.defer(move |cx| {
                                let _ = reset_owner
                                    .update(cx, |app, cx| app.reset_default_bindings(cx));
                            });
                        }),
                );
            }
            let selected_scene_disabled = self
                .selected_scene
                .as_deref()
                .and_then(|name| settings.find_app_profile(name))
                .is_some_and(|p| p.disabled);
            let target_scene = self.selected_scene.clone();
            header_actions = header_actions.child(
                Button::new("mouse-gestures-add-binding")
                    .icon(Icon::new(MaterialIcon::Add).size(px(14.0)))
                    .label("添加手势")
                    .primary()
                    .with_size(Size::Small)
                    .disabled(busy || selected_scene_disabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_binding_dialog(None, target_scene.clone(), false, window, cx);
                    })),
            );
        }

        body = body.child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .flex_wrap()
                .child(tabs)
                .child(header_actions),
        );

        let content = match self.tab {
            0 => self.render_manage_tab(&owner, &settings, busy, picking, cx),
            1 => self.render_blacklist_tab(&owner, &settings, busy, picking, cx),
            _ => self.render_settings_tab(&settings, busy, cx),
        };
        body = body.child(content);

        body.into_any_element()
    }
}

fn section_card(title: &'static str, cx: &App, child: impl IntoElement) -> gpui_kit::Div {
    div()
        .w_full()
        .p_3()
        .rounded(cx.theme().radius_tokens().lg)
        .border_1()
        .border_color(cx.theme().border.opacity(0.6))
        .bg(cx.theme().secondary.opacity(0.18))
        .flex()
        .flex_col()
        .gap_2p5()
        .child(Label::new(title).text_sm().font_semibold())
        .child(child)
}

fn setting_row(
    title: &'static str,
    description: &'static str,
    control: gpui_kit::AnyElement,
    cx: &App,
) -> gpui_kit::Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(Label::new(title).text_sm().font_medium())
                .child(
                    Label::new(description)
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_normal(),
                ),
        )
        .child(div().flex_shrink_0().child(control))
}

fn stepper_control(
    id_prefix: &'static str,
    value_label: String,
    disable_dec: bool,
    disable_inc: bool,
    on_dec: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    on_inc: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui_kit::AnyElement {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(
            Button::new(SharedString::from(format!("{id_prefix}-dec")))
                .label("-")
                .outline()
                .with_size(Size::Small)
                .disabled(disable_dec)
                .on_click(on_dec),
        )
        .child(
            Label::new(value_label)
                .text_xs()
                .min_w(px(48.0))
                .text_center(),
        )
        .child(
            Button::new(SharedString::from(format!("{id_prefix}-inc")))
                .label("+")
                .outline()
                .with_size(Size::Small)
                .disabled(disable_inc)
                .on_click(on_inc),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests;
