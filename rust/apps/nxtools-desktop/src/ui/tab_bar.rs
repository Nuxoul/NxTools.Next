//! Compact dual-layer segmented navigation/filter bar with spring-eased active indicator
//! and responsive layout adaptation (narrow icon-only strip / wide left sidebar / horizontal edge bar).
//!
//! Adapted directly from QcClip (`src/windows/main/components/tab_bar.rs` and `view.rs`).

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Window, div, ease_out_quint, prelude::*, px,
    relative,
};

use crate::icons::MaterialIcon;
use crate::theme::Theme;
use crate::ui::metrics::{CONTROL_HEIGHT_COMPACT, RADIUS_CONTROL};
use crate::ui::motion::motion_allowed;
use crate::ui::typography::{TEXT_LABEL, TEXT_META};

pub(crate) const WIDE_SIDEBAR_THRESHOLD_PX: f32 = 540.0;
pub(crate) const HORIZONTAL_EDGE_MIN_WIDTH_PX: f32 = 560.0;
pub(crate) const HORIZONTAL_EDGE_ASPECT_RATIO: f32 = 2.15;
pub(crate) const SIDEBAR_EXPANDED_WIDTH_PX: f32 = 128.0;
pub(crate) const SIDEBAR_COLLAPSED_WIDTH_PX: f32 = 44.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) enum ClipboardViewTab {
    #[default]
    History,
    Favorites,
    Materials,
}

impl ClipboardViewTab {
    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::History => "history",
            Self::Favorites => "favorites",
            Self::Materials => "materials",
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        match id {
            "history" => Some(Self::History),
            "favorites" => Some(Self::Favorites),
            "materials" => Some(Self::Materials),
            _ => None,
        }
    }

    pub(crate) fn visible_tabs(materials_enabled: bool) -> Vec<Self> {
        if materials_enabled {
            vec![Self::History, Self::Favorites, Self::Materials]
        } else {
            vec![Self::History, Self::Favorites]
        }
    }

    pub(crate) fn ordered_tabs(order: &[String], materials_enabled: bool) -> Vec<Self> {
        let allowed = Self::visible_tabs(materials_enabled);
        let mut out = Vec::with_capacity(allowed.len());
        for id in order {
            if let Some(tab) = Self::from_id(id)
                && allowed.contains(&tab)
                && !out.contains(&tab)
            {
                out.push(tab);
            }
        }
        for tab in allowed {
            if !out.contains(&tab) {
                out.push(tab);
            }
        }
        out
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::History => "历史",
            Self::Favorites => "收藏",
            Self::Materials => "素材",
        }
    }

    pub(crate) const fn icon(self) -> IconName {
        match self {
            Self::History => IconName::ClipboardClock,
            Self::Favorites => IconName::Star,
            Self::Materials => IconName::Sticker,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ClipboardQuickFilter {
    Text,
    Image,
    Files,
    Link,
    Unpasted,
    Pasted,
}

impl ClipboardQuickFilter {
    pub(crate) const ALL: [Self; 6] = [
        Self::Text,
        Self::Image,
        Self::Files,
        Self::Link,
        Self::Unpasted,
        Self::Pasted,
    ];

    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Files => "files",
            Self::Link => "link",
            Self::Unpasted => "unpasted",
            Self::Pasted => "pasted",
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        match id {
            "text" => Some(Self::Text),
            "image" => Some(Self::Image),
            "files" => Some(Self::Files),
            "link" => Some(Self::Link),
            "unpasted" => Some(Self::Unpasted),
            "pasted" => Some(Self::Pasted),
            _ => None,
        }
    }

    pub(crate) fn ordered_filters(order: &[String]) -> Vec<Self> {
        let mut out = Vec::with_capacity(Self::ALL.len());
        for id in order {
            if let Some(filter) = Self::from_id(id)
                && !out.contains(&filter)
            {
                out.push(filter);
            }
        }
        for filter in Self::ALL {
            if !out.contains(&filter) {
                out.push(filter);
            }
        }
        out
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Text => "文本",
            Self::Image => "图片",
            Self::Files => "文件",
            Self::Link => "链接",
            Self::Unpasted => "未贴",
            Self::Pasted => "已贴",
        }
    }

    pub(crate) const fn icon(self) -> IconName {
        match self {
            Self::Text => IconName::FileText,
            Self::Image => IconName::Image,
            Self::Files => IconName::Folder,
            Self::Link => IconName::Link,
            Self::Unpasted => IconName::ClipboardX,
            Self::Pasted => IconName::ClipboardCheck,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResponsiveLayoutMode {
    NarrowVertical,
    WideSidebar,
    HorizontalEdge,
}

/// Resolves responsive layout mode from current viewport geometry and split state.
///
/// Matches QcClip's adaptive hierarchy:
/// - Wide short bar (top/bottom edge strip) -> `HorizontalEdge` card flow
/// - Wide tall panel (single pane) -> `WideSidebar` left navigation with text labels
/// - Narrow popup (e.g. default 300x440) -> `NarrowVertical` compact icon-only strip
pub(crate) fn resolve_responsive_layout(
    viewport_width: f32,
    viewport_height: f32,
    split_active: bool,
    horizontal_edge_auto: bool,
) -> ResponsiveLayoutMode {
    if horizontal_edge_auto
        && viewport_width >= HORIZONTAL_EDGE_MIN_WIDTH_PX
        && viewport_height > 0.0
        && (viewport_width / viewport_height) >= HORIZONTAL_EDGE_ASPECT_RATIO
    {
        return ResponsiveLayoutMode::HorizontalEdge;
    }
    if !split_active && viewport_width >= WIDE_SIDEBAR_THRESHOLD_PX {
        return ResponsiveLayoutMode::WideSidebar;
    }
    ResponsiveLayoutMode::NarrowVertical
}

/// Estimates whether horizontal buttons can cleanly show labels alongside icons
/// (adapted from QcClip `tab_bar.rs::horizontal_labels_fit`).
pub(crate) fn horizontal_labels_fit(
    available_width_px: f32,
    share: f32,
    button_count: usize,
    labels: &[&str],
) -> bool {
    if button_count == 0 {
        return false;
    }
    let widest_px = labels
        .iter()
        .map(|label| {
            label
                .chars()
                .map(|ch| if ch.is_ascii() { 6.5 } else { 12.0 })
                .sum::<f32>()
        })
        .fold(0.0_f32, f32::max);
    let slot_width = available_width_px * share / button_count as f32;
    slot_width >= 16.0 + 6.0 + widest_px + 10.0
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ActiveQuickFilters {
    pub(crate) text: bool,
    pub(crate) image: bool,
    pub(crate) files: bool,
    pub(crate) link: bool,
    pub(crate) unpasted: bool,
    pub(crate) pasted: bool,
}

impl ActiveQuickFilters {
    pub(crate) const fn is_active(self, filter: ClipboardQuickFilter) -> bool {
        match filter {
            ClipboardQuickFilter::Text => self.text,
            ClipboardQuickFilter::Image => self.image,
            ClipboardQuickFilter::Files => self.files,
            ClipboardQuickFilter::Link => self.link,
            ClipboardQuickFilter::Unpasted => self.unpasted,
            ClipboardQuickFilter::Pasted => self.pasted,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ViewTabDrag(ClipboardViewTab);

#[derive(Clone, Copy, PartialEq, Eq)]
struct QuickFilterDrag(ClipboardQuickFilter);

struct TabBarDragGhost {
    theme: Theme,
    icon: IconName,
    label: &'static str,
}

impl gpui_kit::Render for TabBarDragGhost {
    fn render(
        &mut self,
        _window: &mut Window,
        _cx: &mut gpui_kit::Context<Self>,
    ) -> impl IntoElement {
        div()
            .px_2()
            .py(px(3.0))
            .rounded(px(RADIUS_CONTROL))
            .border_1()
            .border_color(self.theme.accent)
            .bg(self.theme.surface_raised)
            .shadow_md()
            .flex()
            .items_center()
            .gap_1()
            .child(
                Icon::new(self.icon)
                    .size(px(13.0))
                    .text_color(self.theme.accent_text),
            )
            .child(
                div()
                    .text_size(px(TEXT_META))
                    .text_color(self.theme.accent_text)
                    .whitespace_nowrap()
                    .child(self.label),
            )
    }
}

#[allow(clippy::type_complexity)]
pub(crate) struct SegmentedBarCallbacks {
    pub(crate) on_select_view: Rc<dyn Fn(ClipboardViewTab, &mut Window, &mut App)>,
    pub(crate) on_toggle_filter: Rc<dyn Fn(ClipboardQuickFilter, &mut Window, &mut App)>,
    pub(crate) on_toggle_tags: Rc<dyn Fn(&mut Window, &mut App)>,
    pub(crate) on_toggle_sidebar_collapse: Rc<dyn Fn(&mut App)>,
    pub(crate) on_reorder_view: Rc<dyn Fn(ClipboardViewTab, ClipboardViewTab, &mut App)>,
    pub(crate) on_reorder_filter: Rc<dyn Fn(ClipboardQuickFilter, ClipboardQuickFilter, &mut App)>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_segmented_bar(
    theme: Theme,
    layout_mode: ResponsiveLayoutMode,
    viewport_width: f32,
    sidebar_collapsed: bool,
    active_view: ClipboardViewTab,
    previous_view_index: usize,
    materials_enabled: bool,
    view_tab_order: &[String],
    quick_filter_order: &[String],
    active_filters: ActiveQuickFilters,
    tags_active: bool,
    tags_open: bool,
    callbacks: SegmentedBarCallbacks,
    cx: &App,
) -> AnyElement {
    let tabs = ClipboardViewTab::ordered_tabs(view_tab_order, materials_enabled);
    let filters = ClipboardQuickFilter::ordered_filters(quick_filter_order);
    let active_index = tabs.iter().position(|tab| *tab == active_view).unwrap_or(0);
    let animated = motion_allowed(cx);

    if layout_mode == ResponsiveLayoutMode::WideSidebar {
        return render_sidebar_nav(
            theme,
            sidebar_collapsed,
            &tabs,
            &filters,
            active_index,
            previous_view_index,
            active_view,
            active_filters,
            tags_active,
            tags_open,
            animated,
            callbacks,
        );
    }

    let show_view_labels = horizontal_labels_fit(
        viewport_width,
        0.34,
        tabs.len(),
        &tabs.iter().map(|t| t.label()).collect::<Vec<_>>(),
    );
    let show_filter_labels = horizontal_labels_fit(
        viewport_width,
        0.52,
        filters.len(),
        &filters.iter().map(|f| f.label()).collect::<Vec<_>>(),
    );
    let show_tags_label = viewport_width >= 270.0;

    let tab_count = tabs.len().max(1);
    let from_left = (previous_view_index.min(tab_count - 1) as f32) / tab_count as f32;
    let target_left = (active_index as f32) / tab_count as f32;
    let width_frac = 1.0 / tab_count as f32;

    let indicator_bar = div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(relative(width_frac))
        .rounded(px(RADIUS_CONTROL))
        .bg(theme.accent_soft);
    let indicator: AnyElement = if animated && (from_left - target_left).abs() > 1e-4 {
        indicator_bar
            .with_animation(
                ("clipboard-view-indicator", active_index),
                Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                move |el, delta| {
                    let left = from_left + (target_left - from_left) * delta;
                    el.left(relative(left))
                },
            )
            .into_any_element()
    } else {
        indicator_bar.left(relative(target_left)).into_any_element()
    };

    let view_group = div()
        .debug_selector(|| "clipboard-view-tabs".into())
        .relative()
        .h(px(CONTROL_HEIGHT_COMPACT))
        .flex()
        .items_center()
        .child(indicator)
        .children(tabs.iter().enumerate().map(|(idx, tab)| {
            let selected = idx == active_index;
            let tab_copy = *tab;
            let cb = Rc::clone(&callbacks.on_select_view);
            let reorder_cb = Rc::clone(&callbacks.on_reorder_view);
            let label = tab.label();
            let icon = tab.icon();
            let color = if selected {
                theme.accent_text
            } else {
                theme.text_secondary
            };
            div()
                .id(("clipboard-view-tab", idx))
                .debug_selector(move || format!("clipboard-view-tab-{idx}"))
                .h(px(CONTROL_HEIGHT_COMPACT))
                .flex_1()
                .min_w(px(22.0))
                .px(px(4.0))
                .rounded(px(RADIUS_CONTROL))
                .flex()
                .items_center()
                .justify_center()
                .gap_1()
                .cursor_pointer()
                .when(!selected, |el| el.hover(move |s| s.bg(theme.surface_hover)))
                .tooltip(move |window, cx| {
                    Tooltip::new(format!("{label} · 拖动排序")).build(window, cx)
                })
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    cb(tab_copy, window, cx);
                })
                .on_drag(ViewTabDrag(tab_copy), move |_, _, _, cx| {
                    cx.new(|_| TabBarDragGhost { theme, icon, label })
                })
                .drag_over::<ViewTabDrag>(move |style, dragged, _, _| {
                    if dragged.0 != tab_copy {
                        style.bg(theme.accent_soft)
                    } else {
                        style
                    }
                })
                .on_drop(move |dragged: &ViewTabDrag, _, cx| {
                    if dragged.0 != tab_copy {
                        reorder_cb(dragged.0, tab_copy, cx);
                    }
                })
                .child(Icon::new(icon).size(px(14.0)).text_color(color))
                .when(show_view_labels, |el| {
                    el.child(
                        div()
                            .text_size(px(TEXT_META))
                            .text_color(color)
                            .whitespace_nowrap()
                            .child(label),
                    )
                })
        }));

    let divider = || {
        div()
            .w(px(1.0))
            .h(px(14.0))
            .mx(px(2.0))
            .flex_none()
            .bg(theme.border_subtle)
    };

    let filter_group = (active_view != ClipboardViewTab::Materials).then(|| {
        div()
            .debug_selector(|| "clipboard-quick-filters".into())
            .flex_1()
            .min_w_0()
            .h(px(CONTROL_HEIGHT_COMPACT))
            .flex()
            .items_center()
            .gap(px(1.0))
            .children(filters.iter().enumerate().map(|(idx, &filter)| {
                let active = active_filters.is_active(filter);
                let cb = Rc::clone(&callbacks.on_toggle_filter);
                let reorder_cb = Rc::clone(&callbacks.on_reorder_filter);
                let label = filter.label();
                let icon = filter.icon();
                let color = if active {
                    theme.accent_text
                } else {
                    theme.text_secondary
                };
                div()
                    .id(("clipboard-quick-filter", idx))
                    .debug_selector(move || format!("clipboard-quick-filter-{idx}"))
                    .relative()
                    .h(px(CONTROL_HEIGHT_COMPACT))
                    .flex_1()
                    .min_w(px(18.0))
                    .px(px(1.0))
                    .rounded(px(RADIUS_CONTROL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.surface_hover))
                    .tooltip(move |window, cx| {
                        Tooltip::new(format!("{label} · 拖动排序")).build(window, cx)
                    })
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        cb(filter, window, cx);
                    })
                    .on_drag(QuickFilterDrag(filter), move |_, _, _, cx| {
                        cx.new(|_| TabBarDragGhost { theme, icon, label })
                    })
                    .drag_over::<QuickFilterDrag>(move |style, dragged, _, _| {
                        if dragged.0 != filter {
                            style.bg(theme.accent_soft)
                        } else {
                            style
                        }
                    })
                    .on_drop(move |dragged: &QuickFilterDrag, _, cx| {
                        if dragged.0 != filter {
                            reorder_cb(dragged.0, filter, cx);
                        }
                    })
                    .child(Icon::new(icon).size(px(14.0)).text_color(color))
                    .when(show_filter_labels, |el| {
                        el.child(
                            div()
                                .text_size(px(TEXT_META))
                                .text_color(color)
                                .whitespace_nowrap()
                                .child(label),
                        )
                    })
                    .when(active, |el| {
                        el.child(
                            div()
                                .absolute()
                                .left_1()
                                .right_1()
                                .bottom_0()
                                .h(px(2.0))
                                .rounded_full()
                                .bg(theme.accent),
                        )
                    })
            }))
    });

    let tags_cb = Rc::clone(&callbacks.on_toggle_tags);
    let tags_selected = tags_open || tags_active;
    let tags_button = (active_view != ClipboardViewTab::Materials).then(|| {
        div()
            .id("clipboard-nav-tags-toggle")
            .debug_selector(|| "clipboard-nav-tags-toggle".into())
            .h(px(CONTROL_HEIGHT_COMPACT))
            .px(px(if show_tags_label { 6.0 } else { 7.0 }))
            .rounded(px(RADIUS_CONTROL))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .cursor_pointer()
            .when(tags_selected, |el| {
                el.bg(theme.accent).text_color(theme.accent_foreground)
            })
            .when(!tags_selected, |el| {
                el.text_color(theme.text_secondary)
                    .hover(move |s| s.bg(theme.surface_hover))
            })
            .tooltip(|window, cx| Tooltip::new("彩色标签").build(window, cx))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                tags_cb(window, cx);
            })
            .child(
                Icon::new(IconName::Tag)
                    .size(px(13.0))
                    .text_color(if tags_selected {
                        theme.accent_foreground
                    } else {
                        theme.text_secondary
                    }),
            )
            .when(show_tags_label, |btn| {
                btn.child(
                    div()
                        .text_size(px(TEXT_META))
                        .whitespace_nowrap()
                        .child("标签"),
                )
            })
    });

    div()
        .debug_selector(|| "clipboard-segmented-tab-bar".into())
        .h(px(CONTROL_HEIGHT_COMPACT + 5.0))
        .pb(px(4.0))
        .border_b_1()
        .border_color(theme.border_subtle)
        .flex()
        .items_center()
        .child(view_group)
        .when_some(filter_group, |bar, filters| {
            bar.child(divider()).child(filters)
        })
        .when_some(tags_button, |bar, btn| bar.child(divider()).child(btn))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_sidebar_nav(
    theme: Theme,
    collapsed: bool,
    tabs: &[ClipboardViewTab],
    filters: &[ClipboardQuickFilter],
    active_index: usize,
    previous_view_index: usize,
    active_view: ClipboardViewTab,
    active_filters: ActiveQuickFilters,
    tags_active: bool,
    tags_open: bool,
    animated: bool,
    callbacks: SegmentedBarCallbacks,
) -> AnyElement {
    let width = if collapsed {
        SIDEBAR_COLLAPSED_WIDTH_PX
    } else {
        SIDEBAR_EXPANDED_WIDTH_PX
    };
    let collapse_cb = Rc::clone(&callbacks.on_toggle_sidebar_collapse);
    let row_h = CONTROL_HEIGHT_COMPACT;
    let row_stride = row_h + 4.0;
    let from_top = previous_view_index.min(tabs.len().saturating_sub(1)) as f32 * row_stride;
    let target_top = active_index as f32 * row_stride;

    let indicator_el = div()
        .absolute()
        .left_0()
        .right_0()
        .h(px(row_h))
        .rounded(px(RADIUS_CONTROL))
        .bg(theme.accent_soft);
    let indicator: AnyElement = if animated && (from_top - target_top).abs() > 0.5 {
        indicator_el
            .with_animation(
                ("clipboard-sidebar-indicator", active_index),
                Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                move |el, delta| el.top(px(from_top + (target_top - from_top) * delta)),
            )
            .into_any_element()
    } else {
        indicator_el.top(px(target_top)).into_any_element()
    };

    let view_list = div()
        .relative()
        .flex()
        .flex_col()
        .gap_1()
        .child(indicator)
        .children(tabs.iter().enumerate().map(|(idx, tab)| {
            let selected = idx == active_index;
            let tab_copy = *tab;
            let cb = Rc::clone(&callbacks.on_select_view);
            let reorder_cb = Rc::clone(&callbacks.on_reorder_view);
            let label = tab.label();
            let icon = tab.icon();
            let color = if selected {
                theme.accent_text
            } else {
                theme.text_secondary
            };
            sidebar_nav_item(
                ("clipboard-sidebar-view", idx),
                format!("clipboard-view-tab-{idx}"),
                theme,
                icon,
                label,
                selected,
                false,
                collapsed,
                color,
                move |window, cx| cb(tab_copy, window, cx),
            )
            .on_drag(ViewTabDrag(tab_copy), move |_, _, _, cx| {
                cx.new(|_| TabBarDragGhost { theme, icon, label })
            })
            .drag_over::<ViewTabDrag>(move |style, dragged, _, _| {
                if dragged.0 != tab_copy {
                    style.bg(theme.accent_soft)
                } else {
                    style
                }
            })
            .on_drop(move |dragged: &ViewTabDrag, _, cx| {
                if dragged.0 != tab_copy {
                    reorder_cb(dragged.0, tab_copy, cx);
                }
            })
        }));

    let filter_section = (active_view != ClipboardViewTab::Materials).then(|| {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().h(px(1.0)).my_1().bg(theme.border_subtle))
            .children(filters.iter().enumerate().map(|(idx, &filter)| {
                let active = active_filters.is_active(filter);
                let cb = Rc::clone(&callbacks.on_toggle_filter);
                let reorder_cb = Rc::clone(&callbacks.on_reorder_filter);
                let label = filter.label();
                let icon = filter.icon();
                let color = if active {
                    theme.accent_text
                } else {
                    theme.text_secondary
                };
                sidebar_nav_item(
                    ("clipboard-sidebar-filter", idx),
                    format!("clipboard-quick-filter-{idx}"),
                    theme,
                    icon,
                    label,
                    active,
                    true,
                    collapsed,
                    color,
                    move |window, cx| cb(filter, window, cx),
                )
                .on_drag(QuickFilterDrag(filter), move |_, _, _, cx| {
                    cx.new(|_| TabBarDragGhost { theme, icon, label })
                })
                .drag_over::<QuickFilterDrag>(move |style, dragged, _, _| {
                    if dragged.0 != filter {
                        style.bg(theme.accent_soft)
                    } else {
                        style
                    }
                })
                .on_drop(move |dragged: &QuickFilterDrag, _, cx| {
                    if dragged.0 != filter {
                        reorder_cb(dragged.0, filter, cx);
                    }
                })
            }))
    });

    let tags_cb = Rc::clone(&callbacks.on_toggle_tags);
    let tags_item = (active_view != ClipboardViewTab::Materials).then(|| {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().h(px(1.0)).my_1().bg(theme.border_subtle))
            .child(sidebar_nav_item(
                ("clipboard-sidebar-tags-toggle", 0usize),
                "clipboard-nav-tags-toggle".into(),
                theme,
                IconName::Tag,
                "标签",
                tags_open || tags_active,
                true,
                collapsed,
                if tags_open || tags_active {
                    theme.accent_text
                } else {
                    theme.text_secondary
                },
                move |window, cx| tags_cb(window, cx),
            ))
    });

    div()
        .debug_selector(|| "clipboard-wide-sidebar".into())
        .w(px(width))
        .h_full()
        .flex_none()
        .pr_2()
        .mr_2()
        .border_r_1()
        .border_color(theme.border_subtle)
        .flex()
        .flex_col()
        .child(view_list)
        .children(filter_section)
        .children(tags_item)
        .child(div().flex_1())
        .child(
            Button::new("clipboard-sidebar-collapse")
                .xsmall()
                .ghost()
                .icon(if collapsed {
                    MaterialIcon::ChevronRight
                } else {
                    MaterialIcon::ChevronLeft
                })
                .tooltip(if collapsed {
                    "展开侧边栏"
                } else {
                    "折叠侧边栏"
                })
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    collapse_cb(cx);
                }),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn sidebar_nav_item(
    id: (&'static str, usize),
    debug_name: String,
    theme: Theme,
    icon: IconName,
    label: &'static str,
    selected: bool,
    paint_selected_bg: bool,
    collapsed: bool,
    color: gpui_kit::Rgba,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .debug_selector(move || debug_name.clone())
        .h(px(CONTROL_HEIGHT_COMPACT))
        .px(px(6.0))
        .rounded(px(RADIUS_CONTROL))
        .flex()
        .items_center()
        .when(collapsed, |el| el.justify_center())
        .when(!collapsed, |el| el.justify_start().gap_2())
        .cursor_pointer()
        .when(selected && paint_selected_bg, |el| el.bg(theme.accent_soft))
        .when(!selected, |el| el.hover(move |s| s.bg(theme.surface_hover)))
        .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .child(Icon::new(icon).size(px(14.0)).text_color(color))
        .when(!collapsed, |el| {
            el.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(TEXT_LABEL))
                    .text_color(color)
                    .child(label),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_narrow_sidebar_and_horizontal_edge_modes() {
        assert_eq!(
            resolve_responsive_layout(300.0, 440.0, false, true),
            ResponsiveLayoutMode::NarrowVertical
        );
        assert_eq!(
            resolve_responsive_layout(620.0, 460.0, false, true),
            ResponsiveLayoutMode::WideSidebar
        );
        assert_eq!(
            resolve_responsive_layout(620.0, 460.0, true, true),
            ResponsiveLayoutMode::NarrowVertical
        );
        assert_eq!(
            resolve_responsive_layout(920.0, 260.0, false, true),
            ResponsiveLayoutMode::HorizontalEdge
        );
        assert_eq!(
            resolve_responsive_layout(920.0, 260.0, false, false),
            ResponsiveLayoutMode::WideSidebar
        );
    }

    #[test]
    fn horizontal_label_fit_switches_to_icons_on_narrow_width() {
        assert!(!horizontal_labels_fit(
            300.0,
            0.52,
            6,
            &["文本", "图片", "文件", "链接", "未贴", "已贴"]
        ));
        assert!(horizontal_labels_fit(
            900.0,
            0.52,
            6,
            &["文本", "图片", "文件", "链接", "未贴", "已贴"]
        ));
    }

    #[test]
    fn ordered_tabs_and_filters_preserve_custom_order_and_fill_missing_defaults() {
        let custom_views = vec![
            "materials".to_owned(),
            "history".to_owned(),
            "unknown".to_owned(),
        ];
        assert_eq!(
            ClipboardViewTab::ordered_tabs(&custom_views, true),
            vec![
                ClipboardViewTab::Materials,
                ClipboardViewTab::History,
                ClipboardViewTab::Favorites,
            ]
        );
        assert_eq!(
            ClipboardViewTab::ordered_tabs(&custom_views, false),
            vec![ClipboardViewTab::History, ClipboardViewTab::Favorites]
        );

        let custom_filters = vec!["pasted".to_owned(), "link".to_owned(), "pasted".to_owned()];
        assert_eq!(
            ClipboardQuickFilter::ordered_filters(&custom_filters),
            vec![
                ClipboardQuickFilter::Pasted,
                ClipboardQuickFilter::Link,
                ClipboardQuickFilter::Text,
                ClipboardQuickFilter::Image,
                ClipboardQuickFilter::Files,
                ClipboardQuickFilter::Unpasted,
            ]
        );
    }
}
