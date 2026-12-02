//! Official GPUI Kit 0.10.0 settings surface for the blue-light filter.
//!
//! The color-temperature control follows upstream `gpui-kit v0.10.0` `slider_story.rs`
//! ("Color temperature — Place a color scale beside a regular slider.") verbatim:
//! theme-derived warm→neutral→cool pill scale placed directly above a regular `Slider`.

use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::form::{Field, Form};
use gpui_kit::component::group_box::{GroupBox, GroupBoxVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::time_field::{
    HourCycle, TimeField, TimeFieldEvent, TimeFieldState, TimePrecision,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IndexPath, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Corners, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div,
    linear_color_stop, linear_gradient, prelude::FluentBuilder as _, px,
};
use nxtools_core::{
    BLUE_LIGHT_ALLOWED_TRANSITION_MINUTES, BLUE_LIGHT_MAX_KELVIN, BLUE_LIGHT_MIN_KELVIN,
    BLUE_LIGHT_STEP_KELVIN, BlueLightFilterMode, COLOR_TEMPERATURE_PRESETS,
};
use nxtools_protocol::blue_light_filter::BlueLightFilterNativeState;

use super::application::{BlueLightFilterApplication, PreviewTarget};
use super::schedule::{minutes_to_naive_time, naive_time_to_minutes};
use crate::theme::Theme;
use crate::ui::components::tooltip::description_help;
use crate::ui::metrics::{FEATURE_WINDOW_TITLE_LANE_HEIGHT, ordinary_rem};

#[derive(Clone, Copy)]
struct TransitionChoice(u16);

impl TransitionChoice {
    fn label(self) -> &'static str {
        match self.0 {
            0 => "立即切换",
            15 => "15 分钟",
            30 => "30 分钟",
            60 => "60 分钟",
            _ => "30 分钟",
        }
    }
}

impl SelectItem for TransitionChoice {
    type Value = u16;

    fn title(&self) -> SharedString {
        self.label().into()
    }

    fn value(&self) -> &Self::Value {
        &self.0
    }
}

pub(crate) struct BlueLightFilterSettingsView {
    owner: Entity<BlueLightFilterApplication>,
    manual_slider: Entity<SliderState>,
    day_slider: Entity<SliderState>,
    night_slider: Entity<SliderState>,
    night_start: Entity<TimeFieldState>,
    night_end: Entity<TimeFieldState>,
    transition: Entity<SelectState<Vec<TransitionChoice>>>,
    manual_kelvin_display: u16,
    day_kelvin_display: u16,
    night_kelvin_display: u16,
    dragging_slider: Option<PreviewTarget>,
    _subscriptions: Vec<Subscription>,
}

impl BlueLightFilterSettingsView {
    pub(crate) fn new(
        owner: Entity<BlueLightFilterApplication>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = owner.read(cx).settings().clone();
        let manual_slider = Self::new_kelvin_slider(initial.manual_kelvin, cx);
        let day_slider = Self::new_kelvin_slider(initial.day_kelvin, cx);
        let night_slider = Self::new_kelvin_slider(initial.night_kelvin, cx);

        let night_start = cx.new(|cx| {
            let mut state = TimeFieldState::new(window, cx)
                .precision(TimePrecision::Minute)
                .hour_cycle(HourCycle::H23);
            state.set_time(
                minutes_to_naive_time(initial.night_start_minutes),
                window,
                cx,
            );
            state
        });
        let night_end = cx.new(|cx| {
            let mut state = TimeFieldState::new(window, cx)
                .precision(TimePrecision::Minute)
                .hour_cycle(HourCycle::H23);
            state.set_time(minutes_to_naive_time(initial.night_end_minutes), window, cx);
            state
        });

        let transition_choices: Vec<TransitionChoice> = BLUE_LIGHT_ALLOWED_TRANSITION_MINUTES
            .into_iter()
            .map(TransitionChoice)
            .collect();
        let selected_transition = transition_choices
            .iter()
            .position(|choice| choice.0 == initial.transition_minutes)
            .map(|row| IndexPath::default().row(row));
        let transition =
            cx.new(|cx| SelectState::new(transition_choices, selected_transition, window, cx));

        let mut subscriptions = Vec::new();
        subscriptions.push(Self::subscribe_slider(
            &manual_slider,
            PreviewTarget::Manual,
            cx,
        ));
        subscriptions.push(Self::subscribe_slider(&day_slider, PreviewTarget::Day, cx));
        subscriptions.push(Self::subscribe_slider(
            &night_slider,
            PreviewTarget::Night,
            cx,
        ));

        subscriptions.push(
            cx.subscribe(&night_start, |this, _, event: &TimeFieldEvent, cx| {
                let TimeFieldEvent::Change(time) = *event;
                let minutes = naive_time_to_minutes(time);
                let owner = this.owner.downgrade();
                cx.defer(move |cx| {
                    if let Some(owner) = owner.upgrade() {
                        owner.update(cx, |app, cx| {
                            let mut next = app.settings().clone();
                            if next.night_start_minutes != minutes {
                                next.night_start_minutes = minutes;
                                app.commit_settings(next, cx);
                            }
                        });
                    }
                });
            }),
        );

        subscriptions.push(
            cx.subscribe(&night_end, |this, _, event: &TimeFieldEvent, cx| {
                let TimeFieldEvent::Change(time) = *event;
                let minutes = naive_time_to_minutes(time);
                let owner = this.owner.downgrade();
                cx.defer(move |cx| {
                    if let Some(owner) = owner.upgrade() {
                        owner.update(cx, |app, cx| {
                            let mut next = app.settings().clone();
                            if next.night_end_minutes != minutes {
                                next.night_end_minutes = minutes;
                                app.commit_settings(next, cx);
                            }
                        });
                    }
                });
            }),
        );

        subscriptions.push(cx.subscribe(
            &transition,
            |this, _, event: &SelectEvent<Vec<TransitionChoice>>, cx| {
                let SelectEvent::Confirm(Some(minutes)) = *event else {
                    return;
                };
                let owner = this.owner.downgrade();
                cx.defer(move |cx| {
                    if let Some(owner) = owner.upgrade() {
                        owner.update(cx, |app, cx| {
                            let mut next = app.settings().clone();
                            if next.transition_minutes != minutes {
                                next.transition_minutes = minutes;
                                app.commit_settings(next, cx);
                            }
                        });
                    }
                });
            },
        ));

        subscriptions.push(cx.observe_in(&owner, window, |_, owner, window, cx| {
            let settings = owner.read(cx).settings().clone();
            cx.defer_in(window, move |this, window, cx| {
                this.sync_controls_from_settings(&settings, window, cx);
                cx.notify();
            });
        }));

        Self {
            owner,
            manual_slider,
            day_slider,
            night_slider,
            night_start,
            night_end,
            transition,
            manual_kelvin_display: initial.manual_kelvin,
            day_kelvin_display: initial.day_kelvin,
            night_kelvin_display: initial.night_kelvin,
            dragging_slider: None,
            _subscriptions: subscriptions,
        }
    }

    fn new_kelvin_slider(default_kelvin: u16, cx: &mut Context<Self>) -> Entity<SliderState> {
        cx.new(|_| {
            SliderState::new()
                .min(f32::from(BLUE_LIGHT_MIN_KELVIN))
                .max(f32::from(BLUE_LIGHT_MAX_KELVIN))
                .step(f32::from(BLUE_LIGHT_STEP_KELVIN))
                .default_value(f32::from(default_kelvin))
        })
    }

    fn subscribe_slider(
        slider: &Entity<SliderState>,
        target: PreviewTarget,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe(
            slider,
            move |this, _, event: &SliderEvent, cx| match event {
                SliderEvent::Change(value) => {
                    let kelvin = slider_kelvin(value.end());
                    this.dragging_slider = Some(target);
                    this.set_display_kelvin(target, kelvin);
                    let owner = this.owner.downgrade();
                    cx.defer(move |cx| {
                        if let Some(owner) = owner.upgrade() {
                            owner.update(cx, |app, cx| app.preview_kelvin(target, kelvin, cx));
                        }
                    });
                    cx.notify();
                }
                SliderEvent::Release(value) => {
                    let kelvin = slider_kelvin(value.end());
                    if this.dragging_slider == Some(target) {
                        this.dragging_slider = None;
                    }
                    this.set_display_kelvin(target, kelvin);
                    let owner = this.owner.downgrade();
                    cx.defer(move |cx| {
                        if let Some(owner) = owner.upgrade() {
                            owner.update(cx, |app, cx| {
                                let mut next = app.settings().clone();
                                match target {
                                    PreviewTarget::Manual => next.manual_kelvin = kelvin,
                                    PreviewTarget::Day => next.day_kelvin = kelvin,
                                    PreviewTarget::Night => next.night_kelvin = kelvin,
                                }
                                app.commit_settings(next, cx);
                            });
                        }
                    });
                    cx.notify();
                }
            },
        )
    }

    fn set_display_kelvin(&mut self, target: PreviewTarget, kelvin: u16) {
        match target {
            PreviewTarget::Manual => self.manual_kelvin_display = kelvin,
            PreviewTarget::Day => self.day_kelvin_display = kelvin,
            PreviewTarget::Night => self.night_kelvin_display = kelvin,
        }
    }

    fn sync_controls_from_settings(
        &mut self,
        settings: &nxtools_core::BlueLightFilterSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dragging_slider != Some(PreviewTarget::Manual)
            && self.manual_kelvin_display != settings.manual_kelvin
        {
            self.manual_kelvin_display = settings.manual_kelvin;
            self.manual_slider.update(cx, |state, cx| {
                state.set_value(f32::from(settings.manual_kelvin), window, cx);
            });
        }
        if self.dragging_slider != Some(PreviewTarget::Day)
            && self.day_kelvin_display != settings.day_kelvin
        {
            self.day_kelvin_display = settings.day_kelvin;
            self.day_slider.update(cx, |state, cx| {
                state.set_value(f32::from(settings.day_kelvin), window, cx);
            });
        }
        if self.dragging_slider != Some(PreviewTarget::Night)
            && self.night_kelvin_display != settings.night_kelvin
        {
            self.night_kelvin_display = settings.night_kelvin;
            self.night_slider.update(cx, |state, cx| {
                state.set_value(f32::from(settings.night_kelvin), window, cx);
            });
        }

        let start_time = minutes_to_naive_time(settings.night_start_minutes);
        if self.night_start.read(cx).time() != start_time {
            self.night_start
                .update(cx, |state, cx| state.set_time(start_time, window, cx));
        }
        let end_time = minutes_to_naive_time(settings.night_end_minutes);
        if self.night_end.read(cx).time() != end_time {
            self.night_end
                .update(cx, |state, cx| state.set_time(end_time, window, cx));
        }
        if self.transition.read(cx).selected_value() != Some(&settings.transition_minutes) {
            self.transition.update(cx, |state, cx| {
                state.set_selected_value(&settings.transition_minutes, window, cx);
            });
        }
    }

    fn render_presets(
        &self,
        target: PreviewTarget,
        active_kelvin: u16,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let heading = match target {
            PreviewTarget::Night => "夜间快捷预设",
            _ => "快捷预设",
        };
        v_flex()
            .debug_selector(|| "blue-light-presets".into())
            .w_full()
            .gap_2()
            .child(
                Label::new(heading)
                    .text_xs()
                    .text_color(Theme::active(cx).text_secondary),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(COLOR_TEMPERATURE_PRESETS.iter().map(|preset| {
                        let kelvin = preset.kelvin;
                        let is_selected = active_kelvin == kelvin;
                        let owner = self.owner.downgrade();
                        let id = format!("blue-light-preset-{kelvin}");
                        let button = Button::new(SharedString::from(id.clone()))
                            .debug_selector(move || id.clone())
                            .small()
                            .label(format!("{} {}K", preset.label, kelvin))
                            .disabled(disabled)
                            .on_click(move |_, _, cx| {
                                let owner = owner.clone();
                                cx.defer(move |cx| {
                                    if let Some(owner) = owner.upgrade() {
                                        owner.update(cx, |app, cx| {
                                            let mut next = app.settings().clone();
                                            match target {
                                                PreviewTarget::Manual => {
                                                    next.manual_kelvin = kelvin
                                                }
                                                PreviewTarget::Day => next.day_kelvin = kelvin,
                                                PreviewTarget::Night => next.night_kelvin = kelvin,
                                            }
                                            app.commit_settings(next, cx);
                                        });
                                    }
                                });
                            });
                        if is_selected {
                            button.primary().into_any_element()
                        } else {
                            button.outline().into_any_element()
                        }
                    })),
            )
            .into_any_element()
    }
}

impl Render for BlueLightFilterSettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::theme::observe_theme(window, cx);
        let theme = Theme::active(cx);
        let settings = self.owner.read(cx).settings().clone();
        let status = self.owner.read(cx).status();
        let paused = status.paused_remaining_minutes.is_some();

        let (status_tag, status_summary) = if !status.enabled {
            (
                Tag::secondary().small().child("已停用"),
                "未启用防蓝光护眼".to_string(),
            )
        } else if let Some(minutes) = status.paused_remaining_minutes {
            (
                Tag::warning().small().child("已暂停"),
                format!("临时暂停中，约 {minutes} 分钟后自动恢复（当前 6500 K）"),
            )
        } else if status.fullscreen_suppressed {
            (
                Tag::info().small().child("全屏已暂停"),
                "检测到全屏应用，已临时还原 6500 K".to_string(),
            )
        } else if status.native_state == BlueLightFilterNativeState::Failed {
            (
                Tag::danger().small().child("异常"),
                format!("目标 {} K，等待重试", status.effective_kelvin),
            )
        } else {
            (
                Tag::success().small().child("已生效"),
                format!(
                    "当前 {} K · {}",
                    status.effective_kelvin,
                    status.schedule_phase.label()
                ),
            )
        };

        let pause_owner = self.owner.downgrade();
        let pause_button = Button::new("blue-light-pause-toggle")
            .debug_selector(|| "blue-light-pause-toggle".into())
            .small()
            .outline()
            .label(if paused {
                "立即恢复"
            } else {
                "暂停 1 小时"
            })
            .disabled(!status.enabled)
            .on_click(move |_, _, cx| {
                let owner = pause_owner.clone();
                cx.defer(move |cx| {
                    if let Some(owner) = owner.upgrade() {
                        owner.update(cx, |app, cx| {
                            if paused {
                                app.resume_from_pause(cx);
                            } else {
                                app.pause_one_hour(cx);
                            }
                        });
                    }
                });
            });

        let mode_index = match settings.mode {
            BlueLightFilterMode::Manual => 0,
            BlueLightFilterMode::Scheduled => 1,
        };
        let mode_owner = self.owner.downgrade();
        let mode_tabs = div()
            .debug_selector(|| "blue-light-mode".into())
            .w_full()
            .child(
                TabBar::new("blue-light-mode")
                    .segmented()
                    .small()
                    .selected_index(mode_index)
                    .on_click(move |ix: &usize, _, cx| {
                        let target_mode = if *ix == 1 {
                            BlueLightFilterMode::Scheduled
                        } else {
                            BlueLightFilterMode::Manual
                        };
                        let owner = mode_owner.clone();
                        cx.defer(move |cx| {
                            if let Some(owner) = owner.upgrade() {
                                owner.update(cx, |app, cx| {
                                    let mut next = app.settings().clone();
                                    if next.mode != target_mode {
                                        next.mode = target_mode;
                                        // Ensure equal bounds never block switching into Scheduled mode.
                                        if next.mode == BlueLightFilterMode::Scheduled
                                            && next.night_start_minutes == next.night_end_minutes
                                        {
                                            next.night_start_minutes =
                                            nxtools_core::BLUE_LIGHT_DEFAULT_NIGHT_START_MINUTES;
                                            next.night_end_minutes =
                                                nxtools_core::BLUE_LIGHT_DEFAULT_NIGHT_END_MINUTES;
                                        }
                                        app.commit_settings(next, cx);
                                    }
                                });
                            }
                        });
                    })
                    .child(Tab::new().flex_1().label("手动"))
                    .child(Tab::new().flex_1().label("定时")),
            );

        let fullscreen_owner = self.owner.downgrade();
        let fullscreen_switch = div()
            .debug_selector(|| "blue-light-fullscreen-switch".into())
            .flex_none()
            .child(
                Switch::new("blue-light-fullscreen-switch")
                    .small()
                    .checked(settings.suppress_in_fullscreen)
                    .accessibility_label("全屏应用自动暂停")
                    .on_change(move |requested: &bool, _, cx| {
                        let requested = *requested;
                        let owner = fullscreen_owner.clone();
                        cx.defer(move |cx| {
                            if let Some(owner) = owner.upgrade() {
                                owner.update(cx, |app, cx| {
                                    let mut next = app.settings().clone();
                                    if next.suppress_in_fullscreen != requested {
                                        next.suppress_in_fullscreen = requested;
                                        app.commit_settings(next, cx);
                                    }
                                });
                            }
                        });
                    }),
            );

        let label_width = label_lane_width(window);

        let mode_body: AnyElement = match settings.mode {
            BlueLightFilterMode::Manual => GroupBox::new()
                .outline()
                .child(
                    v_flex()
                        .w_full()
                        .gap_4()
                        .child(render_temperature_slider(
                            "blue-light-manual-slider",
                            "屏幕色温",
                            self.manual_kelvin_display,
                            &self.manual_slider,
                            false,
                            cx,
                        ))
                        .child(self.render_presets(
                            PreviewTarget::Manual,
                            self.manual_kelvin_display,
                            false,
                            cx,
                        )),
                )
                .into_any_element(),
            BlueLightFilterMode::Scheduled => v_flex()
                .w_full()
                .gap_3()
                .child(
                    GroupBox::new().outline().child(
                        Form::horizontal()
                            .small()
                            .label_width(label_width)
                            .child(compact_field(
                                "blue-light-night-start-label",
                                "blue-light-night-start-help",
                                "blue-light-night-start-control",
                                "夜间开始",
                                "到达该时间后平滑过渡至夜间色温，支持跨午夜时段。",
                                TimeField::new(&self.night_start).small().w(px(96.0)),
                            ))
                            .child(compact_field(
                                "blue-light-night-end-label",
                                "blue-light-night-end-help",
                                "blue-light-night-end-control",
                                "夜间结束",
                                "到达该时间后平滑过渡回白天色温。",
                                TimeField::new(&self.night_end).small().w(px(96.0)),
                            ))
                            .child(compact_field(
                                "blue-light-transition-label",
                                "blue-light-transition-help",
                                "blue-light-transition-control",
                                "过渡时长",
                                "白天与夜间色温之间渐变切换耗时。",
                                div()
                                    .debug_selector(|| "blue-light-transition-select".into())
                                    .w(px(124.0))
                                    .child(
                                        Select::new(&self.transition)
                                            .small()
                                            .accessibility_label("过渡时长"),
                                    ),
                            )),
                    ),
                )
                .child(
                    GroupBox::new().outline().child(
                        v_flex()
                            .w_full()
                            .gap_4()
                            .child(render_temperature_slider(
                                "blue-light-day-slider",
                                "白天色温",
                                self.day_kelvin_display,
                                &self.day_slider,
                                false,
                                cx,
                            ))
                            .child(render_temperature_slider(
                                "blue-light-night-slider",
                                "夜间色温",
                                self.night_kelvin_display,
                                &self.night_slider,
                                false,
                                cx,
                            ))
                            .child(self.render_presets(
                                PreviewTarget::Night,
                                self.night_kelvin_display,
                                false,
                                cx,
                            )),
                    ),
                )
                .into_any_element(),
        };

        v_flex()
            .debug_selector(|| "blue-light-settings-body".into())
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .debug_selector(|| "blue-light-status-row".into())
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(status_tag)
                            .child(
                                div()
                                    .debug_selector(|| "blue-light-status-text".into())
                                    .flex_1()
                                    .min_w_0()
                                    .child(Label::new(status_summary).text_sm().truncate()),
                            ),
                    )
                    .child(pause_button),
            )
            .child(mode_tabs)
            .child(mode_body)
            .child(
                GroupBox::new().outline().child(
                    Form::horizontal()
                        .small()
                        .label_width(label_width)
                        .child(compact_field(
                            "blue-light-fullscreen-label",
                            "blue-light-fullscreen-help",
                            "blue-light-fullscreen-control",
                            "全屏应用自动暂停",
                            "检测到独占或无边框全屏游戏/视频时自动还原原色，退出后自动恢复。",
                            fullscreen_switch,
                        )),
                ),
            )
            .when_some(status.fallback_notice, |view, notice| {
                view.child(Alert::warning("blue-light-fallback-notice", notice))
            })
            .when_some(status.error, |view, err| {
                view.child(Alert::warning("blue-light-error", err))
            })
            .child(
                Label::new("提示：若同时开启 Windows 系统自带「夜间模式」，暖色效果会叠加。停用或退出软件时将自动还原屏幕原色。")
                    .text_xs()
                    .text_color(theme.text_secondary),
            )
    }
}

/// Exact official GPUI Kit v0.10.0 `slider_story.rs` "Color temperature" composition:
/// theme-derived two-segment pill color scale placed directly above a regular official `Slider`.
fn render_temperature_slider(
    selector: &'static str,
    title: &'static str,
    kelvin: u16,
    slider: &Entity<SliderState>,
    disabled: bool,
    cx: &App,
) -> AnyElement {
    let kit_theme = cx.theme();
    let neutral_temperature = if kit_theme.mode.is_dark() {
        kit_theme.foreground
    } else {
        kit_theme.background
    };
    let warm_temperature = neutral_temperature.blend(kit_theme.warning.opacity(0.85));
    let cool_temperature = neutral_temperature.blend(kit_theme.info.opacity(0.65));
    let temperature_radius = kit_theme.radius_full();

    v_flex()
        .debug_selector(move || selector.into())
        .w_full()
        .gap_3()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .child(div().text_sm().font_medium().child(title))
                .child(
                    div()
                        .debug_selector(move || format!("{selector}-value"))
                        .text_sm()
                        .text_color(kit_theme.muted_foreground)
                        .child(format!("{kelvin} K")),
                ),
        )
        .child(
            h_flex()
                .debug_selector(move || format!("{selector}-scale"))
                .w_full()
                .h_3()
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .corner_radii(Corners {
                            top_left: temperature_radius,
                            top_right: px(0.),
                            bottom_right: px(0.),
                            bottom_left: temperature_radius,
                        })
                        .bg(linear_gradient(
                            90.,
                            linear_color_stop(warm_temperature, 0.),
                            linear_color_stop(neutral_temperature, 1.),
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .corner_radii(Corners {
                            top_left: px(0.),
                            top_right: temperature_radius,
                            bottom_right: temperature_radius,
                            bottom_left: px(0.),
                        })
                        .bg(linear_gradient(
                            90.,
                            linear_color_stop(neutral_temperature, 0.),
                            linear_color_stop(cool_temperature, 1.),
                        )),
                ),
        )
        .child(
            Slider::new(slider)
                .accessibility_label(title)
                .disabled(disabled),
        )
        .into_any_element()
}

fn slider_kelvin(raw: f32) -> u16 {
    let clamped = raw.round().clamp(
        f32::from(BLUE_LIGHT_MIN_KELVIN),
        f32::from(BLUE_LIGHT_MAX_KELVIN),
    ) as u16;
    let offset = clamped - BLUE_LIGHT_MIN_KELVIN;
    let snapped =
        ((offset + BLUE_LIGHT_STEP_KELVIN / 2) / BLUE_LIGHT_STEP_KELVIN) * BLUE_LIGHT_STEP_KELVIN;
    (BLUE_LIGHT_MIN_KELVIN + snapped).min(BLUE_LIGHT_MAX_KELVIN)
}

fn label_lane_width(window: &Window) -> gpui_kit::Pixels {
    let rem = window.rem_size();
    let label = ordinary_rem(220.0).to_pixels(rem);
    let controls = ordinary_rem(160.0).to_pixels(rem);
    let insets = ordinary_rem(56.0).to_pixels(rem);
    label.min((window.viewport_size().width - insets - controls).max(px(120.0)))
}

fn compact_field(
    title_id: &'static str,
    help_id: &'static str,
    control_id: &'static str,
    title: &'static str,
    help: &'static str,
    control: impl IntoElement,
) -> Field {
    Field::new()
        .items_center()
        .gap_0()
        .label_fn(move |_, _| {
            div()
                .min_w_0()
                .min_h(ordinary_rem(FEATURE_WINDOW_TITLE_LANE_HEIGHT))
                .flex()
                .items_center()
                .gap_1()
                .text_sm()
                .child(div().debug_selector(move || title_id.into()).child(title))
                .child(description_help(help_id, help))
        })
        .child(
            div()
                .debug_selector(move || control_id.into())
                .w_full()
                .min_h(ordinary_rem(FEATURE_WINDOW_TITLE_LANE_HEIGHT))
                .flex()
                .items_center()
                .justify_end()
                .child(control),
        )
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, path::PathBuf, rc::Rc};

    use gpui_kit::{
        AppContext as _, Modifiers, TestAppContext, VisualTestContext, WeakEntity, size,
    };
    use nxtools_core::{AppConfig, BlueLightFilterMode, BlueLightFilterSettings, SystemSettings};

    use super::*;
    use crate::main_window::{MainWindow, MainWindowShellContext};
    use crate::notifications::NotificationCenter;
    use crate::tools::blue_light_filter::BlueLightFilterApplication;

    fn settle(surface: &mut VisualTestContext) {
        surface.run_until_parked();
        surface.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        surface.run_until_parked();
        surface.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }

    fn settings_fixture(
        cx: &mut TestAppContext,
        initial: BlueLightFilterSettings,
    ) -> (
        tempfile::TempDir,
        PathBuf,
        Entity<BlueLightFilterApplication>,
        Entity<BlueLightFilterSettingsView>,
        &mut VisualTestContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(crate::theme::apply_component_theme);
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().expect("blue light ui fixture dir");
        let config_path = dir.path().join("config.json");
        let config = AppConfig {
            blue_light_filter: initial,
            ..Default::default()
        };
        config.save_to(&config_path).expect("seed config");

        let (bridge, endpoint) = nxtools_ipc::platform_bridge(64);
        endpoint.set_connected_for_contract_test(true);
        let owner = cx
            .new(|_| BlueLightFilterApplication::new(Rc::new(bridge), config, config_path.clone()));
        let owner_for_window = owner.clone();
        let mut view_holder: Option<Entity<BlueLightFilterSettingsView>> = None;
        let (_, surface) = cx.add_window_view(|window, cx| {
            let view =
                cx.new(|cx| BlueLightFilterSettingsView::new(owner_for_window.clone(), window, cx));
            view_holder = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        surface.simulate_resize(size(px(520.0), px(540.0)));
        settle(surface);
        (
            dir,
            config_path,
            owner,
            view_holder.expect("settings view created"),
            surface,
        )
    }

    #[gpui::test]
    fn settings_view_renders_official_temperature_slider_presets_schedule_and_pause(
        cx: &mut TestAppContext,
    ) {
        let (_dir, config_path, owner, _view, surface) = settings_fixture(
            cx,
            BlueLightFilterSettings {
                enabled: true,
                ..Default::default()
            },
        );

        // Verify the official Color temperature scale sits cleanly above the regular Slider.
        let container = surface
            .debug_bounds("blue-light-manual-slider")
            .expect("manual temperature slider container");
        let scale = surface
            .debug_bounds("blue-light-manual-slider-scale")
            .expect("color temperature scale bar");
        assert!(scale.size.width > px(200.0) && scale.size.height > px(0.0));
        assert!(
            container.bottom() > scale.bottom() + px(12.0),
            "official Slider must sit beneath the color scale bar, not overlapped on top"
        );

        // Click 2700 K preset -> commits 2700 K to settings and config.
        let preset_2700 = surface
            .debug_bounds("blue-light-preset-2700")
            .expect("2700K preset button");
        surface.simulate_click(preset_2700.center(), Modifiers::default());
        settle(surface);
        assert_eq!(
            surface.read(|cx| owner.read(cx).settings().manual_kelvin),
            2700
        );
        assert_eq!(
            AppConfig::load_from(&config_path)
                .expect("reload")
                .blue_light_filter
                .manual_kelvin,
            2700
        );

        // Click Pause 1 hour -> runtime pause without modifying persisted enabled flag.
        let pause_btn = surface
            .debug_bounds("blue-light-pause-toggle")
            .expect("pause button");
        surface.simulate_click(pause_btn.center(), Modifiers::default());
        settle(surface);
        assert!(
            surface.read(|cx| owner.read(cx).status().paused_remaining_minutes.is_some()),
            "clicking pause enables 1-hour runtime pause"
        );
        // Click again -> resumes immediately.
        let resume_btn = surface
            .debug_bounds("blue-light-pause-toggle")
            .expect("resume button");
        surface.simulate_click(resume_btn.center(), Modifiers::default());
        settle(surface);
        assert!(
            surface.read(|cx| owner.read(cx).status().paused_remaining_minutes.is_none()),
            "clicking resume exits runtime pause"
        );

        // Toggle fullscreen auto-pause switch.
        let fs_switch = surface
            .debug_bounds("blue-light-fullscreen-switch")
            .expect("fullscreen switch");
        surface.simulate_click(fs_switch.center(), Modifiers::default());
        settle(surface);
        assert!(!surface.read(|cx| owner.read(cx).settings().suppress_in_fullscreen));

        // Switch to Scheduled mode -> verifies TimeField controls and both day/night color scales render.
        surface.update(|_, cx| {
            owner.update(cx, |app, cx| {
                let mut next = app.settings().clone();
                next.mode = BlueLightFilterMode::Scheduled;
                app.commit_settings(next, cx);
            });
        });
        settle(surface);
        assert!(
            surface
                .debug_bounds("blue-light-night-start-control")
                .is_some(),
            "scheduled night start TimeField must render"
        );
        assert!(
            surface
                .debug_bounds("blue-light-night-end-control")
                .is_some(),
            "scheduled night end TimeField must render"
        );
        assert!(
            surface
                .debug_bounds("blue-light-transition-select")
                .is_some(),
            "scheduled transition Select must render"
        );
        assert!(
            surface
                .debug_bounds("blue-light-day-slider-scale")
                .is_some()
                && surface
                    .debug_bounds("blue-light-night-slider-scale")
                    .is_some(),
            "both daytime and nighttime official color scales must render"
        );
    }

    #[gpui::test]
    fn other_tools_page_renders_blue_light_card_and_configure_does_not_bubble(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(crate::theme::apply_component_theme);
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().expect("tools card fixture");
        let config_path = dir.path().join("config.json");
        let config = AppConfig::default();
        config.save_to(&config_path).expect("save config");
        let (bridge, _endpoint) = nxtools_ipc::platform_bridge(32);
        let owner =
            cx.new(|_| BlueLightFilterApplication::new(Rc::new(bridge), config, config_path));
        cx.update(|cx| crate::tools::blue_light_filter::register(owner, cx));
        let notifications = cx.new(|_| NotificationCenter::default());
        let (_, surface) = cx.add_window_view(move |window, cx| {
            let main = cx.new(|cx| {
                MainWindow::new(
                    WeakEntity::new_invalid(),
                    WeakEntity::new_invalid(),
                    WeakEntity::new_invalid(),
                    MainWindowShellContext {
                        settings: None,
                        platform: None,
                        system_settings: Rc::new(RefCell::new(SystemSettings::default())),
                    },
                    notifications,
                    window,
                    cx,
                )
            });
            gpui_kit::base::Root::new(main, window, cx)
        });
        surface.simulate_resize(size(px(1060.0), px(650.0)));
        settle(surface);

        let tools_nav = surface
            .debug_bounds("main-module-其他工具")
            .expect("other tools nav");
        surface.simulate_click(tools_nav.center(), Modifiers::default());
        settle(surface);

        let card = surface
            .debug_bounds("tool-blue-light-filter-card")
            .expect("blue light other-tools card");
        assert_eq!(
            card.size,
            size(
                px(crate::main_window::tools_page::TOOL_CARD_WIDTH),
                px(crate::main_window::tools_page::TOOL_CARD_HEIGHT),
            )
        );

        let switch = surface
            .debug_bounds("tool-blue-light-filter-switch")
            .expect("blue light card switch");
        surface.simulate_click(switch.center(), Modifiers::default());
        settle(surface);
        assert!(surface.read(|cx| {
            crate::tools::blue_light_filter::current(cx)
                .expect("registered owner")
                .read(cx)
                .settings()
                .enabled
        }));

        // Clicking Configure must not bubble to toggle the card back off.
        let configure = surface
            .debug_bounds("tool-blue-light-filter-configure")
            .expect("blue light configure button");
        surface.simulate_click(configure.center(), Modifiers::default());
        settle(surface);
        assert!(
            surface.read(|cx| {
                crate::tools::blue_light_filter::current(cx)
                    .expect("registered owner")
                    .read(cx)
                    .settings()
                    .enabled
            }),
            "Configure click must stop propagation and keep enabled state"
        );
    }
}
