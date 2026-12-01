//! Retained drawer content; the application owns native presentation and gestures.
use std::{collections::HashSet, path::PathBuf};

mod pages;
mod paging;
mod settings_panel;
use pages::PageTransition;
use paging::PageLayout;

use crate::icons::MaterialIcon;
use gpui_kit::base::{ElementExt as _, StyledExt as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, Size as ControlSize,
    alert::Alert,
    button::{Button, ButtonVariants as _, Toggle, ToggleGroup, ToggleVariants as _},
    empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle},
    label::Label,
    list::ListItem,
    pagination::Pagination,
};
use gpui_kit::{
    App, Context, CursorStyle, DragMoveEvent, ExternalPaths, FocusHandle, IntoElement,
    KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Render,
    ScrollEvent, Size, Subscription, Task, WeakEntity, Window, div, point, prelude::*, px, size,
};
use nxtools_core::DesktopEdge;
use nxtools_protocol::ShellOpenAction;
use nxtools_protocol::desktop_management::tab_move::{
    RESIZE_EDGE_BOTTOM, RESIZE_EDGE_LEFT, RESIZE_EDGE_RIGHT, RESIZE_EDGE_TOP,
};
use uuid::Uuid;

use super::{
    application::{
        DRAWER_ENTER_DURATION_MS, DRAWER_EXIT_DURATION_MS, DesktopManagementApplication, Edit,
    },
    storage::{Entry, EntryCategory},
};

#[derive(Clone)]
enum PressTarget {
    Tab,
    Item(PathBuf),
}

struct Press {
    origin: Point<Pixels>,
    target: PressTarget,
}

pub(crate) struct DrawerView {
    owner: WeakEntity<DesktopManagementApplication>,
    basket: Uuid,
    focus: FocusHandle,
    expanded: bool,
    tab_origin: Point<Pixels>,
    tab_size: Size<Pixels>,
    selected: HashSet<PathBuf>,
    anchor: Option<PathBuf>,
    cursor: Option<PathBuf>,
    page: usize,
    page_layout: PageLayout,
    page_budget: Size<Pixels>,
    page_settings: Option<nxtools_core::DesktopBasket>,
    page_snapshot: Option<(u64, usize, bool, Option<EntryCategory>)>,
    page_transition: Option<PageTransition>,
    page_timer: Option<Task<()>>,
    page_epoch: u64,
    last_wheel: Option<std::time::Instant>,
    page_presentation: Option<(Uuid, bool, bool)>,
    active_category: Option<EntryCategory>,
    requested_icons: Vec<PathBuf>,
    icons_snapshot_gen: Option<u64>,
    icons_page: usize,
    icons_completed: u64,
    press: Option<Press>,
    suppress_click: bool,
    toggle_on_click: bool,
    inside: bool,
    drag_over: bool,
    offer_exited: bool,
    settings_open: bool,
    error: Option<String>,
    _subscription: Option<Subscription>,
}

impl DrawerView {
    pub(crate) fn new(
        owner: WeakEntity<DesktopManagementApplication>,
        basket: Uuid,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = cx.weak_entity();
        let subscription = owner.upgrade().map(|owner| {
            cx.observe(&owner, move |_, _, cx| {
                let view = view.clone();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.reconcile(cx);
                        cx.notify();
                    });
                });
            })
        });
        Self {
            owner,
            basket,
            focus: cx.focus_handle(),
            expanded: false,
            tab_origin: point(px(0.0), px(0.0)),
            tab_size: size(px(160.0), px(32.0)),
            selected: HashSet::new(),
            anchor: None,
            cursor: None,
            page: 0,
            page_layout: PageLayout::default(),
            page_budget: size(px(344.), px(180.)),
            page_settings: None,
            page_snapshot: None,
            page_transition: None,
            page_timer: None,
            page_epoch: 0,
            page_presentation: None,
            active_category: None,
            last_wheel: None,
            requested_icons: Vec::new(),
            icons_snapshot_gen: None,
            icons_page: 0,
            icons_completed: 0,
            press: None,
            suppress_click: false,
            toggle_on_click: false,
            inside: false,
            drag_over: false,
            offer_exited: false,
            settings_open: false,
            error: None,
            _subscription: subscription,
        }
    }

    /// Coordinates are local DIPs in the parent's already-applied client rectangle.
    pub(crate) fn set_presentation(
        &mut self,
        expanded: bool,
        tab_origin: Point<Pixels>,
        tab_size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.expanded == expanded && self.tab_origin == tab_origin && self.tab_size == tab_size {
            return;
        }
        self.cancel_page_transition();
        self.last_wheel = None;
        self.expanded = expanded;
        self.tab_origin = tab_origin;
        self.tab_size = tab_size;
        if !expanded {
            self.press = None;
            self.settings_open = false;
        }
        cx.notify();
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn defer_owner(
        &self,
        cx: &mut Context<Self>,
        action: impl FnOnce(
            &mut DesktopManagementApplication,
            &mut Context<DesktopManagementApplication>,
        ) + 'static,
    ) {
        let owner = self.owner.clone();
        cx.defer(move |cx| {
            let _ = owner.update(cx, action);
        });
    }

    fn reconcile(&mut self, cx: &App) {
        let Some(owner) = self.owner.upgrade() else {
            self.requested_icons.clear();
            self.cancel_page_transition();
            self.press = None;
            return;
        };
        let app = owner.read(cx);
        let presentation = app.drawer_content_motion(self.basket);
        if self.page_presentation != presentation
            || (!app.settings().enabled && self.page_transition.is_some())
        {
            self.cancel_page_transition();
            self.page_presentation = presentation;
        }
        let Some(basket) = app
            .settings()
            .baskets
            .iter()
            .find(|basket| basket.id == self.basket)
        else {
            self.requested_icons.clear();
            self.cancel_page_transition();
            self.press = None;
            return;
        };
        let snapshot = app.snapshots().get(&self.basket);
        let all_entries = snapshot.map_or(&[][..], |snapshot| snapshot.entries.as_slice());
        self.sync_active_category(all_entries);
        let filtered_count = self.filtered_entry_count(all_entries);
        self.reconcile_pages(
            basket,
            snapshot.map(|snapshot| {
                (
                    snapshot.generation,
                    filtered_count,
                    snapshot.loading,
                    self.active_category,
                )
            }),
            filtered_count,
            cx,
        );
        // Only retry icon extraction when the visible snapshot/page changed or an extractor
        // slot freed up while visible entries are still waiting for icons.
        let snapshot_gen = snapshot.map(|snapshot| snapshot.generation);
        let completed = app.drawer_icon_completed_count();
        if snapshot_gen != self.icons_snapshot_gen
            || self.page != self.icons_page
            || (completed != self.icons_completed
                && self
                    .requested_icons
                    .iter()
                    .any(|path| app.drawer_icon_missing(path)))
        {
            self.requested_icons.clear();
            self.icons_snapshot_gen = snapshot_gen;
            self.icons_page = self.page;
            self.icons_completed = completed;
        }
        if let Some(snapshot) = app.snapshots().get(&self.basket)
            && !snapshot.loading
        {
            self.selected
                .retain(|path| snapshot.entries.iter().any(|entry| entry.path == *path));
            if self
                .anchor
                .as_ref()
                .is_some_and(|path| !snapshot.entries.iter().any(|entry| entry.path == *path))
            {
                self.anchor = None;
            }
            if self
                .cursor
                .as_ref()
                .is_some_and(|path| !snapshot.entries.iter().any(|entry| entry.path == *path))
            {
                self.cursor = None;
            }
            if self.press.as_ref().is_some_and(|press| {
                matches!(&press.target, PressTarget::Item(path) if !snapshot.entries.iter().any(|entry| entry.path == *path))
            }) {
                self.press = None;
            }
        }
    }

    fn present_categories(entries: &[Entry]) -> Vec<EntryCategory> {
        EntryCategory::ALL
            .into_iter()
            .filter(|category| entries.iter().any(|entry| entry.category() == *category))
            .collect()
    }

    fn sync_active_category(&mut self, entries: &[Entry]) {
        let present = Self::present_categories(entries);
        if present.len() < 2
            || self
                .active_category
                .is_some_and(|category| !present.contains(&category))
        {
            self.active_category = None;
        }
    }

    fn filtered_entry_count(&self, entries: &[Entry]) -> usize {
        match self.active_category {
            Some(category) => entries
                .iter()
                .filter(|entry| entry.category() == category)
                .count(),
            None => entries.len(),
        }
    }

    pub(super) fn filtered_entries_from(&self, entries: &[Entry]) -> Vec<Entry> {
        match self.active_category {
            Some(category) => entries
                .iter()
                .filter(|entry| entry.category() == category)
                .cloned()
                .collect(),
            None => entries.to_vec(),
        }
    }

    fn set_active_category(&mut self, next: Option<EntryCategory>, cx: &mut Context<Self>) {
        if self.active_category == next {
            return;
        }
        self.active_category = next;
        self.page = 0;
        self.cancel_page_transition();
        self.press = None;
        self.toggle_on_click = false;
        self.requested_icons.clear();
        tracing::info!(
            event = "desktop_management.category_filter.changed",
            correlation_id = %Uuid::new_v4(),
            basket_id = %self.basket,
            category = next.map_or("all", EntryCategory::id),
            "desktop basket category filter changed"
        );
        cx.notify();
    }

    fn entries(&self, cx: &App) -> Vec<Entry> {
        self.owner
            .upgrade()
            .and_then(|owner| {
                owner
                    .read(cx)
                    .snapshots()
                    .get(&self.basket)
                    .map(|s| self.filtered_entries_from(&s.entries))
            })
            .unwrap_or_default()
    }

    fn select(&mut self, path: &PathBuf, modifiers: Modifiers, preserve_group: bool, cx: &App) {
        self.cursor = Some(path.clone());
        if modifiers.shift {
            let entries = self.entries(cx);
            let start = self
                .anchor
                .as_ref()
                .and_then(|anchor| entries.iter().position(|entry| entry.path == *anchor));
            let end = entries.iter().position(|entry| entry.path == *path);
            if !modifiers.control {
                self.selected.clear();
            }
            if let (Some(start), Some(end)) = (start, end) {
                self.selected.extend(
                    entries[start.min(end)..=start.max(end)]
                        .iter()
                        .map(|entry| entry.path.clone()),
                );
            } else {
                self.selected.insert(path.clone());
                self.anchor = Some(path.clone());
            }
        } else if modifiers.control {
            if !self.selected.remove(path) {
                self.selected.insert(path.clone());
            }
            self.anchor = Some(path.clone());
        } else {
            if !preserve_group || !self.selected.contains(path) {
                self.selected.clear();
                self.selected.insert(path.clone());
            }
            self.anchor = Some(path.clone());
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if key == "escape" && self.focus.contains_focused(window, cx) {
            self.press = None;
            if self.settings_open {
                self.settings_open = false;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            let basket = self.basket;
            self.defer_owner(cx, move |app, cx| {
                app.set_drawer_expanded(basket, false, true, cx)
            });
            cx.stop_propagation();
            return;
        }
        // Descendant official Buttons retain their own Enter/arrow/Tab dispatch.
        if !self.expanded || self.settings_open || !self.focus.is_focused(window) {
            return;
        }
        let modifiers = event.keystroke.modifiers;
        if modifiers.alt || modifiers.platform {
            return;
        }
        let entries = self.entries(cx);
        if entries.is_empty() {
            return;
        }
        let current = self
            .cursor
            .as_ref()
            .and_then(|path| entries.iter().position(|entry| entry.path == *path));
        if key == "a" && modifiers.control && !modifiers.shift {
            self.selected = entries.iter().map(|entry| entry.path.clone()).collect();
            if self.cursor.is_none() {
                self.cursor = Some(entries[0].path.clone());
                self.anchor = self.cursor.clone();
            }
        } else if key == "enter" && !modifiers.control && !modifiers.shift {
            let path = current
                .map(|index| entries[index].path.clone())
                .or_else(|| {
                    entries
                        .iter()
                        .find(|entry| self.selected.contains(&entry.path))
                        .map(|entry| entry.path.clone())
                });
            let Some(path) = path else { return };
            let basket = self.basket;
            self.defer_owner(cx, move |app, cx| {
                app.open_from_drawer(basket, path, ShellOpenAction::Open, cx)
            });
        } else {
            let columns = self.page_layout.columns;
            let last = entries.len() - 1;
            let index = match key {
                "home" => 0,
                "end" => last,
                "left" => current.map_or(0, |index| index.saturating_sub(1)),
                "right" => current.map_or(0, |index| (index + 1).min(last)),
                "up" => current.map_or(0, |index| index.saturating_sub(columns)),
                "pageup" | "pagedown" => {
                    let page = if key == "pageup" {
                        self.page.saturating_sub(1)
                    } else {
                        self.page + 1
                    };
                    self.change_page(page, cx);
                    cx.stop_propagation();
                    return;
                }
                "down" => current.map_or(0, |index| (index + columns).min(last)),
                _ => return,
            };
            let path = &entries[index].path;
            if modifiers.control && !modifiers.shift {
                self.cursor = Some(path.clone());
            } else {
                self.select(path, modifiers, false, cx);
            }
            self.change_page(self.page_layout.page_for(index), cx);
        }
        self.press = None;
        self.toggle_on_click = false;
        cx.stop_propagation();
        cx.notify();
    }

    fn item_down(
        &mut self,
        path: PathBuf,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        self.toggle_on_click =
            event.modifiers.control && !event.modifiers.shift && self.selected.contains(&path);
        if self.toggle_on_click {
            self.cursor = Some(path.clone());
            self.anchor = Some(path.clone());
        } else {
            self.select(&path, event.modifiers, true, cx);
        }
        self.press = Some(Press {
            origin: event.position,
            target: PressTarget::Item(path),
        });
        self.suppress_click = false;
        self.error = None;
        cx.stop_propagation();
        cx.notify();
    }

    fn pointer_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.offer_exited {
            self.offer_exited = false;
            let inside = gpui_kit::Bounds::new(point(px(0.), px(0.)), window.viewport_size())
                .contains(&event.position);
            self.set_hover(inside, cx.has_active_drag(), cx);
        }
        if !cx.has_active_drag() && self.drag_over {
            self.set_hover(self.inside, false, cx);
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.press = None;
            return;
        }
        let Some(press) = &self.press else {
            return;
        };
        if (event.position - press.origin).magnitude() < 5.0 {
            return;
        }
        let target = press.target.clone();
        self.press = None;
        self.suppress_click = true;
        let Some(source_hwnd) = source_window_handle(window, cx) else {
            return;
        };
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        // Immutable preparation and direct enqueue remain in the held-pointer turn.
        // Adoption is deferred because the application can update this same view.
        match target {
            PressTarget::Item(path) => {
                let paths: Vec<_> = self
                    .entries(cx)
                    .into_iter()
                    .filter(|entry| self.selected.contains(&entry.path))
                    .map(|entry| entry.path)
                    .collect();
                if !paths.contains(&path) {
                    return;
                }
                let app = owner.read(cx);
                let Some(prepared) = app.prepare_item_drag(self.basket, paths, source_hwnd) else {
                    return;
                };
                let platform = app.platform.clone();
                if platform
                    .send_command_with_id_correlated(
                        prepared.command.clone(),
                        prepared.token,
                        prepared.token,
                    )
                    .is_ok()
                {
                    self.defer_owner(cx, move |app, cx| app.adopt_item_drag(prepared, cx));
                } else {
                    tracing::warn!(event="desktop_management.drag.failed",correlation_id=%prepared.token,stage="enqueue","desktop item drag was not admitted");
                    let message = "拖出未启动，Windows 平台未连接或繁忙。";
                    self.error = Some(message.into());
                    self.defer_owner(cx, move |app, cx| app.fail(message, cx));
                }
            }
            PressTarget::Tab => {
                let app = owner.read(cx);
                let Some(prepared) = app.prepare_tab_drag(self.basket, source_hwnd) else {
                    return;
                };
                let platform = app.platform.clone();
                if platform
                    .send_command_with_id_correlated(
                        prepared.command.clone(),
                        prepared.token,
                        prepared.token,
                    )
                    .is_ok()
                {
                    self.defer_owner(cx, move |app, cx| app.adopt_tab_drag(prepared, cx));
                } else {
                    tracing::warn!(event="desktop_management.placement.failed",correlation_id=%prepared.token,stage="enqueue","desktop tab drag was not admitted");
                    let message = "标签移动未启动，Windows 平台未连接或繁忙。";
                    self.error = Some(message.into());
                    self.defer_owner(cx, move |app, cx| app.fail(message, cx));
                }
            }
        }
        cx.notify();
    }

    fn start_resize(&mut self, edges: u8, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.press = None;
        self.suppress_click = true;
        self.error = None;
        let Some(source_hwnd) = source_window_handle(window, cx) else {
            return;
        };
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let app = owner.read(cx);
        let Some(prepared) = app.prepare_drawer_resize(self.basket, edges, source_hwnd) else {
            return;
        };
        let platform = app.platform.clone();
        if platform
            .send_command_with_id_correlated(
                prepared.command.clone(),
                prepared.token,
                prepared.token,
            )
            .is_ok()
        {
            self.defer_owner(cx, move |app, cx| app.adopt_tab_drag(prepared, cx));
        } else {
            tracing::warn!(event="desktop_management.placement.failed",correlation_id=%prepared.token,stage="resize_enqueue","desktop drawer resize was not admitted");
            let message = "调整大小未启动，Windows 平台未连接或繁忙。";
            self.error = Some(message.into());
            self.defer_owner(cx, move |app, cx| app.fail(message, cx));
        }
        cx.notify();
    }

    fn render_resize_handles(
        &self,
        edge: DesktopEdge,
        cx: &mut Context<Self>,
    ) -> Vec<gpui_kit::AnyElement> {
        let mut handles = Vec::new();
        let make_strip = |id: &'static str,
                          edges: u8,
                          cursor: CursorStyle,
                          cx: &mut Context<Self>| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .absolute()
                .cursor(cursor)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, _, window, cx| view.start_resize(edges, window, cx)),
                )
        };
        // Interior edges (keep docked screen edge flush)
        if edge != DesktopEdge::Left {
            handles.push(
                make_strip(
                    "desktop-drawer-resize-left",
                    RESIZE_EDGE_LEFT,
                    CursorStyle::ResizeLeftRight,
                    cx,
                )
                .left_0()
                .top(px(12.0))
                .bottom(px(12.0))
                .w(px(6.0))
                .into_any_element(),
            );
        }
        if edge != DesktopEdge::Right {
            handles.push(
                make_strip(
                    "desktop-drawer-resize-right",
                    RESIZE_EDGE_RIGHT,
                    CursorStyle::ResizeLeftRight,
                    cx,
                )
                .right_0()
                .top(px(12.0))
                .bottom(px(12.0))
                .w(px(6.0))
                .into_any_element(),
            );
        }
        if edge != DesktopEdge::Top {
            handles.push(
                make_strip(
                    "desktop-drawer-resize-top",
                    RESIZE_EDGE_TOP,
                    CursorStyle::ResizeUpDown,
                    cx,
                )
                .top_0()
                .left(px(12.0))
                .right(px(12.0))
                .h(px(5.0))
                .into_any_element(),
            );
        }
        if edge != DesktopEdge::Bottom {
            handles.push(
                make_strip(
                    "desktop-drawer-resize-bottom",
                    RESIZE_EDGE_BOTTOM,
                    CursorStyle::ResizeUpDown,
                    cx,
                )
                .bottom_0()
                .left(px(12.0))
                .right(px(12.0))
                .h(px(6.0))
                .into_any_element(),
            );
        }
        // Interior corners
        let corner_hint = cx.theme().muted_foreground.opacity(0.45);
        if edge != DesktopEdge::Left && edge != DesktopEdge::Top {
            handles.push(
                make_strip(
                    "desktop-drawer-resize-top-left",
                    RESIZE_EDGE_LEFT | RESIZE_EDGE_TOP,
                    CursorStyle::ResizeUpLeftDownRight,
                    cx,
                )
                .top_0()
                .left_0()
                .size(px(12.0))
                .when(edge == DesktopEdge::Bottom, |corner| {
                    corner.child(
                        div()
                            .absolute()
                            .top(px(3.0))
                            .left(px(3.0))
                            .size(px(5.0))
                            .border_t_2()
                            .border_l_2()
                            .border_color(corner_hint),
                    )
                })
                .into_any_element(),
            );
        }
        if edge != DesktopEdge::Right && edge != DesktopEdge::Top {
            handles.push(
                make_strip(
                    "desktop-drawer-resize-top-right",
                    RESIZE_EDGE_RIGHT | RESIZE_EDGE_TOP,
                    CursorStyle::ResizeUpRightDownLeft,
                    cx,
                )
                .top_0()
                .right_0()
                .size(px(12.0))
                .into_any_element(),
            );
        }
        if edge != DesktopEdge::Left && edge != DesktopEdge::Bottom {
            handles.push(
                make_strip(
                    "desktop-drawer-resize-bottom-left",
                    RESIZE_EDGE_LEFT | RESIZE_EDGE_BOTTOM,
                    CursorStyle::ResizeUpRightDownLeft,
                    cx,
                )
                .bottom_0()
                .left_0()
                .size(px(12.0))
                .when(edge == DesktopEdge::Right, |corner| {
                    corner.child(
                        div()
                            .absolute()
                            .bottom(px(3.0))
                            .left(px(3.0))
                            .size(px(5.0))
                            .border_b_2()
                            .border_l_2()
                            .border_color(corner_hint),
                    )
                })
                .into_any_element(),
            );
        }
        if edge != DesktopEdge::Right && edge != DesktopEdge::Bottom {
            handles.push(
                make_strip(
                    "desktop-drawer-resize-bottom-right",
                    RESIZE_EDGE_RIGHT | RESIZE_EDGE_BOTTOM,
                    CursorStyle::ResizeUpLeftDownRight,
                    cx,
                )
                .bottom_0()
                .right_0()
                .size(px(12.0))
                .when(
                    matches!(edge, DesktopEdge::Left | DesktopEdge::Top),
                    |corner| {
                        corner.child(
                            div()
                                .absolute()
                                .bottom(px(3.0))
                                .right(px(3.0))
                                .size(px(5.0))
                                .border_b_2()
                                .border_r_2()
                                .border_color(corner_hint),
                        )
                    },
                )
                .into_any_element(),
            );
        }
        handles
    }

    fn set_hover(&mut self, inside: bool, drag_over: bool, cx: &mut Context<Self>) {
        if self.inside == inside && self.drag_over == drag_over {
            return;
        }
        self.inside = inside;
        self.drag_over = drag_over;
        let basket = self.basket;
        self.defer_owner(cx, move |app, cx| {
            app.drawer_hover(basket, inside, drag_over, cx)
        });
        cx.notify();
    }

    fn external_move(
        &mut self,
        event: &DragMoveEvent<ExternalPaths>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.offer_exited = false;
        let inside = event.bounds.contains(&event.event.position);
        self.set_hover(inside, inside, cx);
    }

    fn drop_paths(
        &mut self,
        offer: &ExternalPaths,
        before: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        self.press = None;
        self.suppress_click = true;
        self.set_hover(self.inside, false, cx);
        let paths = offer.paths().to_vec();
        let token = self
            .owner
            .upgrade()
            .and_then(|owner| owner.read(cx).drag_token(&paths));
        let Some(source_hwnd) = source_window_handle(window, cx) else {
            return;
        };
        let basket = self.basket;
        self.defer_owner(cx, move |app, cx| {
            app.drop_paths(basket, paths, before, token, source_hwnd, cx)
        });
    }

    fn render_item(
        &self,
        entry: Entry,
        index: usize,
        passive: bool,
        cx: &mut Context<Self>,
    ) -> ListItem {
        let path = entry.path.clone();
        let click_path = path.clone();
        let before = entry.name.clone();
        let shell_icon = self
            .owner
            .upgrade()
            .and_then(|owner| owner.read(cx).drawer_icon(&path).cloned());
        ListItem::new(("desktop-drawer-item", index))
            .debug_selector(move || {
                if passive {
                    format!("desktop-drawer-old-item-{index}")
                } else {
                    format!("desktop-drawer-item-{index}")
                }
            })
            .accessibility_label(entry.name.clone())
            .selected(self.selected.contains(&path))
            .disabled(passive)
            .w(px(self.page_layout.cell_width))
            .h(px(self.page_layout.cell_height))
            .min_w_0()
            .overflow_hidden()
            .flex_shrink_0()
            .rounded(cx.theme().radius_tokens().md)
            .px_1()
            .py_1()
            .flex()
            .items_center()
            .justify_center()
            .when(!passive, |cell| {
                cell.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, event, window, cx| {
                        view.item_down(path.clone(), event, window, cx)
                    }),
                )
                .on_click(
                    cx.listener(move |view, event: &gpui_kit::ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if view.suppress_click {
                            return;
                        }
                        let modifiers = event.modifiers();
                        if view.toggle_on_click {
                            view.selected.remove(&click_path);
                            view.toggle_on_click = false;
                        } else if !modifiers.control && !modifiers.shift {
                            view.select(&click_path, modifiers, false, cx);
                        }
                        if event.click_count() == 2 {
                            let path = click_path.clone();
                            let basket = view.basket;
                            view.defer_owner(cx, move |app, cx| {
                                app.open_from_drawer(basket, path, ShellOpenAction::Open, cx)
                            });
                        }
                        cx.notify();
                    }),
                )
                .on_drop(cx.listener(
                    move |view, paths: &ExternalPaths, window, cx| {
                        view.drop_paths(paths, Some(before.clone()), window, cx)
                    },
                ))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .min_w_0()
                    .w_full()
                    .child(if let Some(icon) = shell_icon {
                        gpui_kit::img(icon)
                            .size(px(self.page_layout.icon_size))
                            .into_any_element()
                    } else {
                        if entry.is_directory {
                            Icon::new(MaterialIcon::Folder)
                        } else {
                            Icon::new(IconName::File)
                        }
                        .size(px(self.page_layout.icon_size))
                        .into_any_element()
                    })
                    .child(
                        Label::new(display_entry_name(&entry))
                            .max_w_full()
                            .text_xs()
                            .text_center()
                            .truncate(),
                    ),
            )
    }
}

impl Render for DrawerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::motion::observe_motion(window, cx);
        let Some(owner) = self.owner.upgrade() else {
            self.cancel_page_transition();
            return div().into_any_element();
        };
        let app = owner.read(cx);
        let Some(basket) = app
            .settings()
            .baskets
            .iter()
            .find(|basket| basket.id == self.basket)
            .cloned()
        else {
            self.cancel_page_transition();
            return div().into_any_element();
        };
        let snapshot = app.snapshots().get(&self.basket);
        let loading = snapshot.is_none_or(|snapshot| snapshot.loading);
        let list_error = snapshot.and_then(|snapshot| snapshot.error.clone());
        let all_entries = snapshot.map_or(&[][..], |snapshot| snapshot.entries.as_slice());
        let total_count = all_entries.len();
        self.sync_active_category(all_entries);
        let present_categories = Self::present_categories(all_entries);
        let filtered_entries = self.filtered_entries_from(all_entries);
        let count = filtered_entries.len();
        let snapshot_key = snapshot.map(|snapshot| {
            (
                snapshot.generation,
                count,
                snapshot.loading,
                self.active_category,
            )
        });
        self.reconcile_pages(&basket, snapshot_key, count, cx);
        let range = self.page_layout.range(self.page, count);
        let entries = filtered_entries[range.clone()].to_vec();
        let app_error = app.error().map(str::to_owned);
        let busy = app.file_operation_busy();
        let pinned = app.drawer_pinned(self.basket);
        let content_motion = app.drawer_content_motion(self.basket);
        if self.page_presentation != content_motion {
            self.cancel_page_transition();
            self.page_presentation = content_motion;
        }
        if self.expanded && !entries.is_empty() {
            let paths: Vec<_> = entries.iter().map(|entry| entry.path.clone()).collect();
            if paths != self.requested_icons {
                self.requested_icons = paths.clone();
                let basket = self.basket;
                let weak = self.owner.clone();
                let requested_view = cx.weak_entity();
                cx.defer(move |cx| {
                    if !requested_view
                        .read_with(cx, |view, _| view.expanded && view.requested_icons == paths)
                        .unwrap_or(false)
                    {
                        return;
                    }
                    let _ = weak.update(cx, |app, cx| app.request_drawer_icons(basket, paths, cx));
                });
            }
        }
        let id = self.basket;
        let name = basket.name.clone();
        let radius = cx.theme().window_radius;
        let surface_fill = drawer_surface_fill(basket.panel_opacity, cx);
        let frame_border = if self.drag_over {
            cx.theme().accent
        } else {
            crate::theme::material::contour(cx)
        };
        let mut root = div()
            .id("desktop-drawer")
            .relative()
            .size_full()
            .overflow_hidden()
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus)
            .on_hover(cx.listener(|view, inside, _, cx| {
                if view.offer_exited && *inside {
                    return;
                }
                let drag_over = view.drag_over && cx.has_active_drag();
                if !view.expanded && !drag_over && !view.drag_over && !view.inside {
                    return;
                }
                view.set_hover(*inside, drag_over, cx);
            }))
            .on_mouse_move(cx.listener(Self::pointer_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, _, _, _| view.press = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _, _, _| view.press = None),
            )
            .on_drag_move(cx.listener(Self::external_move))
            .on_file_drop_exit(cx.listener(|view, _, _, cx| {
                view.offer_exited = true;
                view.press = None;
                view.set_hover(false, false, cx);
            }))
            .on_drop(cx.listener(|view, paths: &ExternalPaths, window, cx| {
                view.drop_paths(paths, None, window, cx)
            }))
            .on_key_down(cx.listener(Self::key_down));
        if self.expanded {
            let directory = basket.directory.clone();
            let total_pages = self.page_layout.pages(count);
            let drag_title = div()
                .id("desktop-drawer-tab-region")
                .debug_selector(|| "desktop-drawer-tab-region".into())
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .gap_2()
                .cursor_default()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, event: &MouseDownEvent, _, _| {
                        view.press = Some(Press {
                            origin: event.position,
                            target: PressTarget::Tab,
                        });
                        view.suppress_click = false;
                        view.toggle_on_click = false;
                        view.error = None;
                    }),
                )
                .child(
                    Icon::new(MaterialIcon::FolderFilled)
                        .size(px(14.0))
                        .text_color(cx.theme().muted_foreground)
                        .flex_shrink_0(),
                )
                .child(
                    Label::new(name.clone())
                        .text_sm()
                        .font_semibold()
                        .truncate(),
                )
                .when(
                    !loading && list_error.is_none() && total_count > 0,
                    |title| {
                        let count_text = if self.active_category.is_some() {
                            format!("{count}/{total_count}")
                        } else {
                            format!("{total_count}")
                        };
                        title.child(
                            Label::new(count_text)
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .flex_shrink_0(),
                        )
                    },
                );
            let header = div()
                .id("desktop-drawer-header")
                .debug_selector(|| "desktop-drawer-header".into())
                .h(px(40.0))
                .px_3()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .flex_shrink_0()
                .border_b_1()
                .border_color(cx.theme().border.opacity(0.5))
                .child(drag_title)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .flex_shrink_0()
                        .child(
                            Button::new("desktop-drawer-refresh")
                                .icon(Icon::new(IconName::RefreshCw).size(px(14.0)))
                                .tooltip("刷新")
                                .accessibility_label("刷新")
                                .ghost()
                                .with_size(ControlSize::Small)
                                .disabled(loading)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.error = None;
                                    view.defer_owner(cx, move |app, cx| app.refresh(id, cx));
                                })),
                        )
                        .child(
                            Button::new("desktop-drawer-directory")
                                .icon(Icon::new(MaterialIcon::Folder).size(px(14.0)))
                                .tooltip("打开目录")
                                .accessibility_label("打开目录")
                                .ghost()
                                .with_size(ControlSize::Small)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    let directory = directory.clone();
                                    view.defer_owner(cx, move |app, cx| {
                                        app.open_from_drawer(
                                            id,
                                            directory,
                                            ShellOpenAction::Open,
                                            cx,
                                        )
                                    });
                                })),
                        )
                        .child(
                            Toggle::new("desktop-drawer-settings")
                                .icon(Icon::new(MaterialIcon::Settings).size(px(14.0)))
                                .tooltip("收纳筐设置")
                                .ghost()
                                .with_size(ControlSize::Small)
                                .checked(self.settings_open)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.settings_open = !view.settings_open;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Toggle::new("desktop-drawer-pin")
                                .icon(Icon::new(MaterialIcon::Keep).size(px(14.0)))
                                .tooltip(if pinned {
                                    "取消固定"
                                } else {
                                    "固定收纳筐"
                                })
                                .ghost()
                                .with_size(ControlSize::Small)
                                .checked(pinned)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.defer_owner(cx, move |app, cx| {
                                        app.toggle_drawer_pin(id, cx)
                                    })
                                })),
                        )
                        .child(
                            Button::new("desktop-drawer-collapse")
                                .icon(Icon::new(collapse_icon(basket.edge)).size(px(14.0)))
                                .tooltip("收起")
                                .accessibility_label("收起")
                                .ghost()
                                .with_size(ControlSize::Small)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.defer_owner(cx, move |app, cx| {
                                        app.set_drawer_expanded(id, false, true, cx)
                                    })
                                })),
                        ),
                );
            let has_status =
                self.error.is_some() || app_error.is_some() || list_error.is_some() || loading;
            let mut body = div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap_2()
                .w_full()
                .min_w_0();
            if let Some(error) = self.error.clone().or(app_error) {
                body = body.child(
                    Alert::error("desktop-drawer-operation-error", error)
                        .with_size(ControlSize::Small),
                );
            }
            if let Some(error) = list_error.as_ref() {
                body = body.child(
                    div()
                        .id("desktop-drawer-list-error")
                        .debug_selector(|| "desktop-drawer-list-error".into())
                        .child(
                            Alert::error("desktop-drawer-read-error", error.clone())
                                .with_size(ControlSize::Small),
                        ),
                );
            }
            if loading {
                body = body.child(
                    Label::new("正在读取目录…")
                        .text_xs()
                        .text_color(cx.theme().muted_foreground),
                );
            }
            let show_empty = count == 0 && !loading && list_error.is_none();
            let viewport_child = if self.settings_open {
                self.render_settings_panel(&basket, busy, cx)
            } else if show_empty {
                div()
                    .id("desktop-drawer-empty")
                    .debug_selector(|| "desktop-drawer-empty".into())
                    .size_full()
                    .flex()
                    .child(
                        Empty::new()
                            .size_full()
                            .p_4()
                            .gap_2()
                            .border_1()
                            .border_color(if self.drag_over {
                                cx.theme().accent
                            } else {
                                cx.theme().border.opacity(0.65)
                            })
                            .header(
                                EmptyHeader::new()
                                    .media(
                                        EmptyMedia::new()
                                            .with_variant(EmptyMediaVariant::Icon)
                                            .child(Icon::new(MaterialIcon::Folder).size(px(16.0))),
                                    )
                                    .title(EmptyTitle::new().child(Label::new("收纳筐为空")))
                                    .description(
                                        EmptyDescription::new()
                                            .child("拖入文件、快捷方式或文件夹，原件将移入此目录"),
                                    ),
                            ),
                    )
                    .into_any_element()
            } else {
                self.render_pages(entries, range.start, cx)
            };
            let measure_view = cx.weak_entity();
            let measured_budget = self.page_budget;
            let measure_epoch = self.page_epoch;
            let resize_handles = self.render_resize_handles(basket.edge, cx);
            let show_categories = !self.settings_open
                && !loading
                && list_error.is_none()
                && present_categories.len() >= 2;
            let category_bar =
                show_categories.then(|| {
                    let mut options: Vec<(String, &'static str, Option<EntryCategory>)> =
                        Vec::with_capacity(present_categories.len() + 1);
                    options.push(("desktop-drawer-category-all".into(), "全部", None));
                    for category in &present_categories {
                        options.push((
                            format!("desktop-drawer-category-{}", category.id()),
                            category.label(),
                            Some(*category),
                        ));
                    }
                    let active_category = self.active_category;
                    let choice_values: Vec<Option<EntryCategory>> =
                        options.iter().map(|(_, _, value)| *value).collect();
                    div()
                        .id("desktop-drawer-category-bar")
                        .debug_selector(|| "desktop-drawer-category-bar".into())
                        .flex_shrink_0()
                        .px_3()
                        .py_1p5()
                        .border_b_1()
                        .border_color(cx.theme().border.opacity(0.35))
                        .flex()
                        .items_center()
                        .child(
                            ToggleGroup::new("desktop-drawer-category-filter")
                                .segmented()
                                .single()
                                .outline()
                                .with_size(ControlSize::XSmall)
                                .children(options.into_iter().map(|(id, label, value)| {
                                    Toggle::new(gpui_kit::SharedString::from(id))
                                        .label(label)
                                        .tooltip(label)
                                        .checked(active_category == value)
                                }))
                                .on_click(cx.listener(move |view, next: &Vec<bool>, _, cx| {
                                    if let Some(selected) = choice_values.iter().zip(next).find_map(
                                        |(&value, &checked)| {
                                            (checked && value != active_category).then_some(value)
                                        },
                                    ) {
                                        view.set_active_category(selected, cx);
                                    }
                                })),
                        )
                });
            let panel = apply_edge_frame(
                div()
                    .id("desktop-drawer-panel")
                    .debug_selector(|| "desktop-drawer-panel".into())
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .bg(surface_fill)
                    .border_color(frame_border)
                    .text_color(cx.theme().foreground)
                    .child(header)
                    .when_some(category_bar, |panel, bar| panel.child(bar))
                    .when(has_status, |panel| {
                        panel.child(
                            div()
                                .id("desktop-drawer-status")
                                .debug_selector(|| "desktop-drawer-status".into())
                                .flex_shrink_0()
                                .px_3()
                                .pt_2()
                                .max_h(window.viewport_size().height * 0.35)
                                .overflow_y_scroll()
                                .child(body),
                        )
                    })
                    .child(
                        div()
                            .id("desktop-drawer-viewport")
                            .debug_selector(|| "desktop-drawer-viewport".into())
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .mx_3()
                            .my_2()
                            .relative()
                            .overflow_hidden()
                            .on_scroll(cx.listener(Self::wheel_page))
                            .on_prepaint(move |bounds, window, cx| {
                                if bounds.size != measured_budget {
                                    let view = measure_view.clone();
                                    window.defer(cx, move |_, cx| {
                                        let _ = view.update(cx, |view, cx| {
                                            if view.page_epoch == measure_epoch {
                                                view.set_page_budget(bounds.size, cx);
                                            }
                                        });
                                    });
                                }
                            })
                            .child(viewport_child),
                    )
                    .when(!self.settings_open && total_pages > 1, |panel| {
                        panel.child(
                            div()
                                .id("desktop-drawer-footer")
                                .debug_selector(|| "desktop-drawer-footer".into())
                                .px_3()
                                .pb_2()
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .flex_shrink_0()
                                .child(
                                    Pagination::new("desktop-drawer-pages")
                                        .current_page(self.page + 1)
                                        .total_pages(total_pages)
                                        .compact()
                                        .with_size(ControlSize::Small)
                                        .on_click(cx.listener(|view, page: &usize, _, cx| {
                                            view.change_page(page.saturating_sub(1), cx);
                                        })),
                                )
                                .child(
                                    Label::new(format!("{} / {}", self.page + 1, total_pages))
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground),
                                ),
                        )
                    })
                    .children(resize_handles),
                basket.edge,
                radius,
            );
            let panel = if let Some((epoch, closing, ready)) = content_motion {
                use gpui_kit::AnimationExt as _;
                let edge = basket.edge;
                let viewport = window.viewport_size();
                let content = div().size_full().relative().child(panel);
                if crate::ui::motion::motion_allowed(cx) {
                    if !ready {
                        let (dx, dy) = drawer_slide_offset(edge, viewport, 1.0);
                        content.left(dx).top(dy).into_any_element()
                    } else {
                        content
                            .with_animation(
                                gpui_kit::SharedString::from(format!(
                                    "desktop-drawer-content-{epoch}"
                                )),
                                gpui_kit::Animation::new(std::time::Duration::from_millis(
                                    if closing {
                                        DRAWER_EXIT_DURATION_MS
                                    } else {
                                        DRAWER_ENTER_DURATION_MS
                                    },
                                ))
                                .with_easing(gpui_kit::ease_out_quint()),
                                move |content, delta| {
                                    let hidden_fraction = if closing { delta } else { 1.0 - delta };
                                    let (dx, dy) =
                                        drawer_slide_offset(edge, viewport, hidden_fraction);
                                    content.left(dx).top(dy)
                                },
                            )
                            .into_any_element()
                    }
                } else {
                    content.into_any_element()
                }
            } else {
                panel.into_any_element()
            };
            root = root.child(panel);
        } else {
            let vertical_edge = matches!(basket.edge, DesktopEdge::Left | DesktopEdge::Right);
            let indicator_color = if self.drag_over {
                cx.theme().accent
            } else {
                cx.theme().muted_foreground.opacity(0.45)
            };
            let tab_body = if vertical_edge {
                let chars = vertical_tab_chars(&name);
                let text = div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .min_w_0()
                    .children(chars.into_iter().map(|ch| {
                        div()
                            .text_xs()
                            .font_medium()
                            .line_height(px(15.0))
                            .child(ch)
                    }));
                let grip = div()
                    .w(px(3.0))
                    .h(px(20.0))
                    .rounded_full()
                    .bg(indicator_color)
                    .flex_shrink_0();
                let mut row = div()
                    .size_full()
                    .px_1()
                    .py_2()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_1();
                row = match basket.edge {
                    DesktopEdge::Left => row.child(grip).child(text),
                    DesktopEdge::Right => row.child(text).child(grip),
                    _ => row.child(text),
                };
                row
            } else {
                let text = div()
                    .min_w_0()
                    .text_xs()
                    .font_medium()
                    .truncate()
                    .child(name.clone());
                let grip = div()
                    .w(px(20.0))
                    .h(px(3.0))
                    .rounded_full()
                    .bg(indicator_color)
                    .flex_shrink_0();
                let mut col = div()
                    .size_full()
                    .px_3()
                    .py_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(2.0));
                col = match basket.edge {
                    DesktopEdge::Top => col.child(grip).child(text),
                    DesktopEdge::Bottom => col.child(text).child(grip),
                    _ => col.child(text),
                };
                col
            };
            let tab = apply_edge_frame(
                div()
                    .id("desktop-drawer-tab-region")
                    .debug_selector(|| "desktop-drawer-tab-region".into())
                    .size_full()
                    .overflow_hidden()
                    .bg(if self.drag_over {
                        cx.theme().accent.opacity(0.22)
                    } else {
                        surface_fill
                    })
                    .border_color(frame_border)
                    .child(
                        Button::new("desktop-drawer-tab")
                            .accessibility_label(name.clone())
                            .ghost()
                            .size_full()
                            .p_0()
                            .rounded(px(0.0))
                            .min_w_0()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|view, event: &MouseDownEvent, _, _| {
                                    view.press = Some(Press {
                                        origin: event.position,
                                        target: PressTarget::Tab,
                                    });
                                    view.suppress_click = false;
                                    view.toggle_on_click = false;
                                    view.error = None;
                                }),
                            )
                            .on_click(cx.listener(move |view, _, _, cx| {
                                cx.stop_propagation();
                                if view.suppress_click {
                                    return;
                                }
                                view.defer_owner(cx, move |app, cx| {
                                    app.open_drawer_by_click(id, cx)
                                });
                            }))
                            .child(tab_body),
                    ),
                basket.edge,
                radius,
            );
            root = root.child(tab);
        }
        root.into_any_element()
    }
}

fn drawer_surface_fill(panel_opacity: u8, cx: &App) -> gpui_kit::Hsla {
    let alpha = (f32::from(panel_opacity.clamp(50, 100)) / 100.0).clamp(0.5, 1.0);
    crate::theme::material::layers(cx).opaque.opacity(alpha)
}

pub(super) fn display_entry_name(entry: &Entry) -> String {
    if entry.is_directory {
        return entry.name.clone();
    }
    let lower = entry.name.to_ascii_lowercase();
    if let Some(stem) = lower
        .ends_with(".lnk")
        .then(|| &entry.name[..entry.name.len() - 4])
        .or_else(|| {
            lower
                .ends_with(".url")
                .then(|| &entry.name[..entry.name.len() - 4])
        })
        && !stem.is_empty()
    {
        return stem.to_owned();
    }
    entry.name.clone()
}

fn apply_edge_frame(
    surface: gpui_kit::Stateful<gpui_kit::Div>,
    edge: DesktopEdge,
    radius: Pixels,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    match edge {
        DesktopEdge::Right => surface
            .rounded_tl(radius)
            .rounded_bl(radius)
            .border_l_1()
            .border_t_1()
            .border_b_1(),
        DesktopEdge::Left => surface
            .rounded_tr(radius)
            .rounded_br(radius)
            .border_r_1()
            .border_t_1()
            .border_b_1(),
        DesktopEdge::Top => surface
            .rounded_bl(radius)
            .rounded_br(radius)
            .border_l_1()
            .border_r_1()
            .border_b_1(),
        DesktopEdge::Bottom => surface
            .rounded_tl(radius)
            .rounded_tr(radius)
            .border_l_1()
            .border_r_1()
            .border_t_1(),
    }
}

pub(super) fn drawer_slide_offset(
    edge: DesktopEdge,
    viewport: Size<Pixels>,
    hidden_fraction: f32,
) -> (Pixels, Pixels) {
    let width = viewport.width.as_f32().max(1.0);
    let height = viewport.height.as_f32().max(1.0);
    match edge {
        DesktopEdge::Right => (px(width * hidden_fraction), px(0.0)),
        DesktopEdge::Left => (px(-width * hidden_fraction), px(0.0)),
        DesktopEdge::Top => (px(0.0), px(-height * hidden_fraction)),
        DesktopEdge::Bottom => (px(0.0), px(height * hidden_fraction)),
    }
}

fn collapse_icon(edge: DesktopEdge) -> MaterialIcon {
    match edge {
        DesktopEdge::Left => MaterialIcon::ChevronLeft,
        DesktopEdge::Right => MaterialIcon::ChevronRight,
        DesktopEdge::Top => MaterialIcon::ExpandLess,
        DesktopEdge::Bottom => MaterialIcon::ExpandMore,
    }
}

fn vertical_tab_chars(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= 7 {
        chars.into_iter().map(|ch| ch.to_string()).collect()
    } else {
        chars
            .into_iter()
            .take(6)
            .map(|ch| ch.to_string())
            .chain(std::iter::once("…".into()))
            .collect()
    }
}

#[cfg(test)]
mod tests;

fn source_window_handle(window: &Window, cx: &App) -> Option<i64> {
    let hwnd = crate::ui::native_window_handle(window);
    #[cfg(test)]
    let hwnd =
        crate::ui::material::runtime::test_window_handle(window.window_handle(), cx).or(hwnd);
    #[cfg(not(test))]
    let _ = cx;
    hwnd
}
