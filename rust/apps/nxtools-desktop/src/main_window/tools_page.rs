//! The Tools workspace lists every currently registered tool in continuous rows
//! and opens one settings window per tool. Presentation never changes persistence.

use super::*;
use crate::ui::components::settings::{
    FeatureSettingsWindowIds, FeatureSettingsWindowSpec, feature_settings_window,
};
use crate::ui::metrics::{FEATURE_WINDOW_TITLE_LANE_HEIGHT, ordinary_rem};
use gpui_kit::component::IndexPath;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::form::{Field, Form};
use gpui_kit::component::input::{NumberInput, NumberInputEvent, StepAction};
use gpui_kit::component::label::Label;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::{
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions, size,
};
use nxtools_core::LinkPanelPosition;
mod blue_light_filter_settings;
mod currency_settings;
mod desktop_management_settings;
pub(super) mod floating_assistant_settings;
mod mouse_gestures_settings;
mod selection_dot_settings;

/// Horizontal tool card footprint in the Other Tools grid (2 columns at 920px, 3 at 1060px).
pub(crate) const TOOL_CARD_WIDTH: f32 = 272.0;
pub(crate) const TOOL_CARD_HEIGHT: f32 = 132.0;

/// Stable tool identity and copy shared by the workspace and settings window.
#[derive(Clone, Copy)]
struct ToolCard {
    id: &'static str,
    title: &'static str,
    summary: &'static str,
    description: &'static str,
    icon: MaterialIcon,
}

fn tool_card_artwork(id: &str) -> Option<Arc<gpui_kit::Image>> {
    use std::sync::LazyLock;
    macro_rules! cached_png {
        ($path:literal) => {{
            static IMAGE: LazyLock<Arc<gpui_kit::Image>> = LazyLock::new(|| {
                Arc::new(gpui_kit::Image::from_bytes(
                    gpui_kit::ImageFormat::Png,
                    include_bytes!($path).to_vec(),
                ))
            });
            Arc::clone(&IMAGE)
        }};
    }
    match id {
        "tool-link-detector" => Some(cached_png!("../../assets/icons/tools/link-detector.png")),
        "tool-currency" => Some(cached_png!("../../assets/icons/tools/currency.png")),
        "tool-floating-assistant" => Some(cached_png!(
            "../../assets/icons/tools/floating-assistant.png"
        )),
        "tool-desktop-management" => Some(cached_png!(
            "../../assets/icons/tools/desktop-management.png"
        )),
        "tool-mouse-gestures" => Some(cached_png!("../../assets/icons/tools/mouse-gestures.png")),
        "tool-blue-light-filter" => Some(cached_png!(
            "../../assets/icons/tools/blue-light-filter.png"
        )),
        "tool-markdown-reader" => Some(cached_png!("../../assets/icons/tools/markdown-reader.png")),
        _ => None,
    }
}
fn link_panel_position_label(position: LinkPanelPosition) -> &'static str {
    match position {
        LinkPanelPosition::TopLeft => "左上角",
        LinkPanelPosition::Center => "中间",
        LinkPanelPosition::TopRight => "右上角",
    }
}

#[derive(Clone)]
pub(super) struct PositionChoice(LinkPanelPosition);
impl SelectItem for PositionChoice {
    type Value = LinkPanelPosition;
    fn title(&self) -> gpui_kit::SharedString {
        link_panel_position_label(self.0).into()
    }
    fn value(&self) -> &Self::Value {
        &self.0
    }
}

struct ToolSettingInputs {
    dwell: Entity<InputState>,
    position: Entity<SelectState<Vec<PositionChoice>>>,
    _subscriptions: Vec<Subscription>,
}
/// One information/control grid; controls use the remaining width and their
/// released geometry rather than a fixed 24px control box.
const TOOL_SETTINGS_INFORMATION_WIDTH: f32 = 264.0;

/// One Form label lane, yielding ordinary width to its controls inside the fixed client.
fn tool_settings_label_width(window: &Window) -> gpui_kit::Pixels {
    let rem = window.rem_size();
    let label = ordinary_rem(TOOL_SETTINGS_INFORMATION_WIDTH).to_pixels(rem);
    let controls = ordinary_rem(168.0).to_pixels(rem);
    let insets = ordinary_rem(24.0).to_pixels(rem);
    // Released Small Field has a 4px horizontal label/control gap.
    label.min((window.viewport_size().width - insets - px(4.0) - controls).max(px(0.0)))
}
/// The original link panel dwell range and step.
const DWELL_MIN_SECONDS: u64 = 2;
const DWELL_MAX_SECONDS: u64 = 60;
const DWELL_STEP_SECONDS: u64 = 2;
fn compact_tool_field(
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
                .child(crate::ui::components::tooltip::description_help(
                    help_id, help,
                ))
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

fn tool_status(theme: Theme, enabled: bool, selector: &'static str) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(
            div()
                .debug_selector(move || selector.into())
                .size(px(6.0))
                .child(
                    gpui_kit::component::badge::Badge::new()
                        .dot()
                        .color(if enabled {
                            theme.success
                        } else {
                            theme.text_muted
                        })
                        .child(div().size(px(6.0))),
                ),
        )
        .child(
            Label::new(if enabled { "已启用" } else { "已停用" })
                .text_xs()
                .text_color(theme.text_secondary),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_tool_card(
    card: ToolCard,
    accessibility_label: &'static str,
    action_label: &'static str,
    enabled: bool,
    focus: &gpui_kit::FocusHandle,
    theme: Theme,
    window: &Window,
    cx: &mut Context<MainWindow>,
    on_toggle_switch: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    render_tool_card_with_extra_action(
        card,
        accessibility_label,
        action_label,
        enabled,
        focus,
        theme,
        window,
        cx,
        on_toggle_switch,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_tool_card_with_extra_action(
    card: ToolCard,
    accessibility_label: &'static str,
    action_label: &'static str,
    enabled: bool,
    focus: &gpui_kit::FocusHandle,
    theme: Theme,
    window: &Window,
    cx: &mut Context<MainWindow>,
    on_toggle_switch: impl Fn(&bool, &mut Window, &mut App) + 'static,
    extra_action: Option<AnyElement>,
) -> AnyElement {
    let id = card.id;
    let item_id = format!("{id}-item");
    let switch_id = format!("{id}-switch");
    let switch_wrap_id = format!("{id}-switch-wrap");
    let configure_id = format!("{id}-configure");
    let status_dot_id: &'static str = match id {
        "tool-link-detector" => "tool-link-detector-status-dot",
        "tool-currency" => "tool-currency-status-dot",
        "tool-floating-assistant" => "tool-floating-assistant-status-dot",
        "tool-desktop-management" => "tool-desktop-management-status-dot",
        "tool-mouse-gestures" => "tool-mouse-gestures-status-dot",
        "tool-blue-light-filter" => "tool-blue-light-filter-status-dot",
        "tool-selection-dot" => "tool-selection-dot-status-dot",
        _ => "tool-markdown-reader-status-dot",
    };
    let on_open_card = cx.listener(move |_, _, window, cx| {
        cx.defer_in(window, move |this, _, cx| {
            open_tool_settings_window(this, card, cx);
            cx.notify();
        });
    });
    focused_action(id, focus, theme, false, window, cx, on_open_card)
        .debug_selector(move || format!("{id}-card"))
        .tooltip(move |window, cx| Tooltip::new(card.description).build(window, cx))
        .w(px(TOOL_CARD_WIDTH))
        .h(px(TOOL_CARD_HEIGHT))
        .flex_none()
        .child(
            ListItem::new(gpui_kit::SharedString::from(item_id))
                .accessibility_label(accessibility_label)
                .size_full()
                .rounded_lg()
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border)
                .p_3()
                .child(
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .gap_2()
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
                                            div()
                                                .debug_selector(move || format!("{id}-icon"))
                                                .size(px(28.0))
                                                .flex_none()
                                                .rounded_md()
                                                .bg(theme.surface_hover)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    if let Some(artwork) = tool_card_artwork(id) {
                                                        gpui_kit::img(artwork)
                                                            .size(px(20.0))
                                                            .when(!enabled, |image| {
                                                                image.opacity(0.58)
                                                            })
                                                            .into_any_element()
                                                    } else {
                                                        Icon::new(card.icon)
                                                            .size(px(18.0))
                                                            .text_color(if enabled {
                                                                theme.accent
                                                            } else {
                                                                theme.text_secondary
                                                            })
                                                            .into_any_element()
                                                    },
                                                ),
                                        )
                                        .child(
                                            div()
                                                .debug_selector(move || format!("{id}-title"))
                                                .flex_1()
                                                .min_w_0()
                                                .child(
                                                    Label::new(card.title)
                                                        .text_sm()
                                                        .font_semibold()
                                                        .truncate(),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(gpui_kit::SharedString::from(switch_wrap_id))
                                        .debug_selector(move || format!("{id}-switch"))
                                        .flex_none()
                                        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(|_, _, cx| cx.stop_propagation())
                                        .child(
                                            Switch::new(gpui_kit::SharedString::from(switch_id))
                                                .small()
                                                .checked(enabled)
                                                .accessibility_label(format!("启用{}", card.title))
                                                .on_change(on_toggle_switch),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .debug_selector(move || format!("{id}-description"))
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .overflow_hidden()
                                .text_xs()
                                .line_height(px(16.0))
                                .text_color(theme.text_muted)
                                .child(card.summary),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .debug_selector(move || format!("{id}-status"))
                                        .child(tool_status(theme, enabled, status_dot_id)),
                                )
                                .child(
                                    div()
                                        .id(gpui_kit::SharedString::from(format!("{id}-actions")))
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(|_, _, cx| cx.stop_propagation())
                                        .when_some(extra_action, |row, action| row.child(action))
                                        .child(
                                            Button::new(gpui_kit::SharedString::from(configure_id))
                                                .debug_selector(move || format!("{id}-configure"))
                                                .label(action_label)
                                                .small()
                                                .outline()
                                                .on_click(cx.listener(move |_, _, window, cx| {
                                                    cx.stop_propagation();
                                                    cx.defer_in(window, move |this, _, cx| {
                                                        open_tool_settings_window(this, card, cx);
                                                        cx.notify();
                                                    });
                                                })),
                                        ),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

pub(crate) fn render_tools(
    this: &mut MainWindow,
    window: &mut Window,
    cx: &mut Context<MainWindow>,
) -> AnyElement {
    let theme = this.theme;
    let enabled = this
        .clipboard
        .upgrade()
        .map(|application| application.read(cx).link_detector_enabled())
        .unwrap_or_default();
    let card = ToolCard {
        id: "tool-link-detector",
        title: "链接识别",
        summary: "复制后自动识别网址与文件路径，快捷打开或单独复制",
        description: "复制内容后识别网页链接及现有文件路径；点击打开，也可单独复制链接或路径",
        icon: MaterialIcon::Language,
    };
    let focus = this.tool_focus.clone();
    let switch_enabled = cx.listener(move |this, requested: &bool, _, cx| {
        let requested = *requested;
        let clipboard = this.clipboard.clone();
        cx.defer(move |cx| {
            if let Some(clipboard) = clipboard.upgrade() {
                clipboard.update(cx, |application, cx| {
                    application.set_link_detector_enabled(requested, cx);
                });
            }
        });
    });
    let entry = render_tool_card(
        card,
        "链接识别工具",
        "配置…",
        enabled,
        &focus,
        theme,
        window,
        cx,
        switch_enabled,
    );
    let viewport_width = f32::from(window.viewport_size().width);
    let rem_px = f32::from(window.rem_size());
    let horizontal_padding = rem_px * 2.0; // p_4 on both left and right
    let content_width = (viewport_width - 176.0 - horizontal_padding).max(TOOL_CARD_WIDTH);
    let card_width = TOOL_CARD_WIDTH;
    let card_gap = rem_px * 0.75; // gap_3
    let card_count = 8_usize;
    let columns = (((content_width + card_gap) / (card_width + card_gap)).floor() as usize)
        .clamp(1, card_count);
    let grid_width = columns as f32 * card_width + (columns - 1) as f32 * card_gap;
    div()
        .id("tools-page")
        .debug_selector(|| "tools-page".into())
        .size_full()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(theme.canvas)
        .child(
            ModuleHeader::new(
                "tools-module-header",
                "tools-module-header-title",
                "tools-module-header-metadata",
                "其他工具",
                "按需启用与配置",
            )
            .render(theme),
        )
        .child(
            div()
                .id("tools-content")
                .debug_selector(|| "tools-content".into())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&this.tools_scroll)
                .p_4()
                .child(
                    div().w_full().flex().justify_center().child(
                        div()
                            .debug_selector(|| "tools-grid".into())
                            .w(px(grid_width))
                            .flex()
                            .flex_wrap()
                            .items_start()
                            .gap_3()
                            .child(entry)
                            .child(currency_settings::render_card(this, window, cx))
                            .child(floating_assistant_settings::render_card(this, window, cx))
                            .child(desktop_management_settings::render_card(this, window, cx))
                            .child(mouse_gestures_settings::render_card(this, window, cx))
                            .child(blue_light_filter_settings::render_card(this, window, cx))
                            .child(selection_dot_settings::render_card(this, window, cx))
                            .child(markdown_reader_card(this, window, cx)),
                    ),
                ),
        )
        .into_any_element()
}

const MARKDOWN_READER_CARD: ToolCard = ToolCard {
    id: "tool-markdown-reader",
    title: "Markdown 阅读器",
    summary: "独立窗口预览与分栏编辑 Markdown，支持关联 .md 文件",
    description: "配置 Markdown 阅读器、默认排版与 Windows 文件关联",
    icon: MaterialIcon::TextFields,
};

fn markdown_reader_card(
    this: &MainWindow,
    window: &Window,
    cx: &mut Context<MainWindow>,
) -> AnyElement {
    let theme = this.theme;
    let enabled = crate::tools::markdown_reader::enabled(cx);
    let platform = this.platform.clone();
    let open_platform = platform.clone();
    let switch_toggle = cx.listener(move |_, requested: &bool, window, cx| {
        let requested = *requested;
        let platform = platform.clone();
        window.defer(cx, move |window, cx| {
            crate::tools::markdown_reader::request_enabled(
                requested,
                platform.as_deref(),
                window.window_handle(),
                cx,
            );
        });
    });
    let open_button = Button::new("tool-markdown-reader-open")
        .debug_selector(|| "tool-markdown-reader-open".into())
        .label("打开")
        .small()
        .outline()
        .disabled(!enabled)
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let platform = open_platform.clone();
            window.defer(cx, move |_, cx| {
                crate::tools::markdown_reader::show(platform, cx);
            });
        })
        .into_any_element();
    render_tool_card_with_extra_action(
        MARKDOWN_READER_CARD,
        "Markdown 阅读器",
        "配置…",
        enabled,
        &this.markdown_reader_tool_focus,
        theme,
        window,
        cx,
        switch_toggle,
        Some(open_button),
    )
}

/// Settings for the tool opened from the grid card.
pub(crate) struct ToolSettingsWindowBody {
    title: &'static str,
    description: &'static str,
    enabled: bool,
    auto_hide_seconds: u64,
    position: LinkPanelPosition,
    inputs: Option<ToolSettingInputs>,
    clipboard: gpui_kit::WeakEntity<ClipboardApplication>,
}

impl ToolSettingsWindowBody {
    #[cfg(test)]
    pub(super) fn foundation_fixture() -> Self {
        Self {
            title: "链接识别",
            description: "复制内容后识别网页链接及现有文件路径；点击打开，也可单独复制链接或路径",
            enabled: false,
            auto_hide_seconds: 6,
            position: LinkPanelPosition::Center,
            inputs: None,
            clipboard: gpui_kit::WeakEntity::new_invalid(),
        }
    }
    #[cfg(test)]
    pub(super) fn dwell_input(&self) -> Entity<InputState> {
        self.inputs
            .as_ref()
            .expect("initialized controls")
            .dwell
            .clone()
    }

    #[cfg(test)]
    pub(super) fn position_input(&self) -> Entity<SelectState<Vec<PositionChoice>>> {
        self.inputs
            .as_ref()
            .expect("initialized controls")
            .position
            .clone()
    }

    #[cfg(test)]
    pub(super) fn foundation_values(&self) -> (bool, u64, LinkPanelPosition) {
        (self.enabled, self.auto_hide_seconds, self.position)
    }

    fn ensure_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inputs.is_some() {
            return;
        }
        let seconds = self.auto_hide_seconds.to_string();
        let dwell = cx.new(|cx| {
            let mut state = InputState::new(window, cx).validate(|value, _| {
                value.is_empty()
                    || (value.len() <= 2 && value.bytes().all(|byte| byte.is_ascii_digit()))
            });
            state.set_value(seconds, window, cx);
            state.set_step(None, window, cx);
            state
        });
        let selected_index = LinkPanelPosition::ALL
            .iter()
            .position(|position| *position == self.position)
            .map(|index| IndexPath::default().row(index));
        let position = cx.new(|cx| {
            SelectState::new(
                LinkPanelPosition::ALL
                    .into_iter()
                    .map(PositionChoice)
                    .collect::<Vec<_>>(),
                selected_index,
                window,
                cx,
            )
        });
        let input_subscription = cx.subscribe_in(
            &dwell,
            window,
            |_, input, event: &InputEvent, window, cx| {
                let value = input.read(cx).value().to_string();
                let commit = matches!(event, InputEvent::Change);
                let restore = matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. });
                if commit || restore {
                    cx.defer_in(window, move |this, window, cx| {
                        if let Ok(seconds) = value.parse::<u64>()
                            && (DWELL_MIN_SECONDS..=DWELL_MAX_SECONDS).contains(&seconds)
                        {
                            this.apply_dwell(seconds, cx);
                        }
                        if restore {
                            this.restore_dwell_input(window, cx);
                        }
                    });
                }
            },
        );
        let step_subscription = cx.subscribe_in(
            &dwell,
            window,
            |_, _, event: &NumberInputEvent, window, cx| {
                let NumberInputEvent::Step(action) = *event;
                cx.defer_in(window, move |this, window, cx| {
                    let seconds = match action {
                        StepAction::Decrement => this
                            .auto_hide_seconds
                            .saturating_sub(DWELL_STEP_SECONDS)
                            .max(DWELL_MIN_SECONDS),
                        StepAction::Increment => {
                            (this.auto_hide_seconds + DWELL_STEP_SECONDS).min(DWELL_MAX_SECONDS)
                        }
                    };
                    this.apply_dwell(seconds, cx);
                    this.restore_dwell_input(window, cx);
                });
            },
        );
        let position_subscription = cx.subscribe_in(
            &position,
            window,
            |_, _, event: &SelectEvent<Vec<PositionChoice>>, window, cx| {
                let SelectEvent::Confirm(position) = event;
                if let Some(position) = *position {
                    cx.defer_in(window, move |this, _, cx| {
                        if this.position != position {
                            this.position = position;
                            Self::defer_clipboard_update(
                                this.clipboard.clone(),
                                cx,
                                move |clipboard, cx| {
                                    clipboard.set_link_panel_position(position, cx)
                                },
                            );
                            cx.notify();
                        }
                    });
                }
            },
        );
        self.inputs = Some(ToolSettingInputs {
            dwell,
            position,
            _subscriptions: vec![input_subscription, step_subscription, position_subscription],
        });
    }

    fn apply_dwell(&mut self, seconds: u64, cx: &mut Context<Self>) {
        if self.auto_hide_seconds == seconds {
            return;
        }
        self.auto_hide_seconds = seconds;
        Self::defer_clipboard_update(self.clipboard.clone(), cx, move |clipboard, cx| {
            clipboard.set_link_panel_auto_hide_ms(seconds * 1_000, cx)
        });
        cx.notify();
    }

    fn restore_dwell_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(inputs) = &self.inputs {
            inputs.dwell.update(cx, |input, cx| {
                input.set_value(self.auto_hide_seconds.to_string(), window, cx)
            });
        }
    }
    fn defer_clipboard_update(
        clipboard: gpui_kit::WeakEntity<ClipboardApplication>,
        cx: &mut Context<Self>,
        update: impl FnOnce(&mut ClipboardApplication, &mut Context<ClipboardApplication>) + 'static,
    ) {
        cx.defer(move |cx| {
            if let Some(clipboard) = clipboard.upgrade() {
                clipboard.update(cx, update);
            }
        });
    }
}

impl Render for ToolSettingsWindowBody {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_inputs(window, cx);
        crate::theme::observe_theme(window, cx);
        let theme = Theme::active(cx);
        let inputs = self.inputs.as_ref().expect("tool controls initialized");
        let auto_hide_control = div()
            .id("tool-settings-duration")
            .debug_selector(|| "tool-settings-duration".into())
            .w_full()
            .child(NumberInput::new(&inputs.dwell).suffix("秒"))
            .into_any_element();
        let position_control = div()
            .id("tool-settings-position")
            .debug_selector(|| "tool-settings-position".into())
            .w_full()
            .child(Select::new(&inputs.position).accessibility_label("悬浮窗位置"))
            .into_any_element();
        let enabled_toggle = cx.listener(|this, _event, _window, cx| {
            this.enabled = !this.enabled;
            let enabled = this.enabled;
            Self::defer_clipboard_update(this.clipboard.clone(), cx, move |clipboard, cx| {
                clipboard.set_link_detector_enabled(enabled, cx);
            });
            cx.notify();
        });

        // Kit owns field labels/help and compact spacing. The existing feature
        // shell remains the sole scroll/native-chrome owner inside 460 × 320.
        let content = div()
            .debug_selector(|| "tool-settings-panel-section".into())
            .w_full()
            .child(
                div()
                    .debug_selector(|| "tool-settings-form".into())
                    .w_full()
                    .child(
                        Form::horizontal()
                            .small()
                            .label_width(tool_settings_label_width(window))
                            .child(compact_tool_field(
                                "tool-dwell-label",
                                "tool-dwell-help",
                                "tool-dwell-control",
                                "自动关闭时间",
                                "2–60 秒；每次调整 2 秒。",
                                auto_hide_control,
                            ))
                            .child(compact_tool_field(
                                "tool-position-label",
                                "tool-position-help",
                                "tool-position-control",
                                "悬浮窗位置",
                                "位置限制在所选显示器内。",
                                position_control,
                            )),
                    ),
            )
            .into_any_element();
        let on_close = cx.listener(|_, _event, window, _cx| window.remove_window());
        feature_settings_window(
            theme,
            FeatureSettingsWindowSpec {
                ids: FeatureSettingsWindowIds {
                    root: "tool-settings-window",
                    title: "tool-settings-title",
                    description: "tool-settings-description",
                    status: "tool-settings-enabled-status",
                    enabled_toggle: "tool-settings-toggle",
                    close: "tool-settings-close",
                    content: "tool-settings-content",
                },
                title: self.title.into(),
                description: self.description.into(),
                enabled_label: "启用链接识别".into(),
                enabled: self.enabled,
            },
            enabled_toggle,
            on_close,
            content,
        )
    }
}

fn open_tool_settings_window(this: &mut MainWindow, card: ToolCard, cx: &mut Context<MainWindow>) {
    if let Some(existing) = this.tool_settings_windows.get(card.id).copied() {
        if cx.windows().contains(&existing) {
            prepare_tool_settings_window(this, card.id, existing, false, cx);
            return;
        }
        this.tool_settings_windows.remove(card.id);
    }

    let (enabled, auto_hide_seconds, position) = this
        .clipboard
        .upgrade()
        .map(|application| application.read(cx).link_panel_settings())
        .unwrap_or((false, 6, LinkPanelPosition::default()));
    let clipboard = this.clipboard.clone();
    let platform = this.platform.clone();
    let is_desktop_management = card.id == desktop_management_settings::CARD.id;
    let is_mouse_gestures = card.id == mouse_gestures_settings::CARD.id;
    let is_blue_light_filter = card.id == blue_light_filter_settings::CARD.id;
    let is_selection_dot = card.id == selection_dot_settings::CARD.id;
    let is_floating_assistant = card.id == floating_assistant_settings::CARD.id;
    let is_markdown_reader = card.id == MARKDOWN_READER_CARD.id;
    let window_size = if is_mouse_gestures {
        size(px(800.0), px(620.0))
    } else if is_selection_dot {
        size(px(580.0), px(540.0))
    } else if is_blue_light_filter {
        size(px(520.0), px(540.0))
    } else if is_desktop_management {
        size(px(560.0), px(460.0))
    } else if is_floating_assistant {
        size(px(560.0), px(520.0))
    } else if is_markdown_reader {
        size(px(520.0), px(440.0))
    } else {
        size(px(460.0), px(320.0))
    };
    let min_size = if is_mouse_gestures {
        size(px(640.0), px(460.0))
    } else if is_selection_dot {
        size(px(480.0), px(420.0))
    } else if is_blue_light_filter {
        size(px(460.0), px(420.0))
    } else if is_desktop_management {
        size(px(460.0), px(360.0))
    } else if is_floating_assistant {
        size(px(480.0), px(420.0))
    } else if is_markdown_reader {
        size(px(460.0), px(380.0))
    } else {
        window_size
    };
    let window_bounds = WindowBounds::centered(None, window_size, cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(window_bounds),
            titlebar: None,
            focus: this.platform.is_none(),
            show: this.platform.is_none(),
            kind: WindowKind::Normal,
            is_movable: true,
            is_resizable: is_desktop_management
                || is_mouse_gestures
                || is_blue_light_filter
                || is_selection_dot
                || is_floating_assistant
                || is_markdown_reader,
            is_minimizable: true,
            display_id: None,
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: Some(format!("NxTools.ToolSettings.{}", card.id)),
            window_min_size: Some(min_size),
            window_decorations: Some(WindowDecorations::Client),
            app_owns_titlebar_drag: false,
            inactive_frame_interval: None,
            icon: None,
            tabbing_identifier: None,
            ..Default::default()
        },
        move |window, cx| {
            if card.id == currency_settings::CARD.id {
                let body = cx.new(|cx| {
                    currency_settings::CurrencySettingsBody::new(clipboard.clone(), window, cx)
                });
                cx.new(|cx| gpui_kit::base::Root::new(body, window, cx))
            } else if card.id == desktop_management_settings::CARD.id {
                let body = cx.new(desktop_management_settings::DesktopManagementSettingsBody::new);
                cx.new(|cx| gpui_kit::base::Root::new(body, window, cx))
            } else if card.id == mouse_gestures_settings::CARD.id {
                let body = cx.new(mouse_gestures_settings::MouseGesturesSettingsBody::new);
                cx.new(|cx| gpui_kit::base::Root::new(body, window, cx))
            } else if card.id == blue_light_filter_settings::CARD.id {
                let body = cx.new(|cx| {
                    blue_light_filter_settings::BlueLightFilterSettingsBody::new(window, cx)
                });
                cx.new(|cx| gpui_kit::base::Root::new(body, window, cx))
            } else if card.id == selection_dot_settings::CARD.id {
                let body =
                    cx.new(|cx| selection_dot_settings::SelectionDotSettingsBody::new(window, cx));
                cx.new(|cx| gpui_kit::base::Root::new(body, window, cx))
            } else if card.id == floating_assistant_settings::CARD.id {
                let body = cx.new(|cx| {
                    floating_assistant_settings::FloatingAssistantSettingsBody::new(window, cx)
                });
                cx.new(|cx| gpui_kit::base::Root::new(body, window, cx))
            } else if card.id == MARKDOWN_READER_CARD.id {
                let body = cx.new(|cx| {
                    crate::tools::markdown_reader::SettingsView::new(platform, window, cx)
                });
                cx.new(|cx| gpui_kit::base::Root::new(body, window, cx))
            } else {
                let body = cx.new(|_| ToolSettingsWindowBody {
                    title: card.title,
                    description: card.description,
                    enabled,
                    auto_hide_seconds,
                    position,
                    inputs: None,
                    clipboard: clipboard.clone(),
                });
                cx.new(|cx| gpui_kit::base::Root::new(body, window, cx))
            }
        },
    );
    if let Ok(window) = opened {
        let handle = window.into();
        this.tool_settings_windows.insert(card.id, handle);
        prepare_tool_settings_window(this, card.id, handle, true, cx);
    } else {
        tracing::error!(tool = card.id, "failed to open tool settings window");
    }
}

fn prepare_tool_settings_window(
    this: &MainWindow,
    key: &'static str,
    handle: gpui_kit::AnyWindowHandle,
    first_show: bool,
    cx: &mut Context<MainWindow>,
) {
    let owner = cx.entity().downgrade();
    let platform = this.platform.clone();
    let id = uuid::Uuid::new_v4();
    let started = std::time::Instant::now();
    cx.defer(move |cx| {
        if !first_show && crate::ui::material::runtime::is_waiting(handle, cx) {
            return;
        }
        let completion = move |result: Result<(), &'static str>, cx: &mut gpui_kit::App| {
            let Some(owner) = owner.upgrade() else { return; };
            if owner.read(cx).tool_settings_windows.get(key) != Some(&handle)
                || !cx.windows().contains(&handle) {
                return;
            }
            match result {
                Ok(()) => {
                    let _ = handle.update(cx, |_, window, _| {
                        window.activate_window();
                        window.refresh();
                    });
                    tracing::info!(event = "desktop.tool_settings.material.ready", correlation_id = %id,
                        tool = key, elapsed_ms = started.elapsed().as_millis() as u64);
                }
                Err(reason) => {
                    let notifications = owner.read(cx).notifications.clone();
                    if first_show {
                        owner.update(cx, |owner, _| { owner.tool_settings_windows.remove(key); });
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    }
                    tracing::warn!(event = "desktop.tool_settings.material.failed", correlation_id = %id,
                        tool = key, reason, elapsed_ms = started.elapsed().as_millis() as u64);
                    notifications.update(cx, |notifications, cx| notifications.show_error(
                        format!("tool-settings-material-{id}"), "无法准备功能设置窗口",
                        "Windows 外观组件未能完成窗口准备，请稍后重试。", cx,
                    ));
                }
            }
        };
        if let Some(platform) = platform {
            crate::ui::material::runtime::when_ready(
                handle, platform, nxtools_protocol::window_material::MaterialSurface::Backdrop,
                std::time::Duration::from_secs(8), completion, cx,
            );
        } else {
            completion(Ok(()), cx);
        }
    });
}

#[cfg(test)]
mod material_tests;
