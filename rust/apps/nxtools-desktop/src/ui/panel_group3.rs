//! Group 3 ClipboardPanel methods: dual-layer view/filter navigation, dual-pane History|Favorites
//! split, horizontal edge card strip, 7-level Heat Scrollbar, draggable floating toolbar,
//! smooth wheel scrolling, 160ms hover info rows, drag reorder with outside-viewport cancel,
//! lazy HTML adaptive contrast previews, manual favorite creation, and Materials (Emoji/Symbols/Gallery).

use super::*;
use gpui_kit::{AnyElement, Axis, ListOffset};
use nxtools_clipboard::BUILTIN_FAVORITE_CATEGORY_ID;
use nxtools_core::{ClipboardItemDisplayPreset, ClipboardListLayout};

use super::floating_toolbar::{
    FloatingToolbarCallbacks, clamp_floating_toolbar_bottom, render_floating_toolbar,
};
use super::heat_scrollbar::{
    HEAT_HOVER_HIDE_DELAY, HEAT_SCROLL_HIDE_DELAY, HeatScrollbarCallbacks, render_heat_scrollbar,
};
use super::materials::{
    MaterialsCallbacks, MaterialsSubTab, ensure_catalog_loaded, ensure_twemoji_loaded,
    reload_gallery, render_materials_view, schedule_gallery_thumbnails, schedule_twemoji_rasterize,
};
use super::tab_bar::{
    ActiveQuickFilters, ClipboardQuickFilter, ClipboardViewTab, ResponsiveLayoutMode,
    SegmentedBarCallbacks, render_segmented_bar, resolve_responsive_layout,
};

const SPLIT_CENTER_SNAP: f32 = 0.01;
const SPLIT_CENTER_RELEASE: f32 = 0.015;

#[derive(Debug, Clone, Copy)]
pub(super) struct SplitDividerDrag {
    pub(super) start_pos: Pixels,
    pub(super) start_ratio: f32,
    pub(super) current_ratio: f32,
    pub(super) available_extent: Pixels,
    pub(super) side_by_side: bool,
}

impl ClipboardPanel {
    pub(super) fn responsive_layout_mode(&self, window: &Window) -> ResponsiveLayoutMode {
        let size = window.viewport_size();
        let split_active = self.panel_prefs.ui_prefs.list_layout != ClipboardListLayout::Single
            && self.active_view_tab != ClipboardViewTab::Materials;
        resolve_responsive_layout(
            size.width.as_f32(),
            size.height.as_f32(),
            split_active,
            self.panel_prefs.ui_prefs.horizontal_edge_auto_layout,
        )
    }

    pub(super) fn effective_split_ratio(&self) -> f32 {
        self.split_divider_drag
            .map(|drag| drag.current_ratio)
            .unwrap_or_else(|| self.panel_prefs.ui_prefs.split_ratio())
    }

    pub(super) fn set_list_layout(&mut self, layout: ClipboardListLayout, cx: &mut Context<Self>) {
        if self.panel_prefs.ui_prefs.list_layout == layout {
            return;
        }
        self.panel_prefs.ui_prefs.list_layout = layout;
        if layout != ClipboardListLayout::Single {
            if self.active_view_tab == ClipboardViewTab::Materials {
                self.materials.release_images(None, cx);
                self.materials.creating_gallery_group = false;
                self.active_view_tab = ClipboardViewTab::History;
            }
            if self.active_category_id == BUILTIN_FAVORITE_CATEGORY_ID {
                self.active_category_id = BUILTIN_ALL_CATEGORY_ID.into();
                self.refresh_entries(cx);
            } else {
                self.refresh_favorites_split_pane(cx);
            }
            self.favorites_split_initialized = true;
        }
        schedule_entity_update(
            self.application.clone(),
            move |app, cx| {
                app.update_clipboard_ui_prefs(move |prefs| prefs.list_layout = layout, cx);
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn apply_item_display_preset(
        &mut self,
        preset: ClipboardItemDisplayPreset,
        cx: &mut Context<Self>,
    ) {
        self.panel_prefs.ui_prefs.item_display.apply_preset(preset);
        self.info_row_state.reset();
        self.list_scroll.remeasure();
        schedule_entity_update(
            self.application.clone(),
            move |app, cx| {
                app.update_clipboard_ui_prefs(
                    move |prefs| prefs.item_display.apply_preset(preset),
                    cx,
                );
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn toggle_heat_scrollbar(&mut self, cx: &mut Context<Self>) {
        let next = !self.panel_prefs.ui_prefs.heat_scrollbar_enabled;
        self.panel_prefs.ui_prefs.heat_scrollbar_enabled = next;
        schedule_entity_update(
            self.application.clone(),
            move |app, cx| {
                app.update_clipboard_ui_prefs(move |prefs| prefs.heat_scrollbar_enabled = next, cx);
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn toggle_smooth_scroll(&mut self, cx: &mut Context<Self>) {
        let next = !self.panel_prefs.ui_prefs.smooth_scroll_enabled;
        self.panel_prefs.ui_prefs.smooth_scroll_enabled = next;
        self.list_smooth_scroll.set_enabled(next);
        schedule_entity_update(
            self.application.clone(),
            move |app, cx| {
                app.update_clipboard_ui_prefs(move |prefs| prefs.smooth_scroll_enabled = next, cx);
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn toggle_materials_tab(&mut self, cx: &mut Context<Self>) {
        let next = !self.panel_prefs.ui_prefs.materials_tab_enabled;
        self.panel_prefs.ui_prefs.materials_tab_enabled = next;
        if !next && self.active_view_tab == ClipboardViewTab::Materials {
            self.materials.release_images(None, cx);
            self.materials.creating_gallery_group = false;
            self.active_view_tab = ClipboardViewTab::History;
        }
        schedule_entity_update(
            self.application.clone(),
            move |app, cx| {
                app.update_clipboard_ui_prefs(move |prefs| prefs.materials_tab_enabled = next, cx);
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn select_view_tab(
        &mut self,
        tab: ClipboardViewTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_view_tab == tab {
            return;
        }
        let tabs = ClipboardViewTab::ordered_tabs(
            &self.panel_prefs.ui_prefs.view_tab_order,
            self.panel_prefs.ui_prefs.materials_tab_enabled,
        );
        self.previous_view_tab_index = tabs
            .iter()
            .position(|t| *t == self.active_view_tab)
            .unwrap_or(0);
        if self.active_view_tab == ClipboardViewTab::Materials && tab != ClipboardViewTab::Materials
        {
            self.materials.release_images(Some(window), cx);
            self.materials.creating_gallery_group = false;
        }
        self.active_view_tab = tab;
        self.dismiss_preview_for_input("view_tab_changed", cx);
        match tab {
            ClipboardViewTab::History => {
                self.active_split_pane = ClipboardViewTab::History;
                if self.active_category_id == BUILTIN_FAVORITE_CATEGORY_ID {
                    self.select_category(BUILTIN_ALL_CATEGORY_ID.into(), cx);
                }
            }
            ClipboardViewTab::Favorites => {
                if self.panel_prefs.ui_prefs.list_layout == ClipboardListLayout::Single {
                    self.select_category(BUILTIN_FAVORITE_CATEGORY_ID.into(), cx);
                } else {
                    self.active_split_pane = ClipboardViewTab::Favorites;
                }
            }
            ClipboardViewTab::Materials => {
                if self.materials.sub_tab == MaterialsSubTab::Emoji {
                    ensure_twemoji_loaded(&mut self.materials, |p| &mut p.materials, cx);
                } else if self.materials.sub_tab == MaterialsSubTab::Gallery {
                    reload_gallery(&mut self.materials, |p| &mut p.materials, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_quick_filter(
        &mut self,
        filter: ClipboardQuickFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let q = &mut self.history_filters.query;
        match filter {
            ClipboardQuickFilter::Text => {
                q.kind = if q.kind == Some(ClipboardKind::Text) {
                    None
                } else {
                    Some(ClipboardKind::Text)
                };
            }
            ClipboardQuickFilter::Image => {
                q.kind = if q.kind == Some(ClipboardKind::Image) {
                    None
                } else {
                    Some(ClipboardKind::Image)
                };
            }
            ClipboardQuickFilter::Files => {
                q.kind = if q.kind == Some(ClipboardKind::Files) {
                    None
                } else {
                    Some(ClipboardKind::Files)
                };
            }
            ClipboardQuickFilter::Link => {
                q.links_only = !q.links_only;
            }
            ClipboardQuickFilter::Unpasted => {
                q.pasted_state = if q.pasted_state == Some(false) {
                    None
                } else {
                    Some(false)
                };
            }
            ClipboardQuickFilter::Pasted => {
                q.pasted_state = if q.pasted_state == Some(true) {
                    None
                } else {
                    Some(true)
                };
            }
        }
        self.dismiss_preview_for_input("quick_filter_toggled", cx);
        self.refresh_entries(cx);
        if self.panel_prefs.ui_prefs.list_layout != ClipboardListLayout::Single {
            self.refresh_favorites_split_pane(cx);
        }
        self.focus_search_input(window, cx);
        cx.notify();
    }

    pub(super) fn active_quick_filters(&self) -> ActiveQuickFilters {
        let q = &self.history_filters.query;
        ActiveQuickFilters {
            text: q.kind == Some(ClipboardKind::Text),
            image: q.kind == Some(ClipboardKind::Image),
            files: q.kind == Some(ClipboardKind::Files),
            link: q.links_only,
            unpasted: q.pasted_state == Some(false),
            pasted: q.pasted_state == Some(true),
        }
    }

    pub(super) fn reorder_view_tab(
        &mut self,
        source: ClipboardViewTab,
        target: ClipboardViewTab,
        cx: &mut Context<Self>,
    ) {
        if !self
            .panel_prefs
            .ui_prefs
            .move_view_tab(source.id(), target.id())
        {
            return;
        }
        let tabs = ClipboardViewTab::ordered_tabs(
            &self.panel_prefs.ui_prefs.view_tab_order,
            self.panel_prefs.ui_prefs.materials_tab_enabled,
        );
        self.previous_view_tab_index = tabs
            .iter()
            .position(|t| *t == self.active_view_tab)
            .unwrap_or(0);
        let next_order = self.panel_prefs.ui_prefs.view_tab_order.clone();
        schedule_entity_update(
            self.application.clone(),
            move |app, cx| {
                app.update_clipboard_ui_prefs(move |prefs| prefs.view_tab_order = next_order, cx);
            },
            cx,
        );
        self.dismiss_preview_for_input("view_tab_reordered", cx);
        cx.notify();
    }

    pub(super) fn reorder_quick_filter(
        &mut self,
        source: ClipboardQuickFilter,
        target: ClipboardQuickFilter,
        cx: &mut Context<Self>,
    ) {
        if !self
            .panel_prefs
            .ui_prefs
            .move_quick_filter(source.id(), target.id())
        {
            return;
        }
        let next_order = self.panel_prefs.ui_prefs.quick_filter_order.clone();
        schedule_entity_update(
            self.application.clone(),
            move |app, cx| {
                app.update_clipboard_ui_prefs(
                    move |prefs| prefs.quick_filter_order = next_order,
                    cx,
                );
            },
            cx,
        );
        self.dismiss_preview_for_input("quick_filter_reordered", cx);
        cx.notify();
    }

    pub(super) fn render_segmented_navigation(
        &self,
        layout_mode: ResponsiveLayoutMode,
        viewport_width: f32,
        cx: &Context<Self>,
    ) -> AnyElement {
        let panel_view = cx.entity().downgrade();
        let panel_filter = cx.entity().downgrade();
        let panel_tags = cx.entity().downgrade();
        let panel_collapse = cx.entity().downgrade();
        let panel_reorder_view = cx.entity().downgrade();
        let panel_reorder_filter = cx.entity().downgrade();
        render_segmented_bar(
            self.theme,
            layout_mode,
            viewport_width,
            self.sidebar_collapsed,
            self.active_view_tab,
            self.previous_view_tab_index,
            self.panel_prefs.ui_prefs.materials_tab_enabled,
            &self.panel_prefs.ui_prefs.view_tab_order,
            &self.panel_prefs.ui_prefs.quick_filter_order,
            self.active_quick_filters(),
            !self.history_filters.query.tag_ids.is_empty(),
            self.tag_manager_open,
            SegmentedBarCallbacks {
                on_select_view: Rc::new(move |tab, window, app| {
                    let _ = panel_view.update(app, |panel, cx| {
                        panel.select_view_tab(tab, window, cx);
                    });
                }),
                on_toggle_filter: Rc::new(move |filter, window, app| {
                    let _ = panel_filter.update(app, |panel, cx| {
                        panel.toggle_quick_filter(filter, window, cx);
                    });
                }),
                on_toggle_tags: Rc::new(move |window, app| {
                    let _ = panel_tags.update(app, |panel, cx| {
                        if panel.tag_manager_open {
                            panel.close_tag_manager(window, cx);
                        } else {
                            panel.open_tag_manager(window, cx);
                        }
                    });
                }),
                on_toggle_sidebar_collapse: Rc::new(move |app| {
                    let _ = panel_collapse.update(app, |panel, cx| {
                        panel.sidebar_collapsed = !panel.sidebar_collapsed;
                        cx.notify();
                    });
                }),
                on_reorder_view: Rc::new(move |source, target, app| {
                    let _ = panel_reorder_view.update(app, |panel, cx| {
                        panel.reorder_view_tab(source, target, cx);
                    });
                }),
                on_reorder_filter: Rc::new(move |source, target, app| {
                    let _ = panel_reorder_filter.update(app, |panel, cx| {
                        panel.reorder_quick_filter(source, target, cx);
                    });
                }),
            },
            cx,
        )
    }

    pub(super) fn rebuild_heatmap_from_entries(&mut self, items: &[ClipboardItem]) {
        let counts: Vec<u64> = items
            .iter()
            .map(|item| {
                let uses = u64::from(self.use_counts.get(&item.id).copied().unwrap_or(0));
                let copies = u64::from(item.copy_count.saturating_sub(1));
                uses.saturating_add(copies)
            })
            .collect();
        self.heat_map.replace(counts);
    }

    pub(super) fn observe_heat_scroll_activity(
        &mut self,
        horizontal: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.panel_prefs.ui_prefs.heat_scrollbar_enabled {
            return;
        }
        let offset = if horizontal {
            self.horizontal_scroll.offset().x
        } else {
            self.list_scroll.scroll_px_offset_for_scrollbar().y
        };
        if !self.heat_scrollbar.observe_scroll_offset(offset) {
            return;
        }
        self.heat_scrollbar.visible = true;
        if !self.heat_scrollbar.hovered && !self.heat_scrollbar.dragging {
            self.schedule_heat_scrollbar_hide(HEAT_SCROLL_HIDE_DELAY, cx);
        }
        cx.notify();
    }

    pub(super) fn scrub_heat_scrollbar_at(
        &mut self,
        pointer: Point<Pixels>,
        horizontal: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.heat_scrollbar.dragging {
            return;
        }
        let track_bounds = self.heat_scrollbar.bounds;
        let (origin, length, coord) = if horizontal {
            (track_bounds.origin.x, track_bounds.size.width, pointer.x)
        } else {
            (track_bounds.origin.y, track_bounds.size.height, pointer.y)
        };
        if length <= px(0.0) {
            return;
        }
        let ratio = ((coord - origin) / length).clamp(0.0, 1.0);
        self.apply_heat_scrollbar_ratio(ratio, horizontal, cx);
    }

    pub(super) fn apply_heat_scrollbar_ratio(
        &mut self,
        ratio: f32,
        horizontal: bool,
        cx: &mut Context<Self>,
    ) {
        let ratio = ratio.clamp(0.0, 1.0);
        self.list_smooth_scroll.reset();
        if horizontal {
            let max_x = self.horizontal_scroll.max_offset().x.as_f32().max(0.0);
            self.horizontal_scroll
                .set_offset(point(px(-(max_x * ratio)), px(0.0)));
        } else {
            let len = self.entries.borrow().len();
            if len > 0 {
                let target_ix = ((ratio * (len - 1) as f32).round() as usize).min(len - 1);
                self.list_scroll.scroll_to(ListOffset {
                    item_ix: target_ix,
                    offset_in_item: px(0.0),
                });
                self.sync_after_programmatic_scroll(false, cx);
            }
        }
        self.dismiss_preview_for_input("heat_scrollbar_scrub", cx);
        cx.notify();
    }

    pub(super) fn finish_heat_scrollbar_drag(&mut self, cx: &mut Context<Self>) {
        if self.heat_scrollbar.dragging {
            self.heat_scrollbar.dragging = false;
            if !self.heat_scrollbar.hovered {
                self.schedule_heat_scrollbar_hide(HEAT_HOVER_HIDE_DELAY, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn set_heat_scrollbar_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.heat_scrollbar.hovered = hovered;
        if !hovered && !self.heat_scrollbar.dragging {
            self.heat_scrollbar.hovered_bucket = None;
        }
        if hovered {
            self.heat_scrollbar.hide_task = None;
            self.heat_scrollbar.hide_deadline = None;
            self.heat_scrollbar.visible = true;
        } else if !self.heat_scrollbar.dragging {
            self.schedule_heat_scrollbar_hide(HEAT_HOVER_HIDE_DELAY, cx);
        }
        cx.notify();
    }

    fn schedule_heat_scrollbar_hide(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let deadline = Instant::now() + delay;
        self.heat_scrollbar.hide_deadline = Some(
            self.heat_scrollbar
                .hide_deadline
                .map_or(deadline, |prev| prev.max(deadline)),
        );
        if self.heat_scrollbar.hide_task.is_some() {
            return;
        }
        self.heat_scrollbar.hide_task = Some(cx.spawn(async move |panel, cx| {
            let mut wait = delay;
            loop {
                cx.background_executor().timer(wait).await;
                let next_wait = panel
                    .update(cx, |panel, cx| {
                        if !panel.heat_scrollbar.hovered && !panel.heat_scrollbar.dragging {
                            if let Some(remaining) = panel
                                .heat_scrollbar
                                .hide_deadline
                                .and_then(|d| d.checked_duration_since(Instant::now()))
                            {
                                return Some(remaining);
                            }
                            panel.heat_scrollbar.visible = false;
                            panel.heat_scrollbar.hovered_bucket = None;
                            cx.notify();
                        }
                        panel.heat_scrollbar.hide_deadline = None;
                        panel.heat_scrollbar.hide_task = None;
                        None
                    })
                    .ok()
                    .flatten();
                let Some(remaining) = next_wait else {
                    break;
                };
                wait = remaining;
            }
        }));
    }

    pub(super) fn render_heat_scrollbar_overlay(
        &mut self,
        axis: Axis,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.panel_prefs.ui_prefs.heat_scrollbar_enabled || self.heat_map.len() < 3 {
            return div().into_any_element();
        }
        let dark = gpui_kit::component::Theme::global(cx).mode.is_dark();
        let buckets = self.heat_map.buckets();
        let (scrollable, scroll_progress, viewport_fraction) = if axis == Axis::Horizontal {
            let max = self.horizontal_scroll.max_offset().x.as_f32().max(0.0);
            let cur = (-self.horizontal_scroll.offset().x.as_f32()).clamp(0.0, max);
            let vp = self.horizontal_scroll.bounds().size.width.as_f32().max(1.0);
            (
                max > 1.0,
                if max > 0.0 { cur / max } else { 0.0 },
                (vp / (vp + max)).clamp(0.12, 1.0),
            )
        } else {
            let len = self.entries.borrow().len();
            let max_px = self
                .list_scroll
                .max_offset_for_scrollbar()
                .y
                .as_f32()
                .max(0.0);
            let vp = self
                .list_scroll
                .viewport_bounds()
                .size
                .height
                .as_f32()
                .max(1.0);
            let est_total_h = (len as f32 * history::TEXT_ROW_HEIGHT).max(vp + max_px);
            let top_ix = self.list_scroll.logical_scroll_top().item_ix;
            let progress = if len > 1 {
                (top_ix as f32 / (len - 1) as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (
                max_px > 1.0 || est_total_h > vp + 1.0,
                progress,
                (vp / est_total_h.max(1.0)).clamp(0.12, 1.0),
            )
        };

        let p_hover = cx.entity().downgrade();
        let p_bucket = cx.entity().downgrade();
        let p_jump = cx.entity().downgrade();
        let p_scrub = cx.entity().downgrade();
        let p_end = cx.entity().downgrade();
        let p_bounds = cx.entity().downgrade();

        render_heat_scrollbar(
            "clipboard-heat-scrollbar-rail",
            self.theme,
            dark,
            buckets,
            &self.heat_scrollbar,
            scroll_progress,
            viewport_fraction,
            scrollable,
            axis,
            HeatScrollbarCallbacks {
                on_hover: Rc::new(move |hovered, _, app| {
                    let _ = p_hover.update(app, |panel, cx| {
                        panel.set_heat_scrollbar_hovered(hovered, cx);
                    });
                }),
                on_hover_bucket: Rc::new(move |slot, _, app| {
                    let _ = p_bucket.update(app, |panel, cx| {
                        if panel.heat_scrollbar.hovered_bucket != slot {
                            panel.heat_scrollbar.hovered_bucket = slot;
                            cx.notify();
                        }
                    });
                }),
                on_jump_index: Rc::new(move |index, _, app| {
                    let _ = p_jump.update(app, |panel, cx| {
                        panel.heat_scrollbar.dragging = true;
                        panel.list_smooth_scroll.reset();
                        let len = panel.entries.borrow().len();
                        if index < len {
                            panel.selected_entry_index = Some(index);
                            if axis == Axis::Horizontal {
                                let visible_count = len.min(64);
                                let clamped = index.min(visible_count.saturating_sub(1));
                                let max_x =
                                    panel.horizontal_scroll.max_offset().x.as_f32().max(0.0);
                                let ratio = if visible_count > 1 {
                                    clamped as f32 / (visible_count - 1) as f32
                                } else {
                                    0.0
                                };
                                panel
                                    .horizontal_scroll
                                    .set_offset(point(px(-(max_x * ratio)), px(0.0)));
                            } else {
                                panel.list_scroll.scroll_to(ListOffset {
                                    item_ix: index,
                                    offset_in_item: px(0.0),
                                });
                                panel.sync_after_programmatic_scroll(false, cx);
                            }
                        }
                        panel.dismiss_preview_for_input("heat_scrollbar_scrub", cx);
                        cx.notify();
                    });
                }),
                on_scrub_ratio: Rc::new(move |ratio, _, app| {
                    let _ = p_scrub.update(app, |panel, cx| {
                        panel.apply_heat_scrollbar_ratio(ratio, axis == Axis::Horizontal, cx);
                    });
                }),
                on_drag_end: Rc::new(move |_, app| {
                    let _ = p_end.update(app, |panel, cx| {
                        panel.finish_heat_scrollbar_drag(cx);
                    });
                }),
                on_bounds: Rc::new(move |bounds, app| {
                    let _ = p_bounds.update(app, |panel, _| {
                        panel.heat_scrollbar.bounds = bounds;
                    });
                }),
            },
        )
    }

    pub(super) fn render_draggable_floating_toolbar(
        &self,
        horizontal: bool,
        is_scrolled: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let show_new_favorite = self.panel_prefs.ui_prefs.list_layout
            == ClipboardListLayout::Single
            && (self.active_view_tab == ClipboardViewTab::Favorites
                || self.active_category_id == BUILTIN_FAVORITE_CATEGORY_ID);
        let show_scroll_top = if horizontal {
            self.horizontal_scroll.offset().x < px(-48.0) || self.window_start_offset > 0
        } else {
            is_scrolled
        };
        let container_h = self.list_viewport_bounds.size.height.as_f32().max(120.0);
        let bottom_px = clamp_floating_toolbar_bottom(
            self.floating_toolbar_bottom,
            container_h,
            show_scroll_top,
            show_new_favorite,
        );

        let p_top = cx.entity().downgrade();
        let p_fav = cx.entity().downgrade();
        let p_start = cx.entity().downgrade();
        let p_move = cx.entity().downgrade();
        let p_end = cx.entity().downgrade();

        render_floating_toolbar(
            self.theme,
            bottom_px,
            self.floating_toolbar_drag.is_some(),
            horizontal,
            show_scroll_top,
            show_new_favorite,
            FloatingToolbarCallbacks {
                on_scroll_top: Rc::new(move |window, app| {
                    let _ = p_top.update(app, |panel, cx| {
                        panel.list_smooth_scroll.reset();
                        panel.horizontal_scroll.set_offset(point(px(0.0), px(0.0)));
                        panel.scroll_to_top_entry(window, cx);
                    });
                }),
                on_new_favorite: Rc::new(move |window, app| {
                    let _ = p_fav.update(app, |panel, cx| {
                        panel.open_new_favorite_modal(window, cx);
                    });
                }),
                on_drag_start: Rc::new(move |mouse_y, app| {
                    let _ = p_start.update(app, |panel, cx| {
                        panel.floating_toolbar_bottom = bottom_px;
                        panel.floating_toolbar_drag =
                            Some(super::floating_toolbar::FloatingToolbarDrag {
                                start_mouse_y: mouse_y,
                                start_bottom: bottom_px,
                            });
                        cx.notify();
                    });
                }),
                on_drag_move: Rc::new(move |mouse_y, app| {
                    let _ = p_move.update(app, |panel, cx| {
                        panel.update_floating_toolbar_drag(mouse_y, horizontal, cx);
                    });
                }),
                on_drag_end: Rc::new(move |app| {
                    let _ = p_end.update(app, |panel, cx| {
                        panel.finish_floating_toolbar_drag(cx);
                    });
                }),
            },
        )
    }

    pub(super) fn update_floating_toolbar_drag(
        &mut self,
        mouse_y: Pixels,
        horizontal: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.floating_toolbar_drag else {
            return;
        };
        let delta_y = (drag.start_mouse_y - mouse_y).as_f32();
        let container_h = self.list_viewport_bounds.size.height.as_f32().max(120.0);
        let show_new_favorite = self.panel_prefs.ui_prefs.list_layout
            == ClipboardListLayout::Single
            && (self.active_view_tab == ClipboardViewTab::Favorites
                || self.active_category_id == BUILTIN_FAVORITE_CATEGORY_ID);
        let show_scroll_top = if horizontal {
            self.horizontal_scroll.offset().x < px(-48.0) || self.window_start_offset > 0
        } else {
            self.list_is_scrolled || self.window_start_offset > 0
        };
        let next = clamp_floating_toolbar_bottom(
            drag.start_bottom + delta_y,
            container_h,
            show_scroll_top,
            show_new_favorite,
        );
        if (next - self.floating_toolbar_bottom).abs() > 0.5 {
            self.floating_toolbar_bottom = next;
            cx.notify();
        }
    }

    pub(super) fn finish_floating_toolbar_drag(&mut self, cx: &mut Context<Self>) {
        if self.floating_toolbar_drag.take().is_some() {
            let saved = self.floating_toolbar_bottom.round() as u16;
            self.panel_prefs.ui_prefs.floating_toolbar_bottom_px = saved;
            schedule_entity_update(
                self.application.clone(),
                move |app, cx| {
                    app.update_clipboard_ui_prefs(
                        move |prefs| prefs.floating_toolbar_bottom_px = saved,
                        cx,
                    );
                },
                cx,
            );
            cx.notify();
        }
    }

    pub(super) fn handle_row_hover_for_info_row(
        &mut self,
        item_id: i64,
        index: usize,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        if self.panel_prefs.ui_prefs.item_display.info_visibility
            != nxtools_core::ClipboardItemRegionVisibility::Hover
            || !self.panel_prefs.ui_prefs.item_display.shows_info_row()
        {
            return;
        }
        let animated = crate::ui::motion::motion_allowed(cx);
        let affected =
            self.info_row_state
                .set_hovered(item_id, index, hovered, animated, Instant::now());
        if !affected.is_empty() {
            for row_idx in affected {
                self.list_scroll.remeasure_items(row_idx..row_idx + 1);
            }
            cx.notify();
        }
    }

    pub(super) fn request_html_preview_for_item(&mut self, item_id: i64, cx: &mut Context<Self>) {
        if !self.html_format_ids.contains(&item_id)
            || self.html_previews.contains_key(&item_id)
            || self.html_preview_pending.contains(&item_id)
        {
            return;
        }
        self.html_preview_pending.insert(item_id);
        let worker = self.history_worker.clone();
        cx.spawn(async move |panel, cx| {
            let parsed = worker
                .html_format_payload_async(item_id, 32 * 1024)
                .await
                .ok()
                .flatten()
                .and_then(|raw| nxtools_clipboard::parse_html_preview(&raw, 400));
            let _ = panel.update(cx, |panel, cx| {
                panel.html_preview_pending.remove(&item_id);
                Rc::make_mut(&mut panel.html_previews).insert(item_id, parsed);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn commit_item_reorder(
        &mut self,
        source_id: i64,
        target_id: i64,
        cx: &mut Context<Self>,
    ) {
        let worker = self.history_worker.clone();
        cx.spawn(async move |panel, cx| {
            let moved = worker
                .reorder_item_async(source_id, target_id)
                .await
                .unwrap_or(false);
            if moved {
                let _ = panel.update(cx, |panel, cx| {
                    panel.refresh_entries(cx);
                    if panel.panel_prefs.ui_prefs.list_layout != ClipboardListLayout::Single {
                        panel.refresh_favorites_split_pane(cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn open_new_favorite_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_preview_for_input("new_favorite_open", cx);
        self.category_editor = None;
        self.editing_item_id = None;
        self.note_editor_item_id = None;
        self.tag_manager_open = false;
        self.new_favorite_open = true;
        self.new_favorite_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.new_favorite_note_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.new_favorite_input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(super) fn save_new_favorite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.new_favorite_input.read(cx).value().to_string();
        let note = self.new_favorite_note_input.read(cx).value().to_string();
        if text.trim().is_empty() {
            self.set_operation_status(PanelStatus::Error("请输入收藏文本内容".into()), cx);
            cx.notify();
            return;
        }
        self.new_favorite_open = false;
        let worker = self.history_worker.clone();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        cx.spawn(async move |panel, cx| {
            let result = worker.create_manual_favorite_async(text, note, now).await;
            let _ = panel.update(cx, |panel, cx| {
                match result {
                    Ok(_) => {
                        panel
                            .set_operation_status(PanelStatus::Notice("已新增收藏条目".into()), cx);
                        panel.refresh_entries(cx);
                        if panel.panel_prefs.ui_prefs.list_layout != ClipboardListLayout::Single {
                            panel.refresh_favorites_split_pane(cx);
                        }
                    }
                    Err(err) => {
                        panel.set_operation_status(
                            PanelStatus::Error(format!("新增收藏失败：{err}")),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
        self.focus_search_input(window, cx);
        cx.notify();
    }

    pub(super) fn render_new_favorite_overlay(&self, cx: &Context<Self>) -> AnyElement {
        let theme = self.theme;
        let save_panel = cx.entity().downgrade();
        let cancel_panel = cx.entity().downgrade();
        div()
            .debug_selector(|| "clipboard-new-favorite-modal".into())
            .absolute()
            .top(px(40.0))
            .left_2()
            .right_2()
            .p_2()
            .rounded(px(RADIUS_CONTROL))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_raised)
            .shadow_lg()
            .occlude()
            .flex()
            .flex_col()
            .gap_2()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_size(px(TEXT_BODY))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child("新增收藏条目"),
            )
            .child(
                gpui_kit::component::input::Textarea::new(&self.new_favorite_input)
                    .h(px(88.0))
                    .small(),
            )
            .child(
                Input::new(&self.new_favorite_note_input)
                    .xsmall()
                    .aria_label("可选备注"),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("clipboard-new-fav-cancel")
                            .xsmall()
                            .outline()
                            .label("取消")
                            .on_click(move |_, window, app| {
                                app.stop_propagation();
                                let _ = cancel_panel.update(app, |panel, cx| {
                                    panel.new_favorite_open = false;
                                    panel.focus_search_input(window, cx);
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        Button::new("clipboard-new-fav-save")
                            .xsmall()
                            .primary()
                            .label("保存收藏")
                            .on_click(move |_, window, app| {
                                app.stop_propagation();
                                let _ = save_panel.update(app, |panel, cx| {
                                    panel.save_new_favorite(window, cx);
                                });
                            }),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn save_clipboard_image_to_gallery(
        &mut self,
        image_path: &str,
        cx: &mut Context<Self>,
    ) {
        let path = PathBuf::from(image_path);
        let Some(service) = self.materials.gallery_service.clone() else {
            return;
        };
        let active_group = self.materials.active_gallery_group().cloned();
        match active_group
            .ok_or_else(String::new)
            .or_else(|_| service.ensure_default_group())
            .and_then(|group| service.import_image(&group, &path))
        {
            Ok(_) => {
                reload_gallery(&mut self.materials, |p| &mut p.materials, cx);
                self.set_operation_status(PanelStatus::Notice("已保存到图库".into()), cx);
            }
            Err(error) => {
                self.set_operation_status(PanelStatus::Error(error), cx);
            }
        }
        cx.notify();
    }

    pub(super) fn refresh_favorites_split_pane(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().trim().to_owned();
        let scope = self.search_scope;
        let filters = self.history_filters.query.clone();
        let worker = self.history_worker.clone();
        let generation = self.favorites_query_generation.wrapping_add(1);
        self.favorites_query_generation = generation;
        cx.spawn(async move |panel, cx| {
            let result = worker
                .query_favorites_summary_page_async(&query, scope, HISTORY_PAGE_SIZE, filters)
                .await;
            let Ok(page) = result else {
                return;
            };
            let _ = panel.update(cx, |panel, cx| {
                if panel.favorites_query_generation != generation {
                    return;
                }
                let summary_counts = Rc::make_mut(&mut panel.summary_counts);
                let use_counts = Rc::make_mut(&mut panel.use_counts);
                let item_tags = Rc::make_mut(&mut panel.item_tags);
                let item_notes = Rc::make_mut(&mut panel.item_notes);
                let edited_overlay_items = Rc::make_mut(&mut panel.edited_overlay_items);
                let mut items = Vec::with_capacity(page.items.len());
                for summary in page.items {
                    summary_counts.insert(summary.item.id, summary.text_character_count);
                    if summary.use_count > 0 {
                        use_counts.insert(summary.item.id, summary.use_count);
                    }
                    if !summary.tags.is_empty() {
                        item_tags.insert(summary.item.id, summary.tags);
                    }
                    if !summary.note.is_empty() {
                        item_notes.insert(summary.item.id, summary.note);
                    }
                    if summary.has_edited_overlay {
                        edited_overlay_items.insert(summary.item.id);
                    }
                    items.push(summary.item);
                }
                let count = items.len();
                *panel.favorites_entries.borrow_mut() = items;
                panel.favorites_total = page.total;
                panel.favorites_list_scroll.reset(count);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_split_divider(
        &self,
        side_by_side: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let dragging = self.split_divider_drag.is_some();
        let p_down = cx.entity().downgrade();
        let p_dbl = cx.entity().downgrade();
        div()
            .id("clipboard-split-divider")
            .debug_selector(|| "clipboard-split-divider".into())
            .flex_none()
            .when(side_by_side, |el| el.w(px(6.0)).h_full().cursor_ew_resize())
            .when(!side_by_side, |el| {
                el.h(px(6.0)).w_full().cursor_ns_resize()
            })
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, move |event, _, app| {
                app.stop_propagation();
                if event.click_count >= 2 {
                    let _ = p_dbl.update(app, |panel, cx| {
                        panel.reset_split_ratio(cx);
                    });
                    return;
                }
                let _ = p_down.update(app, |panel, cx| {
                    let bounds = panel.split_container_bounds;
                    let available = if side_by_side {
                        bounds.size.width - px(6.0)
                    } else {
                        bounds.size.height - px(6.0)
                    };
                    if available <= px(20.0) {
                        return;
                    }
                    let start_pos = if side_by_side {
                        event.position.x
                    } else {
                        event.position.y
                    };
                    let start_ratio = panel.effective_split_ratio();
                    panel.split_divider_drag = Some(SplitDividerDrag {
                        start_pos,
                        start_ratio,
                        current_ratio: start_ratio,
                        available_extent: available,
                        side_by_side,
                    });
                    cx.notify();
                });
            })
            .child(
                div()
                    .when(side_by_side, |el| el.w(px(2.0)).h(px(28.0)))
                    .when(!side_by_side, |el| el.h(px(2.0)).w(px(28.0)))
                    .rounded_full()
                    .bg(if dragging { theme.accent } else { theme.border }),
            )
            .into_any_element()
    }

    pub(super) fn update_split_divider_drag(
        &mut self,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.split_divider_drag.as_mut() else {
            return;
        };
        let pos = if drag.side_by_side {
            pointer.x
        } else {
            pointer.y
        };
        let mut ratio = (drag.start_ratio
            + ((pos - drag.start_pos).as_f32() / drag.available_extent.as_f32()))
        .clamp(0.25, 0.75);
        let threshold = if (drag.current_ratio - 0.5).abs() < 1e-4 {
            SPLIT_CENTER_RELEASE
        } else {
            SPLIT_CENTER_SNAP
        };
        if (ratio - 0.5).abs() <= threshold {
            ratio = 0.5;
        }
        if (drag.current_ratio - ratio).abs() > 1e-4 {
            drag.current_ratio = ratio;
            cx.notify();
        }
    }

    pub(super) fn finish_split_divider_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.split_divider_drag.take() {
            let ratio = drag.current_ratio;
            self.panel_prefs.ui_prefs.set_split_ratio(ratio);
            schedule_entity_update(
                self.application.clone(),
                move |app, cx| {
                    app.update_clipboard_ui_prefs(move |prefs| prefs.set_split_ratio(ratio), cx);
                },
                cx,
            );
            cx.notify();
        }
    }

    pub(super) fn reset_split_ratio(&mut self, cx: &mut Context<Self>) {
        self.split_divider_drag = None;
        self.panel_prefs.ui_prefs.set_split_ratio(0.5);
        schedule_entity_update(
            self.application.clone(),
            |app, cx| {
                app.update_clipboard_ui_prefs(|prefs| prefs.set_split_ratio(0.5), cx);
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn render_favorites_pane_column(
        &self,
        available_image_width: f32,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let active = self.active_split_pane == ClipboardViewTab::Favorites;
        let fav_entries = Rc::clone(&self.favorites_entries);
        let empty = fav_entries.borrow().is_empty();
        let panel_activate = cx.entity().downgrade();
        let panel_add_fav = cx.entity().downgrade();
        let panel_action = cx.entity().downgrade();
        let panel_unfav = cx.entity().downgrade();
        let panel_delete = cx.entity().downgrade();
        let use_counts = Rc::clone(&self.use_counts);
        let item_tags = Rc::clone(&self.item_tags);
        let item_notes = Rc::clone(&self.item_notes);
        let display_cfg = self.panel_prefs.ui_prefs.item_display;
        let total = self.favorites_total;
        let _ = available_image_width;

        div()
            .debug_selector(|| "clipboard-split-favorites-pane".into())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .rounded(px(RADIUS_CONTROL))
            .border_1()
            .border_color(if active {
                theme.accent.opacity(0.45)
            } else {
                theme.border_subtle
            })
            .p_1()
            .on_mouse_down(MouseButton::Left, move |_, _, app| {
                let _ = panel_activate.update(app, |panel, cx| {
                    if panel.active_split_pane != ClipboardViewTab::Favorites {
                        panel.active_split_pane = ClipboardViewTab::Favorites;
                        panel.dismiss_preview_for_input("split_pane_activated", cx);
                        cx.notify();
                    }
                });
            })
            .child(
                div()
                    .h(px(22.0))
                    .mb_1()
                    .px_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Icon::new(MaterialIcon::Star)
                                    .size(px(12.0))
                                    .text_color(theme.accent),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_META))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_secondary)
                                    .child(format!("收藏 ({total})")),
                            ),
                    )
                    .child(
                        Button::new("clipboard-split-new-favorite")
                            .debug_selector(|| "clipboard-split-new-favorite".into())
                            .ghost()
                            .xsmall()
                            .icon(MaterialIcon::Add)
                            .accessibility_label("新增收藏")
                            .tooltip("新增收藏条目")
                            .on_click(move |_, window, app| {
                                app.stop_propagation();
                                let _ = panel_add_fav.update(app, |panel, cx| {
                                    panel.open_new_favorite_modal(window, cx);
                                });
                            }),
                    ),
            )
            .child(if empty {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(TEXT_META))
                    .text_color(theme.text_muted)
                    .child("暂无收藏条目，点击右上角 + 新增")
                    .into_any_element()
            } else {
                list(self.favorites_list_scroll.clone(), move |index, _, _| {
                    let Some(entry) = fav_entries.borrow().get(index).cloned().map(Rc::new) else {
                        return div().into_any_element();
                    };
                    let paste_entry = Rc::clone(&entry);
                    let unfav_entry = Rc::clone(&entry);
                    let del_entry = Rc::clone(&entry);
                    let panel = panel_action.clone();
                    let unfav_panel = panel_unfav.clone();
                    let del_panel = panel_delete.clone();
                    let entry_id = entry.id;
                    let uses = use_counts.get(&entry.id).copied().unwrap_or(0);
                    let tags = item_tags.get(&entry.id).cloned().unwrap_or_default();
                    let note = item_notes.get(&entry.id).cloned();
                    let rel_time = super::history::relative_time(entry.captured_at_unix_ms);
                    let kind_icon = match entry.kind {
                        ClipboardKind::Text => MaterialIcon::TextFields,
                        ClipboardKind::Image => MaterialIcon::Image,
                        ClipboardKind::Files => MaterialIcon::Folder,
                    };
                    let source_label = if entry.source.process_name.is_empty() {
                        "收藏".to_owned()
                    } else {
                        entry.source.process_name.clone()
                    };
                    let preview_label = match entry.kind {
                        ClipboardKind::Text => entry.text.chars().take(180).collect::<String>(),
                        ClipboardKind::Image => {
                            format!("图片 {}×{}", entry.image_width, entry.image_height)
                        }
                        ClipboardKind::Files => format!("{} 个文件", entry.file_paths.len()),
                    };
                    let status_color = if display_cfg.pinned_border && entry.is_pinned {
                        Some(theme.accent)
                    } else if display_cfg.pasted_border && uses > 0 {
                        Some(theme.success)
                    } else {
                        None
                    };
                    let row_group = gpui_kit::SharedString::from(format!("split-fav-group-{entry_id}"));
                    div()
                        .id(("split-fav-row", entry.id as u64))
                        .pb_1()
                        .child(
                            div()
                                .id(("split-fav-card", entry.id as u64))
                                .group(row_group.clone())
                                .w_full()
                                .px_2()
                                .py(px(5.0))
                                .rounded_md()
                                .border_1()
                                .border_color(theme.border_subtle)
                                .when_some(status_color, |row, c| row.border_l_2().border_color(c))
                                .bg(theme.surface)
                                .cursor_pointer()
                                .hover(move |s| s.bg(theme.surface_hover))
                                .on_click(move |_, window, app| {
                                    app.stop_propagation();
                                    let _ = panel.update(app, |panel, cx| {
                                        panel.activate_entry(
                                            &paste_entry,
                                            ClipboardAction::OriginalPaste,
                                            window,
                                            cx,
                                        );
                                    });
                                })
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            Icon::new(kind_icon)
                                                .size(px(12.0))
                                                .text_color(theme.text_muted),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .truncate()
                                                .text_size(px(TEXT_META))
                                                .text_color(theme.text_secondary)
                                                .child(source_label),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .whitespace_nowrap()
                                                .text_size(px(TEXT_META))
                                                .text_color(theme.text_muted)
                                                .child(rel_time),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .flex()
                                                .items_center()
                                                .gap(px(2.0))
                                                .invisible()
                                                .group_hover(row_group, |s| s.visible())
                                                .child(
                                                    Button::new(("split-fav-unstar", entry_id as u64))
                                                        .ghost()
                                                        .xsmall()
                                                        .icon(MaterialIcon::Star)
                                                        .tooltip("取消收藏")
                                                        .on_click(move |_, window, app| {
                                                            app.stop_propagation();
                                                            let _ = unfav_panel.update(app, |panel, cx| {
                                                                panel.handle_item_action(
                                                                    &unfav_entry,
                                                                    ClipboardItemAction::ToggleFavorite,
                                                                    window,
                                                                    cx,
                                                                );
                                                            });
                                                        }),
                                                )
                                                .child(
                                                    Button::new(("split-fav-del", entry_id as u64))
                                                        .ghost()
                                                        .xsmall()
                                                        .icon(MaterialIcon::Delete)
                                                        .tooltip("删除")
                                                        .on_click(move |_, window, app| {
                                                            app.stop_propagation();
                                                            let _ = del_panel.update(app, |panel, cx| {
                                                                panel.handle_item_action(
                                                                    &del_entry,
                                                                    ClipboardItemAction::Delete,
                                                                    window,
                                                                    cx,
                                                                );
                                                            });
                                                        }),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .max_h(px(36.0))
                                        .overflow_hidden()
                                        .text_size(px(TEXT_BODY))
                                        .line_height(px(LINE_HEIGHT_BODY))
                                        .text_color(theme.text)
                                        .whitespace_normal()
                                        .child(preview_label),
                                )
                                .when(!tags.is_empty() || note.is_some(), |col| {
                                    col.child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(4.0))
                                            .children(tags.iter().map(|t| {
                                                let sw = super::tags_panel::tag_hsla(&t.color);
                                                div()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded_full()
                                                    .bg(sw.opacity(0.16))
                                                    .border_1()
                                                    .border_color(sw.opacity(0.45))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(3.0))
                                                    .child(
                                                        div()
                                                            .w(px(5.0))
                                                            .h(px(5.0))
                                                            .rounded_full()
                                                            .bg(sw),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(TEXT_META))
                                                            .text_color(theme.text_secondary)
                                                            .child(t.name.clone()),
                                                    )
                                            }))
                                            .when_some(note, |row, n| {
                                                row.child(
                                                    div()
                                                        .text_size(px(TEXT_META))
                                                        .text_color(theme.text_muted)
                                                        .truncate()
                                                        .child(format!("备注：{n}")),
                                                )
                                            }),
                                    )
                                }),
                        )
                        .into_any_element()
                })
                .w_full()
                .flex_1()
                .into_any_element()
            })
            .into_any_element()
    }

    pub(super) fn render_materials_pane(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = self.search_input.read(cx).value().to_string();
        let recent_emojis = self.panel_prefs.ui_prefs.recent_emojis.clone();
        let recent_symbols = self.panel_prefs.ui_prefs.recent_symbols.clone();

        let p_sub = cx.entity().downgrade();
        let p_ecat = cx.entity().downgrade();
        let p_sgrp = cx.entity().downgrade();
        let p_epick = cx.entity().downgrade();
        let p_spick = cx.entity().downgrade();
        let p_ggrp = cx.entity().downgrade();
        let p_gnew_toggle = cx.entity().downgrade();
        let p_gnew_ok = cx.entity().downgrade();
        let p_gimport = cx.entity().downgrade();
        let p_gpick = cx.entity().downgrade();
        let p_gdel = cx.entity().downgrade();

        let (element, visible_emoji_indices, visible_gallery_paths) = render_materials_view(
            self.theme,
            &self.materials,
            &query,
            &recent_emojis,
            &recent_symbols,
            self.list_width,
            MaterialsCallbacks {
                on_select_sub_tab: Rc::new(move |tab, window, app| {
                    let _ = p_sub.update(app, |panel, cx| {
                        if panel.materials.sub_tab != tab {
                            panel.materials.release_images(Some(window), cx);
                        }
                        panel.materials.creating_gallery_group = false;
                        panel.materials.sub_tab = tab;
                        match tab {
                            MaterialsSubTab::Emoji => {
                                ensure_twemoji_loaded(
                                    &mut panel.materials,
                                    |p| &mut p.materials,
                                    cx,
                                );
                            }
                            MaterialsSubTab::Gallery => {
                                reload_gallery(&mut panel.materials, |p| &mut p.materials, cx);
                            }
                            MaterialsSubTab::Symbols => {}
                        }
                        cx.notify();
                    });
                }),
                on_select_emoji_cat: Rc::new(move |cat, app| {
                    let _ = p_ecat.update(app, |panel, cx| {
                        panel.materials.emoji_category = cat;
                        cx.notify();
                    });
                }),
                on_select_symbol_group: Rc::new(move |grp, app| {
                    let _ = p_sgrp.update(app, |panel, cx| {
                        panel.materials.symbol_group = grp;
                        cx.notify();
                    });
                }),
                on_pick_emoji: Rc::new(move |glyph, window, app| {
                    let win = window.window_handle();
                    let _ = p_epick.update(app, |panel, cx| {
                        let target = panel.target.clone();
                        if target.window_handle == 0 {
                            panel.set_operation_status(
                                PanelStatus::Error("原目标窗口已经不可用".into()),
                                cx,
                            );
                            cx.notify();
                            return;
                        }
                        let glyph_for_prefs = glyph.clone();
                        let command_id = uuid::Uuid::new_v4();
                        let fixed = panel.fixed_display;
                        let panel_weak = cx.entity().downgrade();
                        panel.panel_prefs.ui_prefs.record_recent_emoji(&glyph);
                        schedule_entity_update(
                            panel.application.clone(),
                            move |owner, cx| {
                                owner.update_clipboard_ui_prefs(
                                    move |prefs| prefs.record_recent_emoji(&glyph_for_prefs),
                                    cx,
                                );
                                let dispatched =
                                    owner.paste_material_text(glyph, target, command_id, cx);
                                cx.defer(move |cx| {
                                    let _ = win.update(cx, |_, window, cx| {
                                        let _ = panel_weak.update(cx, |panel, cx| {
                                            if dispatched {
                                                if !fixed && !panel.fixed_display {
                                                    panel.close_with_reason(
                                                        window,
                                                        cx,
                                                        PopupCloseReason::PasteSuccess {
                                                            command_id,
                                                        },
                                                    );
                                                }
                                            } else {
                                                panel.set_operation_status(
                                                    PanelStatus::Error("粘贴表情失败".into()),
                                                    cx,
                                                );
                                                cx.notify();
                                            }
                                        });
                                    });
                                });
                            },
                            cx,
                        );
                    });
                }),
                on_pick_symbol: Rc::new(move |glyph, window, app| {
                    let win = window.window_handle();
                    let _ = p_spick.update(app, |panel, cx| {
                        let target = panel.target.clone();
                        if target.window_handle == 0 {
                            panel.set_operation_status(
                                PanelStatus::Error("原目标窗口已经不可用".into()),
                                cx,
                            );
                            cx.notify();
                            return;
                        }
                        let glyph_for_prefs = glyph.clone();
                        let command_id = uuid::Uuid::new_v4();
                        let fixed = panel.fixed_display;
                        let panel_weak = cx.entity().downgrade();
                        panel.panel_prefs.ui_prefs.record_recent_symbol(&glyph);
                        schedule_entity_update(
                            panel.application.clone(),
                            move |owner, cx| {
                                owner.update_clipboard_ui_prefs(
                                    move |prefs| prefs.record_recent_symbol(&glyph_for_prefs),
                                    cx,
                                );
                                let dispatched =
                                    owner.paste_material_text(glyph, target, command_id, cx);
                                cx.defer(move |cx| {
                                    let _ = win.update(cx, |_, window, cx| {
                                        let _ = panel_weak.update(cx, |panel, cx| {
                                            if dispatched {
                                                if !fixed && !panel.fixed_display {
                                                    panel.close_with_reason(
                                                        window,
                                                        cx,
                                                        PopupCloseReason::PasteSuccess {
                                                            command_id,
                                                        },
                                                    );
                                                }
                                            } else {
                                                panel.set_operation_status(
                                                    PanelStatus::Error("粘贴符号失败".into()),
                                                    cx,
                                                );
                                                cx.notify();
                                            }
                                        });
                                    });
                                });
                            },
                            cx,
                        );
                    });
                }),
                on_select_gallery_group: Rc::new(move |group_id, app| {
                    let _ = p_ggrp.update(app, |panel, cx| {
                        panel.materials.select_gallery_group(group_id);
                        reload_gallery(&mut panel.materials, |p| &mut p.materials, cx);
                        cx.notify();
                    });
                }),
                on_toggle_new_group: Rc::new(move |open, window, app| {
                    let _ = p_gnew_toggle.update(app, |panel, cx| {
                        panel.materials.creating_gallery_group = open;
                        if open {
                            let input = panel
                                .materials
                                .new_group_input
                                .get_or_insert_with(|| {
                                    cx.new(|cx| {
                                        InputState::new(window, cx).placeholder("输入分组名称")
                                    })
                                })
                                .clone();
                            input.update(cx, |s, cx| s.set_value("", window, cx));
                            input.focus_handle(cx).focus(window, cx);
                        }
                        cx.notify();
                    });
                }),
                on_confirm_new_group: Rc::new(move |_window, app| {
                    let _ = p_gnew_ok.update(app, |panel, cx| {
                        let name = panel
                            .materials
                            .new_group_input
                            .as_ref()
                            .map(|input| input.read(cx).value().to_string())
                            .unwrap_or_default();
                        if let Some(service) = panel.materials.gallery_service.clone() {
                            match service.create_group(&name) {
                                Ok(group) => {
                                    panel.materials.select_gallery_group(group.id.clone());
                                    panel.materials.gallery_groups.push(group);
                                    panel.materials.creating_gallery_group = false;
                                    reload_gallery(&mut panel.materials, |p| &mut p.materials, cx);
                                }
                                Err(err) => {
                                    panel.materials.gallery_error = Some(err);
                                }
                            }
                        }
                        cx.notify();
                    });
                }),
                on_import_gallery_image: Rc::new(move |_window, app| {
                    let _ = p_gimport.update(app, |panel, cx| {
                        // Import the most recent clipboard image item into the active group
                        // as a zero-dialog fast path when available.
                        let latest_image = panel
                            .entries
                            .borrow()
                            .iter()
                            .find(|e| e.kind == ClipboardKind::Image && !e.image_path.is_empty())
                            .map(|e| e.image_path.clone());
                        if let Some(path) = latest_image {
                            panel.save_clipboard_image_to_gallery(&path, cx);
                        } else {
                            panel.materials.gallery_error =
                                Some("请先复制一张图片，或在历史图片右键选择「保存到图库」".into());
                            cx.notify();
                        }
                    });
                }),
                on_pick_gallery_image: Rc::new(move |group_id, file_name, path, window, app| {
                    let win = window.window_handle();
                    let _ = p_gpick.update(app, |panel, cx| {
                        let target = panel.target.clone();
                        if target.window_handle == 0 {
                            panel.set_operation_status(
                                PanelStatus::Error("原目标窗口已经不可用".into()),
                                cx,
                            );
                            cx.notify();
                            return;
                        }
                        if let Some(service) = panel.materials.gallery_service.as_ref() {
                            service.record_usage(&group_id, &file_name);
                        }
                        if panel.fixed_display {
                            reload_gallery(&mut panel.materials, |p| &mut p.materials, cx);
                            cx.notify();
                        }
                        let command_id = uuid::Uuid::new_v4();
                        let fixed = panel.fixed_display;
                        let panel_weak = cx.entity().downgrade();
                        schedule_entity_update(
                            panel.application.clone(),
                            move |owner, cx| {
                                let dispatched =
                                    owner.paste_material_image(path, target, command_id, cx);
                                cx.defer(move |cx| {
                                    let _ = win.update(cx, |_, window, cx| {
                                        let _ = panel_weak.update(cx, |panel, cx| {
                                            if dispatched {
                                                if !fixed && !panel.fixed_display {
                                                    panel.close_with_reason(
                                                        window,
                                                        cx,
                                                        PopupCloseReason::PasteSuccess {
                                                            command_id,
                                                        },
                                                    );
                                                }
                                            } else {
                                                panel.set_operation_status(
                                                    PanelStatus::Error("粘贴图库图片失败".into()),
                                                    cx,
                                                );
                                                cx.notify();
                                            }
                                        });
                                    });
                                });
                            },
                            cx,
                        );
                    });
                }),
                on_delete_gallery_image: Rc::new(move |path, app| {
                    let _ = p_gdel.update(app, |panel, cx| {
                        if let (Some(service), Some(group)) = (
                            panel.materials.gallery_service.clone(),
                            panel.materials.active_gallery_group().cloned(),
                        ) {
                            if let Err(err) = service.delete_image(&group, &path) {
                                panel.materials.gallery_error = Some(err);
                            } else {
                                reload_gallery(&mut panel.materials, |p| &mut p.materials, cx);
                            }
                            cx.notify();
                        }
                    });
                }),
            },
        );

        ensure_catalog_loaded(&mut self.materials, |p| &mut p.materials, cx);
        if self.materials.sub_tab == MaterialsSubTab::Gallery {
            schedule_gallery_thumbnails(
                &mut self.materials,
                visible_gallery_paths,
                window.scale_factor(),
                self.history_worker.clone(),
                |p| &mut p.materials,
                cx,
            );
        }
        if self.materials.sub_tab == MaterialsSubTab::Emoji && !visible_emoji_indices.is_empty() {
            ensure_twemoji_loaded(&mut self.materials, |p| &mut p.materials, cx);
            schedule_twemoji_rasterize(
                &mut self.materials,
                visible_emoji_indices,
                window.scale_factor(),
                |p| &mut p.materials,
                cx,
            );
        }

        element
    }
}
