//! Local page changes share the drawer's existing selection and native gesture owners.
use super::*;
use gpui_kit::{AnimationExt as _, AnyElement, Div, SharedString, Stateful};
use paging::{GAP, PAGE_DURATION_MS};
use std::time::Duration;

pub(super) struct PageTransition {
    entries: Vec<Entry>,
    start: usize,
    direction: f32,
}

impl DrawerView {
    pub(super) fn cancel_page_transition(&mut self) {
        self.page_epoch = self.page_epoch.wrapping_add(1);
        self.page_timer = None;
        self.page_transition = None;
    }

    pub(super) fn reconcile_pages(
        &mut self,
        basket: &nxtools_core::DesktopBasket,
        snapshot: Option<(u64, usize, bool, Option<EntryCategory>, u64)>,
        count: usize,
        cx: &App,
    ) {
        if self.page_settings.as_ref() != Some(basket) || self.page_snapshot != snapshot {
            self.cancel_page_transition();
            self.press = None;
            self.requested_icons.clear();
            self.page_settings = Some(basket.clone());
            self.page_snapshot = snapshot;
            self.page_layout = PageLayout::from_layout(
                basket.layout,
                self.page_budget.width.into(),
                self.page_budget.height.into(),
            );
            self.page = self.page_layout.clamp(self.page, count);
        }
        if (!self.expanded || !crate::ui::motion::motion_allowed(cx))
            && self.page_transition.is_some()
        {
            self.cancel_page_transition();
        }
    }

    pub(super) fn set_page_budget(&mut self, budget: Size<Pixels>, cx: &mut Context<Self>) {
        if !self.expanded || self.page_budget == budget {
            return;
        }
        let Some(basket) = self.page_settings.as_ref() else {
            return;
        };
        let layout =
            PageLayout::from_layout(basket.layout, budget.width.into(), budget.height.into());
        let first = self.page * self.page_layout.capacity();
        self.page_budget = budget;
        self.page_layout = layout;
        self.page = layout.clamp(
            layout.page_for(first),
            self.page_snapshot.map_or(0, |s| s.1),
        );
        self.cancel_page_transition();
        self.press = None;
        self.requested_icons.clear();
        cx.notify();
    }

    pub(super) fn change_page(&mut self, requested: usize, cx: &mut Context<Self>) {
        if !self.expanded {
            return;
        }
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let app = owner.read(cx);
        if !app
            .settings()
            .baskets
            .iter()
            .any(|basket| basket.id == self.basket)
        {
            self.cancel_page_transition();
            return;
        }
        let Some(snapshot) = app.snapshots().get(&self.basket) else {
            return;
        };
        let filtered = self.filtered_entries_from(&snapshot.entries);
        let count = filtered.len();
        let page = self.page_layout.clamp(requested, count);
        if page == self.page {
            return;
        }
        let old_page = self.page;
        let old_range = self.page_layout.range(old_page, count);
        self.cancel_page_transition();
        self.page = page;
        self.press = None;
        self.toggle_on_click = false;
        self.suppress_click = true;
        if crate::ui::motion::motion_allowed(cx) {
            self.page_transition = Some(PageTransition {
                entries: filtered[old_range.clone()].to_vec(),
                start: old_range.start,
                direction: if page > old_page { 1. } else { -1. },
            });
            let epoch = self.page_epoch;
            self.page_timer = Some(cx.spawn(async move |view, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(PAGE_DURATION_MS))
                    .await;
                let _ = view.update(cx, |view, cx| {
                    if view.page_epoch == epoch {
                        view.page_transition = None;
                        view.page_timer = None;
                        cx.notify();
                    }
                });
            }));
        }
        tracing::debug!(event = "desktop_management.page.changed", correlation_id = %Uuid::new_v4(),
            basket_id = %self.basket, page = page + 1, total = self.page_layout.pages(count),
            outcome = "applied", "desktop basket page changed");
        cx.notify();
    }

    pub(super) fn wheel_page(
        &mut self,
        event: &ScrollEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.expanded
            || self.settings_open
            || event.modifiers.control
            || event.modifiers.alt
            || event.modifiers.platform
        {
            return;
        }
        let delta = event.delta.pixel_delta(px(48.));
        let delta = if delta.x.abs() > delta.y.abs() {
            delta.x
        } else {
            delta.y
        };
        if delta == px(0.) {
            return;
        }
        cx.stop_propagation();
        // One page per wheel/touch momentum burst; the next event checks the quiet gap.
        let now = std::time::Instant::now();
        let previous = self.last_wheel.replace(now);
        if previous.is_some_and(|previous| {
            now.duration_since(previous) < Duration::from_millis(PAGE_DURATION_MS)
        }) {
            return;
        }
        let page = if delta < px(0.) {
            self.page + 1
        } else {
            self.page.saturating_sub(1)
        };
        self.change_page(page, cx);
    }

    fn page_layer(
        &self,
        entries: Vec<Entry>,
        start: usize,
        passive: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let columns = self.page_layout.columns.max(1);
        let grid_width =
            columns as f32 * self.page_layout.cell_width + columns.saturating_sub(1) as f32 * GAP;
        let mut rows = Vec::new();
        let mut iter = entries.into_iter().enumerate();
        loop {
            let mut row_items = Vec::with_capacity(columns);
            for _ in 0..columns {
                if let Some((index, entry)) = iter.next() {
                    row_items.push(self.render_item(entry, start + index, passive, cx));
                } else {
                    break;
                }
            }
            if row_items.is_empty() {
                break;
            }
            rows.push(
                div()
                    .w(px(grid_width))
                    .flex()
                    .items_center()
                    .gap(px(GAP))
                    .flex_shrink_0()
                    .children(row_items),
            );
        }
        div()
            .id(if passive {
                "desktop-drawer-old-page"
            } else {
                "desktop-drawer-current-page"
            })
            .debug_selector(move || {
                if passive {
                    "desktop-drawer-old-page".into()
                } else {
                    "desktop-drawer-current-page".into()
                }
            })
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(GAP))
            .when(passive, |layer| {
                layer
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_drop(|_: &ExternalPaths, _, cx| cx.stop_propagation())
            })
            .children(rows)
    }

    pub(super) fn render_pages(
        &self,
        entries: Vec<Entry>,
        start: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = self.page_layer(entries, start, false, cx);
        let Some(transition) = self.page_transition.as_ref() else {
            return current.into_any_element();
        };
        let old = self.page_layer(transition.entries.clone(), transition.start, true, cx);
        let distance = f32::from(self.page_budget.width) * transition.direction;
        let epoch = self.page_epoch;
        div()
            .size_full()
            .child(
                old.with_animation(
                    SharedString::from(format!("desktop-page-out-{epoch}")),
                    gpui_kit::Animation::new(Duration::from_millis(PAGE_DURATION_MS))
                        .with_easing(gpui_kit::ease_out_quint()),
                    move |page, delta| page.left(px(-distance * delta)),
                ),
            )
            .child(
                current.with_animation(
                    SharedString::from(format!("desktop-page-in-{epoch}")),
                    gpui_kit::Animation::new(Duration::from_millis(PAGE_DURATION_MS))
                        .with_easing(gpui_kit::ease_out_quint()),
                    move |page, delta| page.left(px(distance * (1. - delta))),
                ),
            )
            .into_any_element()
    }
}
