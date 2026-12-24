//! Passive non-activating GPUI surface for Selection Dot (`滑动小点`):
//! transitions smoothly between compact dot and 4-direction adaptive toolbar inside
//! one reused `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | HWND_TOPMOST` window.

use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyWindowHandle, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Task, WeakEntity, Window,
    div, px, rgba, transparent_black,
};
use nxtools_core::{
    CustomQuickActionEntry, SearchEngineEntry, SelectionDotActionKind, SelectionDotButtonStyle,
};

use crate::icons::MaterialIcon;
use crate::theme::Theme;
use crate::tools::selection_dot::application::SelectionDotApplication;
use crate::tools::selection_dot::placement::{
    ExpandDirection, SUB_LIST_MAX_ROWS, SUB_LIST_ROW_HEIGHT_DIP,
};
use crate::tools::text_intelligence::{
    InlineResult, InlineResultKind, SmartTarget, SmartTargetKind, TextIntelligenceResult,
};
use crate::ui::metrics::ICON_GLYPH_SMALL;

const DOT_HOVER_EXPAND_DELAY: Duration = Duration::from_millis(70);
const TOOLBAR_LEAVE_GRACE_DELAY: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SurfaceStage {
    Hidden,
    Dot,
    Expanded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExpandedSubList {
    None,
    SmartTargets,
    SearchEngines,
    Translation,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum TranslationPanelState {
    #[default]
    Idle,
    Loading,
    Ready {
        translated_text: String,
        provider_label: &'static str,
        direction_badge: String,
    },
    Error(String),
}

pub(crate) const MAX_OPEN_ALL_TARGETS: usize = 10;

#[derive(Debug, Clone)]
pub(crate) struct ToolbarSnapshot {
    pub generation: u64,
    pub selected_text: String,
    pub intelligence: TextIntelligenceResult,
    pub button_style: SelectionDotButtonStyle,
    pub show_smart_actions: bool,
    pub show_download_action: bool,
    pub show_inline_results: bool,
    pub persistent_actions: Vec<SelectionDotActionKind>,
    pub custom_actions: Vec<CustomQuickActionEntry>,
    pub default_engine: Option<SearchEngineEntry>,
    pub enabled_engines: Vec<SearchEngineEntry>,
    pub dot_auto_hide_seconds: u8,
    pub dot_size_px: u8,
    pub translation: TranslationPanelState,
}

impl ToolbarSnapshot {
    pub(crate) fn primary_smart_target(&self) -> Option<&SmartTarget> {
        self.show_smart_actions
            .then(|| self.intelligence.targets.first())
            .flatten()
    }

    pub(crate) fn primary_markdown_path(&self) -> Option<&str> {
        self.show_smart_actions
            .then(|| self.intelligence.markdown_paths.first().map(String::as_str))
            .flatten()
    }

    pub(crate) fn primary_download_url(&self) -> Option<&str> {
        self.show_download_action
            .then(|| self.intelligence.download_urls.first().map(String::as_str))
            .flatten()
    }

    pub(crate) fn visible_inline_results(&self) -> &[InlineResult] {
        if self.show_inline_results {
            &self.intelligence.inline_results
        } else {
            &[]
        }
    }

    pub(crate) fn has_multi_engine_switcher(&self) -> bool {
        self.persistent_actions
            .contains(&SelectionDotActionKind::Search)
            && self.enabled_engines.len() > 1
    }

    pub(crate) fn has_contextual_section(&self) -> bool {
        self.primary_smart_target().is_some()
            || self.primary_markdown_path().is_some()
            || self.primary_download_url().is_some()
            || !self.visible_inline_results().is_empty()
    }

    pub(crate) fn has_section_divider(&self) -> bool {
        self.has_contextual_section()
            && (!self.persistent_actions.is_empty() || !self.custom_actions.is_empty())
    }

    pub(crate) fn measure_labels(&self) -> (Vec<String>, Vec<String>, bool, bool) {
        let mut buttons = Vec::new();
        if let Some(primary) = self.primary_smart_target() {
            if self.intelligence.targets.len() > 1 {
                buttons.push(format!(
                    "{} ({})",
                    primary.action_label,
                    self.intelligence.targets.len()
                ));
            } else {
                buttons.push(primary.action_label.clone());
            }
        }
        if self.primary_markdown_path().is_some() {
            buttons.push("Markdown 阅读".into());
        }
        if self.primary_download_url().is_some() {
            buttons.push("下载".into());
        }
        for action in &self.persistent_actions {
            buttons.push(match action {
                SelectionDotActionKind::Search => "搜索".into(),
                SelectionDotActionKind::Translate => "翻译".into(),
                SelectionDotActionKind::Copy => "复制".into(),
                SelectionDotActionKind::QuickLaunch => "快找".into(),
            });
        }
        for custom in &self.custom_actions {
            buttons.push(custom.name.clone());
        }
        let pills = self
            .visible_inline_results()
            .iter()
            .map(|r| r.pill_label.clone())
            .collect();
        (
            buttons,
            pills,
            self.has_multi_engine_switcher(),
            self.has_section_divider(),
        )
    }
}

pub(crate) struct SelectionDotView {
    application: WeakEntity<SelectionDotApplication>,
    stage: SurfaceStage,
    direction: ExpandDirection,
    sub_list: ExpandedSubList,
    snapshot: Option<ToolbarSnapshot>,
    hover_expand_task: Option<Task<()>>,
    leave_watch_task: Option<Task<()>>,
    idle_hide_task: Option<Task<()>>,
    dot_hovered: bool,
    toolbar_hovered: bool,
}

impl SelectionDotView {
    pub(crate) fn new(application: WeakEntity<SelectionDotApplication>) -> Self {
        Self {
            application,
            stage: SurfaceStage::Hidden,
            direction: ExpandDirection::Right,
            sub_list: ExpandedSubList::None,
            snapshot: None,
            hover_expand_task: None,
            leave_watch_task: None,
            idle_hide_task: None,
            dot_hovered: false,
            toolbar_hovered: false,
        }
    }

    pub(crate) fn show_dot(
        &mut self,
        snapshot: ToolbarSnapshot,
        window_handle: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let auto_hide_secs = snapshot.dot_auto_hide_seconds.max(2) as u64;
        self.snapshot = Some(snapshot);
        self.stage = SurfaceStage::Dot;
        self.sub_list = ExpandedSubList::None;
        self.dot_hovered = false;
        self.toolbar_hovered = false;
        self.hover_expand_task = None;
        self.leave_watch_task = None;
        self.arm_dot_idle_hide(window_handle, Duration::from_secs(auto_hide_secs), cx);
        cx.notify();
    }

    pub(crate) fn set_expanded(
        &mut self,
        snapshot: ToolbarSnapshot,
        direction: ExpandDirection,
        sub_list: ExpandedSubList,
        window_handle: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        self.snapshot = Some(snapshot);
        self.stage = SurfaceStage::Expanded;
        self.direction = direction;
        self.sub_list = sub_list;
        self.hover_expand_task = None;
        self.idle_hide_task = None;
        self.toolbar_hovered = true;
        self.schedule_hover_recheck(window_handle, cx);
        cx.notify();
    }

    pub(crate) fn set_hidden(&mut self, cx: &mut Context<Self>) {
        self.stage = SurfaceStage::Hidden;
        self.sub_list = ExpandedSubList::None;
        self.hover_expand_task = None;
        self.leave_watch_task = None;
        self.idle_hide_task = None;
        self.dot_hovered = false;
        self.toolbar_hovered = false;
        cx.notify();
    }

    fn arm_dot_idle_hide(
        &mut self,
        _window_handle: AnyWindowHandle,
        delay: Duration,
        cx: &mut Context<Self>,
    ) {
        let generation = self.snapshot.as_ref().map(|s| s.generation).unwrap_or(0);
        let app = self.application.clone();
        self.idle_hide_task = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(delay).await;
            let should_hide = view
                .read_with(cx, |view, _| {
                    view.stage == SurfaceStage::Dot
                        && !view.dot_hovered
                        && view.snapshot.as_ref().map(|s| s.generation) == Some(generation)
                })
                .unwrap_or(false);
            if should_hide {
                let _ = app.update(cx, |app, cx| app.dismiss_current("dot_idle_timeout", cx));
            }
        }));
    }

    fn on_dot_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.dot_hovered = hovered;
        if !hovered {
            self.hover_expand_task = None;
            return;
        }
        if self.stage != SurfaceStage::Dot {
            return;
        }
        let generation = self.snapshot.as_ref().map(|s| s.generation).unwrap_or(0);
        let app = self.application.clone();
        self.hover_expand_task = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(DOT_HOVER_EXPAND_DELAY).await;
            let ready = view
                .read_with(cx, |view, _| {
                    view.stage == SurfaceStage::Dot
                        && view.dot_hovered
                        && view.snapshot.as_ref().map(|s| s.generation) == Some(generation)
                })
                .unwrap_or(false);
            if ready {
                let _ = app.update(cx, |app, cx| app.request_expand(generation, cx));
            }
        }));
    }

    fn on_toolbar_hover(&mut self, hovered: bool, window: &Window, cx: &mut Context<Self>) {
        self.toolbar_hovered = hovered;
        if self.stage != SurfaceStage::Expanded {
            return;
        }
        if hovered {
            self.schedule_hover_recheck(window.window_handle(), cx);
        } else {
            self.schedule_leave_grace(window.window_handle(), cx);
        }
    }

    fn schedule_hover_recheck(&mut self, window_handle: AnyWindowHandle, cx: &mut Context<Self>) {
        let generation = self.snapshot.as_ref().map(|s| s.generation).unwrap_or(0);
        self.leave_watch_task = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(750))
                .await;
            let still_expanded = view
                .read_with(cx, |view, _| {
                    view.stage == SurfaceStage::Expanded
                        && view.snapshot.as_ref().map(|s| s.generation) == Some(generation)
                })
                .unwrap_or(false);
            if !still_expanded {
                return;
            }
            let hovered = window_handle
                .update(cx, |_, window, cx| {
                    if window.is_window_hovered() {
                        window.bounds_changed(cx);
                    }
                    surface_hovered(window)
                })
                .unwrap_or(false);
            let _ = view.update(cx, |view, cx| {
                if view.stage != SurfaceStage::Expanded {
                    return;
                }
                if hovered {
                    view.toolbar_hovered = true;
                    view.schedule_hover_recheck(window_handle, cx);
                } else {
                    view.toolbar_hovered = false;
                    view.schedule_leave_grace(window_handle, cx);
                }
            });
        }));
    }

    fn schedule_leave_grace(&mut self, window_handle: AnyWindowHandle, cx: &mut Context<Self>) {
        let generation = self.snapshot.as_ref().map(|s| s.generation).unwrap_or(0);
        let app = self.application.clone();
        self.leave_watch_task = Some(cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(TOOLBAR_LEAVE_GRACE_DELAY)
                .await;
            let hovered = window_handle
                .update(cx, |_, window, _| surface_hovered(window))
                .unwrap_or(false);
            if hovered {
                let _ = view.update(cx, |view, cx| {
                    if view.stage == SurfaceStage::Expanded {
                        view.toolbar_hovered = true;
                        view.schedule_hover_recheck(window_handle, cx);
                    }
                });
                return;
            }
            let should_dismiss = view
                .read_with(cx, |view, _| {
                    view.stage == SurfaceStage::Expanded
                        && !view.toolbar_hovered
                        && view.snapshot.as_ref().map(|s| s.generation) == Some(generation)
                })
                .unwrap_or(false);
            if should_dismiss {
                let _ = app.update(cx, |app, cx| app.dismiss_current("pointer_left", cx));
            }
        }));
    }

    fn render_dot(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let has_smart = self.snapshot.as_ref().is_some_and(|s| {
            s.primary_smart_target().is_some() || !s.visible_inline_results().is_empty()
        });
        let app = self.application.clone();
        let generation = self.snapshot.as_ref().map(|s| s.generation).unwrap_or(0);
        let outer_size = self
            .snapshot
            .as_ref()
            .map_or(nxtools_core::SELECTION_DOT_DEFAULT_SIZE_PX, |s| {
                s.dot_size_px
            }) as f32;
        let base_dot = (outer_size * 0.30).clamp(5.0, 12.0);
        let dot_size = if self.dot_hovered {
            base_dot + 1.5
        } else {
            base_dot
        };
        div()
            .id("selection-dot-trigger")
            .debug_selector(|| "selection-dot-trigger".into())
            .size_full()
            .bg(theme.surface)
            .flex()
            .items_center()
            .justify_center()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.on_dot_hover(*hovered, cx);
                cx.notify();
            }))
            .on_click(move |_, _, cx| {
                let app = app.clone();
                cx.defer(move |cx| {
                    let _ = app.update(cx, |app, cx| app.handle_dot_click(generation, cx));
                });
            })
            .child(div().size(px(dot_size)).rounded_full().bg(if has_smart {
                theme.accent
            } else {
                theme.text_secondary
            }))
            .into_any_element()
    }

    fn render_toolbar(
        &mut self,
        snapshot: &ToolbarSnapshot,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let horizontal = self.direction.is_horizontal();
        let icon_only = snapshot.button_style == SelectionDotButtonStyle::IconOnly;
        let generation = snapshot.generation;
        let app = self.application.clone();

        let mut bar_items = div().flex().items_center().min_w_0().w_full();
        bar_items = if horizontal {
            bar_items.flex_row().justify_center().gap(px(2.0))
        } else if icon_only {
            bar_items.flex_col().items_center().gap(px(1.0))
        } else {
            bar_items.flex_col().items_stretch().gap(px(1.0))
        };

        // 1. Inline result pills (arithmetic / currency / color / timestamp).
        for (idx, pill) in snapshot.visible_inline_results().iter().enumerate() {
            let copy_value = pill.copy_value.clone();
            let label = pill.pill_label.clone();
            let app_click = app.clone();
            let swatch = match pill.kind {
                InlineResultKind::Color {
                    rgba: [r, g, b, a], ..
                } => Some(rgba(
                    ((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | (a as u32),
                )),
                _ => None,
            };
            let btn = Button::new(("selection-dot-inline", idx))
                .debug_selector(move || format!("selection-dot-inline-{idx}"))
                .xsmall()
                .compact()
                .outline()
                .rounded(ButtonRounded::Small)
                .accessibility_label(label.clone())
                .on_click(move |_, _, cx| {
                    let app_click = app_click.clone();
                    let value = copy_value.clone();
                    cx.defer(move |cx| {
                        let _ = app_click.update(cx, |app, cx| {
                            app.execute_copy_inline_result(generation, value, cx);
                        });
                    });
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .when_some(swatch, |row, color| {
                            row.child(
                                div()
                                    .size(px(9.0))
                                    .rounded(px(2.0))
                                    .bg(color)
                                    .border_1()
                                    .border_color(theme.border),
                            )
                        })
                        .child(Label::new(label).text_xs()),
                );
            bar_items = bar_items.child(if horizontal {
                btn.into_any_element()
            } else {
                btn.w_full().into_any_element()
            });
        }

        // 2. Contextual Smart Open button (+ multi-target list trigger if >1 target).
        if let Some(primary) = snapshot.primary_smart_target() {
            let icon = smart_target_icon(&primary.kind);
            let multi = snapshot.intelligence.targets.len() > 1;
            let text_label = if multi {
                format!(
                    "{} ({})",
                    primary.action_label,
                    snapshot.intelligence.targets.len()
                )
            } else {
                primary.action_label.clone()
            };
            let app_click = app.clone();
            let target_clone = primary.clone();
            let next_sub = if self.sub_list == ExpandedSubList::SmartTargets {
                ExpandedSubList::None
            } else {
                ExpandedSubList::SmartTargets
            };
            bar_items = bar_items.child(toolbar_action_button(
                "selection-dot-smart-open",
                icon,
                text_label,
                icon_only,
                horizontal,
                move |_, _, cx| {
                    let app_click = app_click.clone();
                    let target = target_clone.clone();
                    cx.defer(move |cx| {
                        let _ = app_click.update(cx, |app, cx| {
                            if multi {
                                app.toggle_sub_list(generation, next_sub, cx);
                            } else {
                                app.execute_smart_target(generation, target, cx);
                            }
                        });
                    });
                },
            ));
        }

        // 2b. Direct Markdown Reader button when a local .md/.markdown file is selected.
        if let Some(md_path) = snapshot.primary_markdown_path() {
            let path = md_path.to_owned();
            let app_click = app.clone();
            bar_items = bar_items.child(toolbar_action_button(
                "selection-dot-markdown-open",
                MaterialIcon::TextFields,
                "Markdown 阅读".into(),
                icon_only,
                horizontal,
                move |_, _, cx| {
                    let app_click = app_click.clone();
                    let path = path.clone();
                    cx.defer(move |cx| {
                        let _ = app_click.update(cx, |app, cx| {
                            app.execute_open_markdown(generation, path, cx);
                        });
                    });
                },
            ));
        }

        // 3. Contextual Download button.
        if let Some(download_url) = snapshot.primary_download_url() {
            let url = download_url.to_owned();
            let app_click = app.clone();
            bar_items = bar_items.child(toolbar_action_button(
                "selection-dot-download",
                MaterialIcon::Download,
                "下载".into(),
                icon_only,
                horizontal,
                move |_, _, cx| {
                    let app_click = app_click.clone();
                    let url = url.clone();
                    cx.defer(move |cx| {
                        let _ = app_click.update(cx, |app, cx| {
                            app.execute_download(generation, url, cx);
                        });
                    });
                },
            ));
        }

        if snapshot.has_section_divider() {
            bar_items = bar_items.child(if horizontal {
                div()
                    .w(px(1.0))
                    .h(px(12.0))
                    .mx(px(1.0))
                    .bg(theme.border)
                    .into_any_element()
            } else {
                div()
                    .h(px(1.0))
                    .w_full()
                    .my(px(1.0))
                    .bg(theme.border)
                    .into_any_element()
            });
        }

        // 4. Persistent configurable actions (Search [+ multi-engine switcher], Copy, QuickLaunch).
        for action in &snapshot.persistent_actions {
            match action {
                SelectionDotActionKind::Search => {
                    let app_click = app.clone();
                    let engine_id = snapshot.default_engine.as_ref().map(|e| e.id.clone());
                    let search_btn = toolbar_action_button(
                        "selection-dot-search",
                        MaterialIcon::Search,
                        "搜索".into(),
                        icon_only,
                        horizontal,
                        move |_, _, cx| {
                            let app_click = app_click.clone();
                            let engine_id = engine_id.clone();
                            cx.defer(move |cx| {
                                let _ = app_click.update(cx, |app, cx| {
                                    app.execute_search(generation, engine_id, cx);
                                });
                            });
                        },
                    );
                    if snapshot.has_multi_engine_switcher() {
                        let app_switch = app.clone();
                        let next_sub = if self.sub_list == ExpandedSubList::SearchEngines {
                            ExpandedSubList::None
                        } else {
                            ExpandedSubList::SearchEngines
                        };
                        let chevron = if self.sub_list == ExpandedSubList::SearchEngines {
                            MaterialIcon::ExpandLess
                        } else {
                            MaterialIcon::ExpandMore
                        };
                        let switch_btn = Button::new("selection-dot-engine-switcher")
                            .debug_selector(|| "selection-dot-engine-switcher".into())
                            .xsmall()
                            .compact()
                            .ghost()
                            .rounded(ButtonRounded::Small)
                            .icon(Icon::new(chevron).size(px(12.0)))
                            .accessibility_label("切换搜索引擎")
                            .on_click(move |_, _, cx| {
                                let app_switch = app_switch.clone();
                                cx.defer(move |cx| {
                                    let _ = app_switch.update(cx, |app, cx| {
                                        app.toggle_sub_list(generation, next_sub, cx);
                                    });
                                });
                            });
                        if horizontal {
                            bar_items = bar_items.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .child(search_btn)
                                    .child(switch_btn.w(px(14.0))),
                            );
                        } else if icon_only {
                            bar_items = bar_items
                                .child(search_btn)
                                .child(switch_btn.w(px(20.0)).h(px(14.0)));
                        } else {
                            bar_items = bar_items.child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .w_full()
                                    .child(div().flex_1().child(search_btn))
                                    .child(switch_btn.w(px(16.0))),
                            );
                        }
                    } else {
                        bar_items = bar_items.child(search_btn);
                    }
                }
                SelectionDotActionKind::Translate => {
                    let app_click = app.clone();
                    bar_items = bar_items.child(toolbar_action_button(
                        "selection-dot-translate",
                        MaterialIcon::Language,
                        "翻译".into(),
                        icon_only,
                        horizontal,
                        move |_, _, cx| {
                            let app_click = app_click.clone();
                            cx.defer(move |cx| {
                                let _ = app_click.update(cx, |app, cx| {
                                    app.execute_translate(generation, cx);
                                });
                            });
                        },
                    ));
                }
                SelectionDotActionKind::Copy => {
                    let app_click = app.clone();
                    bar_items = bar_items.child(toolbar_action_button(
                        "selection-dot-copy",
                        MaterialIcon::ContentCopy,
                        "复制".into(),
                        icon_only,
                        horizontal,
                        move |_, _, cx| {
                            let app_click = app_click.clone();
                            cx.defer(move |cx| {
                                let _ = app_click.update(cx, |app, cx| {
                                    app.execute_copy_selection(generation, cx);
                                });
                            });
                        },
                    ));
                }
                SelectionDotActionKind::QuickLaunch => {
                    let app_click = app.clone();
                    bar_items = bar_items.child(toolbar_action_button(
                        "selection-dot-quick-launch",
                        MaterialIcon::ManageSearch,
                        "快找".into(),
                        icon_only,
                        horizontal,
                        move |_, _, cx| {
                            let app_click = app_click.clone();
                            cx.defer(move |cx| {
                                let _ = app_click.update(cx, |app, cx| {
                                    app.execute_quick_launch(generation, cx);
                                });
                            });
                        },
                    ));
                }
            }
        }

        // 5. User-defined custom quick actions (%s URL template buttons).
        for (idx, custom) in snapshot.custom_actions.iter().enumerate() {
            let action_id = custom.id.clone();
            let label = custom.name.clone();
            let app_click = app.clone();
            let mut btn = Button::new(("selection-dot-custom-action", idx))
                .debug_selector(move || format!("selection-dot-custom-action-{idx}"))
                .xsmall()
                .compact()
                .ghost()
                .rounded(ButtonRounded::Small)
                .icon(Icon::new(MaterialIcon::OpenInNew).size(px(ICON_GLYPH_SMALL)))
                .accessibility_label(label.clone())
                .on_click(move |_, _, cx| {
                    let app_click = app_click.clone();
                    let action_id = action_id.clone();
                    cx.defer(move |cx| {
                        let _ = app_click.update(cx, |app, cx| {
                            app.execute_custom_action(generation, action_id, cx);
                        });
                    });
                });
            if !icon_only {
                btn = btn.label(label);
            }
            bar_items = bar_items.child(if horizontal || icon_only {
                btn.into_any_element()
            } else {
                btn.w_full().justify_start().into_any_element()
            });
        }

        let sub_panel = self.render_sub_list(snapshot, theme);
        let _ = window;

        div()
            .id("selection-dot-toolbar")
            .debug_selector(|| "selection-dot-toolbar".into())
            .size_full()
            .bg(theme.surface)
            .p(px(3.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .overflow_hidden()
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                this.on_toolbar_hover(*hovered, window, cx);
            }))
            .child(bar_items)
            .when_some(sub_panel, |root, panel| {
                root.child(div().h(px(1.0)).w_full().bg(theme.border))
                    .child(panel)
            })
            .into_any_element()
    }

    fn render_sub_list(&self, snapshot: &ToolbarSnapshot, theme: Theme) -> Option<AnyElement> {
        let generation = snapshot.generation;
        let app = self.application.clone();
        match self.sub_list {
            ExpandedSubList::None => None,
            ExpandedSubList::SearchEngines => {
                let mut list = div()
                    .id("selection-dot-engine-list")
                    .debug_selector(|| "selection-dot-engine-list".into())
                    .w_full()
                    .max_h(px(SUB_LIST_MAX_ROWS as f32 * SUB_LIST_ROW_HEIGHT_DIP))
                    .overflow_y_scrollbar()
                    .flex()
                    .flex_col();
                for (idx, engine) in snapshot.enabled_engines.iter().enumerate() {
                    let engine_id = engine.id.clone();
                    let app_click = app.clone();
                    let is_default = snapshot
                        .default_engine
                        .as_ref()
                        .is_some_and(|d| d.id == engine.id);
                    let title = if is_default {
                        format!("{}（默认）", engine.name)
                    } else {
                        engine.name.clone()
                    };
                    list = list.child(
                        ListItem::new(("selection-dot-engine-item", idx))
                            .h(px(SUB_LIST_ROW_HEIGHT_DIP))
                            .px(px(5.0))
                            .py_0()
                            .rounded(px(3.0))
                            .on_click(move |_, _, cx| {
                                let app_click = app_click.clone();
                                let engine_id = engine_id.clone();
                                cx.defer(move |cx| {
                                    let _ = app_click.update(cx, |app, cx| {
                                        app.execute_search(generation, Some(engine_id), cx);
                                    });
                                });
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .min_w_0()
                                    .child(
                                        Icon::new(MaterialIcon::Search)
                                            .size(px(12.0))
                                            .text_color(theme.text_secondary),
                                    )
                                    .child(Label::new(title).text_xs().truncate()),
                            ),
                    );
                }
                Some(list.into_any_element())
            }
            ExpandedSubList::SmartTargets => {
                let mut list = div()
                    .id("selection-dot-target-list")
                    .debug_selector(|| "selection-dot-target-list".into())
                    .w_full()
                    .max_h(px(SUB_LIST_MAX_ROWS as f32 * SUB_LIST_ROW_HEIGHT_DIP))
                    .overflow_y_scrollbar()
                    .flex()
                    .flex_col();
                if snapshot.intelligence.targets.len() > 1 {
                    let count = snapshot
                        .intelligence
                        .targets
                        .len()
                        .min(MAX_OPEN_ALL_TARGETS);
                    let app_all = app.clone();
                    list = list.child(
                        ListItem::new("selection-dot-open-all")
                            .debug_selector(|| "selection-dot-open-all".into())
                            .h(px(SUB_LIST_ROW_HEIGHT_DIP))
                            .px(px(5.0))
                            .py_0()
                            .rounded(px(3.0))
                            .on_click(move |_, _, cx| {
                                let app_all = app_all.clone();
                                cx.defer(move |cx| {
                                    let _ = app_all.update(cx, |app, cx| {
                                        app.execute_open_all_smart_targets(generation, cx);
                                    });
                                });
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .min_w_0()
                                    .child(
                                        Icon::new(MaterialIcon::OpenInNew)
                                            .size(px(12.0))
                                            .text_color(theme.accent),
                                    )
                                    .child(
                                        Label::new(format!("全部打开 ({count})"))
                                            .text_xs()
                                            .text_color(theme.accent),
                                    ),
                            ),
                    );
                }
                for (idx, target) in snapshot.intelligence.targets.iter().enumerate() {
                    let target_clone = target.clone();
                    let app_click = app.clone();
                    let icon = smart_target_icon(&target.kind);
                    list = list.child(
                        ListItem::new(("selection-dot-target-item", idx))
                            .h(px(SUB_LIST_ROW_HEIGHT_DIP))
                            .px(px(5.0))
                            .py_0()
                            .rounded(px(3.0))
                            .on_click(move |_, _, cx| {
                                let app_click = app_click.clone();
                                let target = target_clone.clone();
                                cx.defer(move |cx| {
                                    let _ = app_click.update(cx, |app, cx| {
                                        app.execute_smart_target(generation, target, cx);
                                    });
                                });
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .min_w_0()
                                    .child(
                                        Icon::new(icon)
                                            .size(px(12.0))
                                            .text_color(theme.text_secondary),
                                    )
                                    .child(
                                        Label::new(format!(
                                            "{} · {}",
                                            target.action_label, target.display
                                        ))
                                        .text_xs()
                                        .truncate(),
                                    ),
                            ),
                    );
                }
                Some(list.into_any_element())
            }
            ExpandedSubList::Translation => {
                let app_close = app.clone();
                let close_btn = Button::new("selection-dot-translate-close")
                    .xsmall()
                    .compact()
                    .ghost()
                    .rounded(ButtonRounded::Small)
                    .icon(Icon::new(MaterialIcon::Close).size(px(11.0)))
                    .accessibility_label("收起译文")
                    .on_click(move |_, _, cx| {
                        let app_close = app_close.clone();
                        cx.defer(move |cx| {
                            let _ = app_close.update(cx, |app, cx| {
                                app.toggle_sub_list(generation, ExpandedSubList::None, cx);
                            });
                        });
                    });

                let body: AnyElement = match &snapshot.translation {
                    TranslationPanelState::Idle | TranslationPanelState::Loading => {
                        let app_web = app.clone();
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .px(px(4.0))
                            .py(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        Icon::new(MaterialIcon::ProgressActivity)
                                            .size(px(12.0))
                                            .text_color(theme.text_secondary),
                                    )
                                    .child(
                                        Label::new("正在翻译…")
                                            .text_xs()
                                            .text_color(theme.text_secondary),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        Button::new("selection-dot-translate-web-loading")
                                            .xsmall()
                                            .compact()
                                            .ghost()
                                            .label("网页翻译")
                                            .on_click(move |_, _, cx| {
                                                let app_web = app_web.clone();
                                                cx.defer(move |cx| {
                                                    let _ = app_web.update(cx, |app, cx| {
                                                        app.execute_open_web_translate(
                                                            generation, cx,
                                                        );
                                                    });
                                                });
                                            }),
                                    )
                                    .child(close_btn),
                            )
                            .into_any_element()
                    }
                    TranslationPanelState::Ready {
                        translated_text,
                        provider_label,
                        direction_badge,
                    } => {
                        let copy_text = translated_text.clone();
                        let app_copy = app.clone();
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .px(px(4.0))
                            .py(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        Label::new(format!("{direction_badge} · {provider_label}"))
                                            .text_xs()
                                            .text_color(theme.text_muted),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                Button::new("selection-dot-translate-copy")
                                                    .debug_selector(|| {
                                                        "selection-dot-translate-copy".into()
                                                    })
                                                    .xsmall()
                                                    .compact()
                                                    .outline()
                                                    .rounded(ButtonRounded::Small)
                                                    .icon(
                                                        Icon::new(MaterialIcon::ContentCopy)
                                                            .size(px(11.0)),
                                                    )
                                                    .label("复制译文")
                                                    .on_click(move |_, _, cx| {
                                                        let app_copy = app_copy.clone();
                                                        let text = copy_text.clone();
                                                        cx.defer(move |cx| {
                                                            let _ =
                                                                app_copy.update(cx, |app, cx| {
                                                                    app.execute_copy_inline_result(
                                                                        generation, text, cx,
                                                                    );
                                                                });
                                                        });
                                                    }),
                                            )
                                            .child(close_btn),
                                    ),
                            )
                            .child(
                                div()
                                    .id("selection-dot-translate-result")
                                    .debug_selector(|| "selection-dot-translate-result".into())
                                    .w_full()
                                    .max_h(px(114.0))
                                    .overflow_y_scrollbar()
                                    .text_xs()
                                    .text_color(theme.text)
                                    .child(translated_text.clone()),
                            )
                            .into_any_element()
                    }
                    TranslationPanelState::Error(msg) => {
                        let app_retry = app.clone();
                        let app_web = app.clone();
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .px(px(4.0))
                            .py(px(2.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.text_secondary)
                                    .child(msg.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap_1()
                                    .child(
                                        Button::new("selection-dot-translate-retry")
                                            .xsmall()
                                            .compact()
                                            .outline()
                                            .label("重试")
                                            .on_click(move |_, _, cx| {
                                                let app_retry = app_retry.clone();
                                                cx.defer(move |cx| {
                                                    let _ = app_retry.update(cx, |app, cx| {
                                                        app.execute_translate(generation, cx);
                                                    });
                                                });
                                            }),
                                    )
                                    .child(
                                        Button::new("selection-dot-translate-web")
                                            .xsmall()
                                            .compact()
                                            .outline()
                                            .label("网页翻译")
                                            .on_click(move |_, _, cx| {
                                                let app_web = app_web.clone();
                                                cx.defer(move |cx| {
                                                    let _ = app_web.update(cx, |app, cx| {
                                                        app.execute_open_web_translate(
                                                            generation, cx,
                                                        );
                                                    });
                                                });
                                            }),
                                    )
                                    .child(close_btn),
                            )
                            .into_any_element()
                    }
                };

                Some(
                    div()
                        .id("selection-dot-translation-panel")
                        .debug_selector(|| "selection-dot-translation-panel".into())
                        .w_full()
                        .child(body)
                        .into_any_element(),
                )
            }
        }
    }
}

impl Render for SelectionDotView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::theme::observe_theme(window, cx);
        let theme = Theme::active(cx);
        match self.stage {
            SurfaceStage::Hidden => div()
                .id("selection-dot-hidden")
                .size_full()
                .bg(transparent_black())
                .into_any_element(),
            SurfaceStage::Dot => self.render_dot(theme, cx),
            SurfaceStage::Expanded => {
                if let Some(snapshot) = self.snapshot.clone() {
                    self.render_toolbar(&snapshot, theme, window, cx)
                } else {
                    div()
                        .id("selection-dot-empty")
                        .size_full()
                        .bg(transparent_black())
                        .into_any_element()
                }
            }
        }
    }
}

fn toolbar_action_button(
    id: &'static str,
    icon: MaterialIcon,
    label: String,
    icon_only: bool,
    horizontal: bool,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    let mut btn = Button::new(SharedString::from(id))
        .debug_selector(move || id.into())
        .xsmall()
        .compact()
        .ghost()
        .rounded(ButtonRounded::Small)
        .icon(Icon::new(icon).size(px(ICON_GLYPH_SMALL)))
        .accessibility_label(label.clone())
        .on_click(on_click);
    if !icon_only {
        btn = btn.label(label);
    }
    if horizontal || icon_only {
        btn.into_any_element()
    } else {
        btn.w_full().justify_start().into_any_element()
    }
}

fn smart_target_icon(kind: &SmartTargetKind) -> MaterialIcon {
    match kind {
        SmartTargetKind::CloudDrive { .. } => MaterialIcon::OpenInNew,
        SmartTargetKind::DownloadUri { .. } => MaterialIcon::Download,
        SmartTargetKind::LocalDirectory { .. } => MaterialIcon::FolderFilled,
        SmartTargetKind::LocalFile { .. } => MaterialIcon::Folder,
        SmartTargetKind::WebUrl { .. } | SmartTargetKind::IpAddress { .. } => {
            MaterialIcon::Language
        }
        SmartTargetKind::BilibiliVideo { .. }
        | SmartTargetKind::Doi { .. }
        | SmartTargetKind::Email { .. }
        | SmartTargetKind::Courier { .. }
        | SmartTargetKind::QqNumber { .. } => MaterialIcon::OpenInNew,
        SmartTargetKind::RegistryPath { .. } | SmartTargetKind::SafeCommand { .. } => {
            MaterialIcon::Terminal
        }
    }
}

fn surface_hovered(window: &Window) -> bool {
    let position = window.mouse_position();
    let owns_pointer = window.is_window_hovered();
    #[cfg(test)]
    let owns_pointer = owns_pointer || position != Default::default();
    owns_pointer && window.is_visible() && window.visual_viewport_bounds().contains(&position)
}
