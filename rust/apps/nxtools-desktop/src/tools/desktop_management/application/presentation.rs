use super::super::{
    placement::{self, BasketPlacement},
    view::DrawerView,
};
use super::*;
use crate::ui::material::runtime;
use gpui_kit::{
    AnyWindowHandle, AppContext, Bounds, Entity, FocusHandle, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, point, px, size,
};
use nxtools_protocol::desktop_management::{
    DesktopRect,
    tab_move::{
        DesktopTabMoveCommand, DesktopTabMoveOutcome, DesktopTabMoveReply, RESIZE_EDGE_BOTTOM,
        RESIZE_EDGE_LEFT, RESIZE_EDGE_RIGHT, RESIZE_EDGE_TOP,
    },
};
use nxtools_protocol::{
    PlatformCommandResult, SetWindowNoActivateCommand, SetWindowTopmostCommand,
    SetWindowVisibilityCommand,
};
use std::time::Duration;

pub(crate) const DRAWER_ENTER_DURATION_MS: u64 = 180;
pub(crate) const DRAWER_EXIT_DURATION_MS: u64 = 150;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Policy,
    Topmost,
    Bounds,
    Material,
    Frame,
    Show,
    Ready,
    Hidden,
    Failed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DrawerFocusTarget {
    Search,
    Rename,
}

pub(super) struct DrawerSurface {
    window: AnyWindowHandle,
    view: Entity<DrawerView>,
    hwnd: i64,
    placement: BasketPlacement,
    expanded: bool,
    sticky: bool,
    pinned: bool,
    hovered: bool,
    drag_over: bool,
    explicit: bool,
    pending_focus: Option<DrawerFocusTarget>,
    no_activate_applied: Option<bool>,
    topmost_applied: Option<bool>,
    opened_at: Option<Instant>,
    origin: Option<(AnyWindowHandle, Option<FocusHandle>)>,
    epoch: Uuid,
    phase: Phase,
    pending: Option<(Uuid, Phase)>,
    bounds_generation: u64,
    visible: bool,
    timer: Option<gpui_kit::Task<()>>,
    content_epoch: Uuid,
    entering: bool,
    closing: bool,
    motion: Option<gpui_kit::Task<()>>,
    timer_epoch: Uuid,
}
pub(crate) struct PreparedTabDrag {
    pub token: Uuid,
    pub command: PlatformCommand,
    drag: TabDrag,
}
pub(super) struct TabDrag {
    basket: Uuid,
    command: DesktopTabMoveCommand,
    client: DesktopRect,
    tab: DesktopRect,
    is_resize: bool,
    resize_edges: u8,
    dpi: u32,
}
impl DrawerSurface {
    fn rect(&self) -> DesktopRect {
        if self.expanded {
            self.placement.panel_rect
        } else {
            self.placement.tab_rect
        }
    }
}
impl DesktopManagementApplication {
    pub(super) fn sync_drawers(&mut self, cx: &mut Context<Self>) {
        self.drawer_openings
            .retain(|id, _| self.settings.baskets.iter().any(|basket| basket.id == *id));
        let removed: Vec<_> = self
            .surfaces
            .keys()
            .filter(|id| !self.settings.baskets.iter().any(|basket| basket.id == **id))
            .copied()
            .collect();
        for id in removed {
            if let Some(surface) = self.surfaces.remove(&id) {
                let _ = surface
                    .window
                    .update(cx, |_, window, _| window.remove_window());
            }
        }
        if !self.settings.enabled {
            self.destroy_drawers(cx);
            return;
        }
        if !self.platform.is_connected() || self.environment.is_none() {
            self.hide_drawers(cx);
            return;
        }
        let placements = placement::compute_placements(
            &self.settings.baskets,
            &self
                .environment
                .as_ref()
                .expect("current environment")
                .displays,
        );
        for placement in placements {
            let id = placement.basket_id;
            if self.tab_drag.as_ref().is_some_and(|drag| drag.basket == id) {
                continue;
            }
            if !self.surfaces.contains_key(&id) {
                self.open_drawer_surface(placement, cx);
                continue;
            }
            let surface = self.surfaces.get_mut(&id).expect("retained drawer");
            let was_hidden = matches!(surface.phase, Phase::Hidden);
            let changed = surface.placement != placement || was_hidden;
            surface.placement = placement;
            if changed {
                self.prepare_drawer(id, was_hidden, cx);
            }
        }
    }
    fn open_drawer_surface(&mut self, placement: BasketPlacement, cx: &mut Context<Self>) {
        let id = placement.basket_id;
        if self.drawer_openings.contains_key(&id) {
            return;
        }
        let token = Uuid::new_v4();
        self.drawer_openings.insert(id, token);
        let owner = cx.entity().downgrade();
        // open_window can synchronously render its Root, which reads the owner.
        cx.defer(move |cx| {
            let current = owner.upgrade().and_then(|owner| {
                let state = owner.read(cx);
                (state.drawer_openings.get(&id) == Some(&token)
                    && state.settings.enabled
                    && state.platform.is_connected())
                .then(|| {
                    placement::compute_placements(
                        &state.settings.baskets,
                        &state.environment.as_ref()?.displays,
                    )
                    .into_iter()
                    .find(|placement| placement.basket_id == id)
                })
                .flatten()
            });
            let Some(placement) = current else {
                return;
            };
            let opened = create_drawer_surface(owner.clone(), placement, cx);
            let _ = owner.update(cx, |state, cx| {
                if state.drawer_openings.get(&id) != Some(&token) {
                    if let Ok(surface) = opened {
                        let _ = surface
                            .window
                            .update(cx, |_, window, _| window.remove_window());
                    }
                    return;
                }
                state.drawer_openings.remove(&id);
                match opened {
                    Ok(surface) => {
                        state.surfaces.insert(id, surface);
                        state.prepare_drawer(id, true, cx);
                    }
                    Err(()) => state.fail("无法创建收纳筐窗口，请重试。", cx),
                }
            });
        });
    }
    fn prepare_drawer(&mut self, id: Uuid, rotate_content_epoch: bool, cx: &mut Context<Self>) {
        let motion_allowed = crate::ui::motion::motion_allowed(cx);
        let Some(surface) = self.surfaces.get_mut(&id) else {
            return;
        };
        surface.motion = None;
        surface.closing = false;
        surface.entering = rotate_content_epoch && surface.expanded && motion_allowed;
        if rotate_content_epoch {
            surface.content_epoch = Uuid::new_v4();
        }
        surface.epoch = Uuid::new_v4();
        surface.pending = None;
        let scale = surface.placement.dpi as f32 / 96.;
        let offset = if surface.expanded {
            point(
                px(surface.placement.tab_offset.x as f32 / scale),
                px(surface.placement.tab_offset.y as f32 / scale),
            )
        } else {
            point(px(0.), px(0.))
        };
        let tab = surface.placement.tab_rect;
        let tab_size = size(
            px((tab.right - tab.left) as f32 / scale),
            px((tab.bottom - tab.top) as f32 / scale),
        );
        let view = surface.view.clone();
        let expanded = surface.expanded;
        let epoch = surface.epoch;
        let desired_no_activate = !surface.explicit;
        let fast_visible = surface.visible
            && surface.topmost_applied.is_some()
            && surface.no_activate_applied == Some(desired_no_activate)
            && runtime::receipt(surface.window, cx).is_some();
        surface.phase = if fast_visible {
            Phase::Bounds
        } else {
            Phase::Policy
        };
        let owner = cx.entity().downgrade();
        cx.defer(move |cx| {
            let current = owner
                .upgrade()
                .is_some_and(|owner| owner.read(cx).drawer_current(id, epoch));
            if current {
                view.update(cx, |view, cx| {
                    view.set_presentation(expanded, offset, tab_size, cx)
                });
            }
        });
        if fast_visible {
            self.send_drawer_stage(id, Phase::Bounds, cx);
        } else {
            self.send_drawer_stage(id, Phase::Policy, cx);
        }
    }
    fn send_drawer_stage(&mut self, id: Uuid, phase: Phase, cx: &mut Context<Self>) {
        if phase == Phase::Bounds {
            let Some(surface) = self.surfaces.get(&id) else {
                return;
            };
            self.drawer_bounds_queue.retain(|(basket, _)| *basket != id);
            self.drawer_bounds_queue.push_back((id, surface.epoch));
            self.pump_drawer_bounds(cx);
            return;
        }
        let Some(surface) = self.surfaces.get_mut(&id) else {
            return;
        };
        if !self.settings.enabled || self.environment.is_none() || !self.platform.is_connected() {
            return;
        }
        let hwnd = surface.hwnd;
        let command = match phase {
            Phase::Policy => PlatformCommand::SetWindowNoActivate(SetWindowNoActivateCommand {
                window_handle: hwnd,
                enabled: !surface.explicit,
            }),
            Phase::Topmost => PlatformCommand::SetWindowTopmost(SetWindowTopmostCommand {
                window_handle: hwnd,
                enabled: surface.expanded,
            }),
            Phase::Bounds => unreachable!("serialized client-bounds owner"),
            Phase::Show => PlatformCommand::SetWindowVisibility(SetWindowVisibilityCommand {
                window_handle: hwnd,
                visible: true,
            }),
            _ => return,
        };
        let receipt = Uuid::new_v4();
        surface.phase = phase;
        surface.pending = Some((receipt, phase));
        if self
            .platform
            .send_command_with_id_correlated(command, receipt, surface.epoch)
            .is_err()
        {
            self.drawer_failed(
                id,
                "无法应用收纳筐窗口，请检查 Windows 平台连接后重试。",
                cx,
            );
        }
    }
    fn pump_drawer_bounds(&mut self, cx: &mut Context<Self>) {
        if self.drawer_bounds_active.is_some() {
            return;
        }
        while let Some((id, epoch)) = self.drawer_bounds_queue.pop_front() {
            if !self.drawer_current(id, epoch) {
                continue;
            }
            let surface = self.surfaces.get_mut(&id).expect("current drawer");
            surface.bounds_generation = self.generation;
            let receipt = Uuid::new_v4();
            let command = client_bounds_command(
                surface.hwnd,
                epoch,
                self.session,
                self.generation,
                surface.rect(),
                surface.expanded,
            );
            surface.phase = Phase::Bounds;
            surface.pending = Some((receipt, Phase::Bounds));
            self.drawer_bounds_active = Some(receipt);
            if self
                .platform
                .send_command_with_id_correlated(command, receipt, epoch)
                .is_ok()
            {
                return;
            }
            self.drawer_bounds_active = None;
            self.drawer_failed(
                id,
                "无法应用收纳筐窗口，请检查 Windows 平台连接后重试。",
                cx,
            );
        }
    }
    pub(super) fn drawer_result(
        &mut self,
        id: Uuid,
        result: &PlatformCommandResult,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.drawer_bounds_active == Some(id) {
            self.drawer_bounds_active = None;
            self.pump_drawer_bounds(cx);
        }
        if self
            .tab_drag
            .as_ref()
            .is_some_and(|drag| drag.command.operation_id == id)
        {
            self.finish_tab_drag(result, cx);
            return true;
        }
        let Some((basket, phase)) = self.surfaces.iter().find_map(|(basket, surface)| {
            surface
                .pending
                .filter(|(receipt, _)| *receipt == id)
                .map(|(_, phase)| (*basket, phase))
        }) else {
            return false;
        };
        self.surfaces
            .get_mut(&basket)
            .expect("current surface")
            .pending = None;
        if !result.success {
            self.drawer_failed(basket, "Windows 未能应用收纳筐窗口；配置与文件已保留。", cx);
            return true;
        }
        match phase {
            Phase::Policy => {
                if let Some(surface) = self.surfaces.get_mut(&basket) {
                    surface.no_activate_applied = Some(!surface.explicit);
                }
                self.send_drawer_stage(basket, Phase::Topmost, cx);
            }
            Phase::Topmost => {
                if let Some(surface) = self.surfaces.get_mut(&basket) {
                    surface.topmost_applied = Some(surface.expanded);
                }
                self.send_drawer_stage(basket, Phase::Bounds, cx);
            }
            Phase::Bounds => {
                let surface = self.surfaces.get(&basket).expect("current drawer");
                if !client_bounds_match(
                    result,
                    surface.epoch,
                    self.session,
                    surface.bounds_generation,
                    surface.hwnd,
                    surface.rect(),
                    surface.expanded,
                    (surface.placement.dpi, surface.visible),
                ) {
                    self.drawer_failed(
                        basket,
                        "收纳筐实际窗口边界未确认，请刷新屏幕信息后重试。",
                        cx,
                    );
                    return true;
                }
                if let Some(surface) = self.surfaces.get_mut(&basket) {
                    surface.topmost_applied = Some(surface.expanded);
                }
                let surface = self.surfaces.get(&basket).expect("current drawer");
                if surface.visible && runtime::receipt(surface.window, cx).is_some() {
                    let surface = self.surfaces.get_mut(&basket).expect("current drawer");
                    surface.phase = Phase::Ready;
                    tracing::info!(
                        event = "desktop_management.drawer.bounds_applied",
                        correlation_id = %surface.epoch,
                        basket_id = %basket,
                        expanded = surface.expanded,
                        "visible desktop drawer bounds updated"
                    );
                    let focus = surface.expanded && surface.explicit;
                    self.schedule_drawer_enter_settle(basket, cx);
                    if focus {
                        self.focus_drawer(basket, cx);
                    }
                    self.resume_drawer_retracts(cx);
                    cx.notify();
                } else {
                    self.wait_drawer_material(basket, cx);
                }
            }
            Phase::Show => {
                let surface = self.surfaces.get_mut(&basket).expect("current drawer");
                surface.phase = Phase::Ready;
                surface.visible = true;
                tracing::info!(event="desktop_management.drawer.visibility_changed",correlation_id=%surface.epoch,basket_id=%basket,expanded=surface.expanded,"desktop drawer shown");
                let explicit = surface.explicit;
                self.schedule_drawer_enter_settle(basket, cx);
                if explicit {
                    self.focus_drawer(basket, cx);
                }
                self.resume_drawer_retracts(cx);
                cx.notify();
            }
            _ => {}
        }
        true
    }
    fn wait_drawer_material(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let surface = self.surfaces.get_mut(&id).expect("current drawer");
        surface.phase = Phase::Material;
        let epoch = surface.epoch;
        let window = surface.window;
        let platform = self.platform.clone();
        let owner = cx.entity().downgrade();
        // The existing material owner defers completion even for a cached receipt.
        cx.defer(move |cx| {
            runtime::when_ready(
                window,
                platform,
                nxtools_protocol::window_material::MaterialSurface::Transparent,
                Duration::from_secs(3),
                move |result, cx| {
                    let _ = owner.update(cx, |owner, cx| {
                        if !owner.drawer_current(id, epoch) {
                            return;
                        }
                        if result.is_err() {
                            owner.drawer_failed(id, "收纳筐材质尚未就绪，请重试。", cx);
                            return;
                        }
                        owner.frame_drawer(id, epoch, cx);
                    });
                },
                cx,
            )
        });
    }
    fn drawer_current(&self, id: Uuid, epoch: Uuid) -> bool {
        self.settings.enabled
            && self.platform.is_connected()
            && self.environment.is_some()
            && self.surfaces.get(&id).is_some_and(|surface| {
                surface.epoch == epoch && !matches!(surface.phase, Phase::Hidden | Phase::Failed)
            })
    }
    fn frame_drawer(&mut self, id: Uuid, epoch: Uuid, cx: &mut Context<Self>) {
        let Some(surface) = self.surfaces.get_mut(&id) else {
            return;
        };
        surface.phase = Phase::Frame;
        let window = surface.window;
        let material = runtime::receipt(window, cx);
        let owner = cx.entity().downgrade();
        let started = std::time::Instant::now();
        tracing::info!(event="desktop_management.drawer.frame_started",correlation_id=%epoch,basket_id=%id,"desktop drawer hidden frame started");
        // Hidden HWNDs cannot rely on a platform frame; drawing reads the owner.
        cx.defer(move |cx| {
            let current = owner.read_with(cx, |owner, _| {
                owner.drawer_current(id, epoch)
                    && owner.surfaces.get(&id).is_some_and(|surface| surface.phase == Phase::Frame)
            }).unwrap_or(false);
            if !current {
                return;
            }
            let drawn = window.update(cx, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                (window.viewport_size(), window.scale_factor())
            });
            // Requalify after the window lease and draw-triggered deferred work.
            cx.spawn(async move |cx| {
                let _ = owner.update(cx, |owner, cx| {
                    if !owner.drawer_current(id, epoch)
                        || !owner.surfaces.get(&id).is_some_and(|surface| surface.phase == Phase::Frame)
                    {
                        return;
                    }
                    if material.is_none() || runtime::receipt(window, cx) != material {
                        owner.wait_drawer_material(id, cx);
                        return;
                    }
                    let expected = owner.surfaces[&id].rect();
                    let valid = drawn.is_ok_and(|(viewport, scale)| {
                        let unchanged = window.update(cx, |_, window, _| {
                            window.viewport_size() == viewport && window.scale_factor() == scale
                        }).unwrap_or(false);
                        unchanged
                            && ((f64::from(viewport.width.as_f32()) * f64::from(scale)).round() as i32 - (expected.right - expected.left)).abs() <= 1
                            && ((f64::from(viewport.height.as_f32()) * f64::from(scale)).round() as i32 - (expected.bottom - expected.top)).abs() <= 1
                    });
                    if valid {
                        tracing::info!(event="desktop_management.drawer.prepared",correlation_id=%epoch,basket_id=%id,elapsed_ms=started.elapsed().as_millis() as u64,"desktop drawer client and frame prepared");
                        owner.send_drawer_stage(id, Phase::Show, cx);
                    } else {
                        owner.drawer_failed(id, "收纳筐渲染区域与实际窗口不一致，请刷新后重试。", cx);
                    }
                });
            }).detach();
        });
    }
    fn drawer_failed(&mut self, id: Uuid, message: &str, cx: &mut Context<Self>) {
        if let Some(surface) = self.surfaces.get_mut(&id) {
            tracing::warn!(event="desktop_management.drawer.failed",correlation_id=%surface.epoch,basket_id=%id,phase=?surface.phase,"desktop drawer preparation failed");
            surface.phase = Phase::Failed;
            surface.entering = false;
            surface.closing = false;
            surface.motion = None;
            surface.pending = None;
            surface.visible = false;
            let _ = self
                .platform
                .send_command(PlatformCommand::SetWindowVisibility(
                    SetWindowVisibilityCommand {
                        window_handle: surface.hwnd,
                        visible: false,
                    },
                ));
        }
        self.fail(message, cx);
    }
    pub(super) fn destroy_drawers(&mut self, cx: &mut Context<Self>) {
        self.drawer_openings.clear();
        self.drawer_bounds_queue.clear();
        if !self.platform.is_connected() {
            self.drawer_bounds_active = None;
        }
        let surfaces = std::mem::take(&mut self.surfaces);
        for (_, mut surface) in surfaces {
            surface.timer = None;
            surface.motion = None;
            surface.pending = None;
            if self.platform.is_connected() {
                let _ = self
                    .platform
                    .send_command(PlatformCommand::SetWindowVisibility(
                        SetWindowVisibilityCommand {
                            window_handle: surface.hwnd,
                            visible: false,
                        },
                    ));
            }
            let _ = surface
                .window
                .update(cx, |_, window, _| window.remove_window());
        }
    }
    pub(super) fn hide_drawers(&mut self, _cx: &mut Context<Self>) {
        self.drawer_openings.clear();
        self.drawer_bounds_queue.clear();
        if !self.platform.is_connected() {
            self.drawer_bounds_active = None;
        }
        for surface in self.surfaces.values_mut() {
            surface.epoch = Uuid::new_v4();
            surface.timer = None;
            surface.motion = None;
            surface.entering = false;
            surface.closing = false;
            surface.content_epoch = Uuid::new_v4();
            surface.pending = None;
            surface.phase = Phase::Hidden;
            surface.visible = false;
            surface.expanded = false;
            surface.sticky = false;
            surface.explicit = false;
            surface.no_activate_applied = None;
            surface.topmost_applied = None;
            surface.opened_at = None;
            surface.origin = None;
            surface.hovered = false;
            surface.drag_over = false;
            let _ = self
                .platform
                .send_command(PlatformCommand::SetWindowVisibility(
                    SetWindowVisibilityCommand {
                        window_handle: surface.hwnd,
                        visible: false,
                    },
                ));
        }
    }
    pub(crate) fn drawer_pinned(&self, id: Uuid) -> bool {
        self.surfaces.get(&id).is_some_and(|surface| surface.pinned)
    }
    pub(crate) fn toggle_drawer_pin(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Some(surface) = self.surfaces.get_mut(&id) {
            surface.pinned = !surface.pinned;
            surface.timer = None;
        }
        self.resume_drawer_retracts(cx);
        cx.notify();
    }
    pub(crate) fn open_drawer_by_click(&mut self, id: Uuid, cx: &mut Context<Self>) {
        // Clicking the desktop tab expands the drawer above normal windows (HWND_TOPMOST)
        // while retaining WS_EX_NOACTIVATE until search/explicit focus.
        self.change_drawer_expanded(id, true, false, true, false, cx);
    }
    pub(crate) fn activate_drawer_for_search(
        &mut self,
        id: Uuid,
        focus_search: bool,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawer_for_text_input(id, DrawerFocusTarget::Search, focus_search, cx);
    }
    pub(crate) fn activate_drawer_for_rename(
        &mut self,
        id: Uuid,
        focus_rename: bool,
        cx: &mut Context<Self>,
    ) {
        self.activate_drawer_for_text_input(id, DrawerFocusTarget::Rename, focus_rename, cx);
    }
    fn activate_drawer_for_text_input(
        &mut self,
        id: Uuid,
        target: DrawerFocusTarget,
        refocus_if_ready: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.enabled {
            return;
        }
        let Some(surface) = self.surfaces.get_mut(&id) else {
            return;
        };
        if !surface.expanded || surface.closing {
            return;
        }
        surface.sticky = true;
        if surface.explicit && surface.phase == Phase::Ready {
            if refocus_if_ready {
                surface.pending_focus = Some(target);
                self.focus_drawer(id, cx);
            }
            return;
        }
        surface.pending_focus = Some(target);
        if !surface.explicit {
            surface.explicit = true;
            self.prepare_drawer(id, false, cx);
            cx.notify();
        }
    }
    pub(super) fn dismiss_drawer(&mut self, id: Uuid, cx: &mut Context<Self>) {
        // External dismissal (clicking outside or launching an item) must not yank focus
        // back to an earlier NxTools window.
        if let Some(surface) = self.surfaces.get_mut(&id) {
            surface.origin = None;
        }
        self.set_drawer_expanded(id, false, false, cx);
    }
    pub(super) fn handle_global_pointer_pressed(
        &mut self,
        pointer: &nxtools_protocol::PointerPressContext,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.enabled || self.drawer_operation_inhibited() {
            return;
        }
        if crate::notifications::screen::owns_native_window(pointer.root_window_handle, cx) {
            return;
        }
        let ids: Vec<_> = self
            .surfaces
            .iter()
            .filter(|(id, surface)| {
                surface.expanded
                    && !surface.closing
                    && !surface.pinned
                    && !surface.drag_over
                    && !surface.view.read(cx).is_text_input_active()
                    && surface.phase == Phase::Ready
                    && surface.hwnd != pointer.root_window_handle
                    && surface.hwnd != pointer.window_handle
                    && surface
                        .opened_at
                        .is_none_or(|opened| opened.elapsed() >= Duration::from_millis(120))
                    && self
                        .settings
                        .baskets
                        .iter()
                        .find(|basket| basket.id == **id)
                        .is_some_and(|basket| basket.auto_collapse_on_outside_click)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.dismiss_drawer(id, cx);
        }
    }
    pub(crate) fn set_drawer_expanded(
        &mut self,
        id: Uuid,
        expanded: bool,
        explicit: bool,
        cx: &mut Context<Self>,
    ) {
        self.change_drawer_expanded(id, expanded, explicit, explicit && expanded, false, cx);
    }
    fn change_drawer_expanded(
        &mut self,
        id: Uuid,
        expanded: bool,
        explicit: bool,
        sticky: bool,
        finish_motion: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.enabled || !self.surfaces.contains_key(&id) || self.tab_drag.is_some() {
            return;
        }
        if !expanded
            && (self.drawer_operation_inhibited()
                || self
                    .surfaces
                    .get(&id)
                    .is_some_and(|surface| surface.drag_over))
        {
            if let Some(surface) = self.surfaces.get_mut(&id) {
                surface.motion = None;
                surface.closing = false;
                surface.content_epoch = Uuid::new_v4();
            }
            cx.notify();
            return;
        }
        if !expanded && !finish_motion && crate::ui::motion::motion_allowed(cx) {
            let surface = self.surfaces.get_mut(&id).expect("drawer");
            if surface.expanded && surface.phase == Phase::Ready {
                if surface.closing {
                    return;
                }
                surface.entering = false;
                surface.closing = true;
                let epoch = Uuid::new_v4();
                surface.content_epoch = epoch;
                surface.motion = Some(cx.spawn(async move |owner, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(DRAWER_EXIT_DURATION_MS))
                        .await;
                    let _ = owner.update(cx, |owner, cx| {
                        if owner.surfaces.get(&id).is_some_and(|surface| {
                            surface.content_epoch == epoch && surface.closing
                        }) {
                            owner.change_drawer_expanded(id, false, explicit, false, true, cx);
                        }
                    });
                }));
                cx.notify();
                return;
            }
        }
        if expanded {
            let others: Vec<_> = self
                .surfaces
                .iter()
                .filter(|(other, surface)| {
                    **other != id
                        && surface.expanded
                        && !surface.pinned
                        && !surface.explicit
                        && !surface.drag_over
                })
                .map(|(id, _)| *id)
                .collect();
            for other in others {
                if !self.drawer_inhibited(other) {
                    self.change_drawer_expanded(other, false, false, false, false, cx);
                }
            }
        }
        let origin = if explicit && expanded && !self.surfaces[&id].explicit {
            cx.active_window().and_then(|window| {
                window
                    .update(cx, |_, native, cx| (window, native.focused(cx)))
                    .ok()
            })
        } else {
            None
        };
        let surface = self.surfaces.get_mut(&id).expect("drawer");
        surface.timer = None;
        surface.motion = None;
        if surface.closing {
            surface.content_epoch = Uuid::new_v4();
        }
        surface.closing = false;
        let expanded_changed = surface.expanded != expanded;
        let changed = expanded_changed
            || explicit && !surface.explicit
            || expanded && matches!(surface.phase, Phase::Failed | Phase::Hidden);
        surface.expanded = expanded;
        if expanded {
            surface.sticky |= sticky;
            if expanded_changed {
                surface.opened_at = Some(Instant::now());
            }
        } else {
            surface.sticky = false;
            surface.opened_at = None;
        }
        if explicit {
            surface.explicit = expanded;
            if origin.is_some() {
                surface.origin = origin;
            }
        }
        let return_to = if !expanded {
            surface.explicit = false;
            surface.pending_focus = None;
            surface.origin.take()
        } else {
            None
        };
        if changed {
            if expanded {
                self.refresh(id, cx);
            }
            self.prepare_drawer(id, expanded_changed, cx);
        }
        if let Some((window, focus)) = return_to {
            let _ = window.update(cx, |_, window, cx| {
                window.activate_window();
                if let Some(focus) = focus {
                    focus.focus(window, cx);
                }
            });
        }
        cx.notify();
    }
    fn focus_drawer(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(surface) = self.surfaces.get_mut(&id) else {
            return;
        };
        let target = surface.pending_focus.take();
        let view = surface.view.clone();
        let window = surface.window;
        let _ = self.platform.send_command(PlatformCommand::ActivateWindow(
            nxtools_protocol::ActivateWindowCommand {
                window_handle: surface.hwnd,
            },
        ));
        let epoch = surface.epoch;
        let owner = cx.entity().downgrade();
        cx.defer(move |cx| {
            let current = owner.upgrade().is_some_and(|owner| {
                let owner = owner.read(cx);
                owner.drawer_current(id, epoch)
                    && owner
                        .surfaces
                        .get(&id)
                        .is_some_and(|surface| surface.explicit)
            });
            if !current {
                return;
            }
            // Never call GPUI window.activate_window() on a hidden-created drawer:
            // WindowsWindow retains initial_placement (0, 0, 112, 32) and activate() replays it
            // through SetWindowPlacement, shrinking/teleporting the expanded drawer.
            // Native foreground/focus activation is owned by PlatformCommand::ActivateWindow.
            let _ = window.update(cx, |_, window, cx| {
                let focus = match target {
                    Some(DrawerFocusTarget::Search) => view.read(cx).search_focus_handle(cx),
                    Some(DrawerFocusTarget::Rename) => view.read(cx).rename_focus_handle(cx),
                    None => view.read(cx).focus_handle(),
                };
                focus.focus(window, cx);
            });
        });
    }
    fn drawer_operation_inhibited(&self) -> bool {
        self.pending_move.is_some()
            || self.restore_scan.is_some()
            || self.editing.is_some()
            || self.picker_receipt.is_some()
            || self.item_action_receipt.is_some()
            || self.drag.as_ref().is_some_and(|drag| !drag.finished)
            || self.tab_drag.is_some()
    }
    fn drawer_inhibited(&self, id: Uuid) -> bool {
        self.drawer_operation_inhibited()
            || self
                .surfaces
                .get(&id)
                .is_some_and(|surface| surface.pinned || surface.drag_over)
    }
    pub(crate) fn drawer_hover(
        &mut self,
        id: Uuid,
        inside: bool,
        drag_over: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(surface) = self.surfaces.get_mut(&id) else {
            return;
        };
        if surface.hovered == inside && surface.drag_over == drag_over {
            return;
        }
        surface.hovered = inside;
        surface.drag_over = drag_over;
        surface.timer = None;
        if inside && surface.closing {
            surface.motion = None;
            surface.closing = false;
            surface.content_epoch = Uuid::new_v4();
            cx.notify();
        }
        if inside && drag_over && !surface.expanded {
            self.arm_drawer_timer(id, true, cx);
        } else if !inside && surface.expanded && !surface.sticky && !surface.explicit {
            self.arm_drawer_timer(id, false, cx);
        }
    }
    fn arm_drawer_timer(&mut self, id: Uuid, expand: bool, cx: &mut Context<Self>) {
        let Some(surface) = self.surfaces.get_mut(&id) else {
            return;
        };
        if surface.timer.is_some() {
            return;
        }
        let timer_epoch = Uuid::new_v4();
        surface.timer_epoch = timer_epoch;
        surface.timer = Some(cx.spawn(async move |owner, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(if expand { 220 } else { 400 }))
                .await;
            let _ = owner.update(cx, |owner, cx| {
                let Some(surface) = owner
                    .surfaces
                    .get_mut(&id)
                    .filter(|surface| surface.timer_epoch == timer_epoch)
                else {
                    return;
                };
                surface.timer = None;
                if !owner.settings.enabled {
                    return;
                }
                if expand {
                    if !surface.hovered || !surface.drag_over {
                        return;
                    }
                } else if surface.hovered
                    || surface.sticky
                    || surface.explicit
                    || owner.drawer_inhibited(id)
                {
                    return;
                }
                owner.set_drawer_expanded(id, expand, false, cx);
            });
        }));
    }
    pub(super) fn resume_drawer_retracts(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<_> = self
            .surfaces
            .iter()
            .filter(|(id, surface)| {
                surface.expanded
                    && !surface.hovered
                    && !surface.sticky
                    && !surface.explicit
                    && !self.drawer_inhibited(**id)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.arm_drawer_timer(id, false, cx);
        }
    }
    pub(crate) fn prepare_tab_drag(
        &self,
        basket: Uuid,
        source_hwnd: i64,
    ) -> Option<PreparedTabDrag> {
        if self.busy()
            || self.tab_drag.is_some()
            || !self.settings.enabled
            || !self.platform.is_connected()
        {
            return None;
        }
        let surface = self
            .surfaces
            .get(&basket)
            .filter(|surface| surface.hwnd == source_hwnd && surface.phase == Phase::Ready)?;
        let token = Uuid::new_v4();
        let command = DesktopTabMoveCommand {
            version: 1,
            operation_id: token,
            session_id: self.session,
            generation: self.generation,
            source_window_handle: source_hwnd,
            source_process_id: std::process::id(),
            resize_edges: 0,
            min_width: None,
            min_height: None,
            max_bounds: None,
        };
        Some(PreparedTabDrag {
            token,
            command: PlatformCommand::MoveDesktopTab(command),
            drag: TabDrag {
                basket,
                command,
                client: surface.rect(),
                tab: surface.placement.tab_rect,
                is_resize: false,
                resize_edges: 0,
                dpi: surface.placement.dpi,
            },
        })
    }
    pub(crate) fn prepare_drawer_resize(
        &self,
        basket: Uuid,
        resize_edges: u8,
        source_hwnd: i64,
    ) -> Option<PreparedTabDrag> {
        if self.busy()
            || self.tab_drag.is_some()
            || !self.settings.enabled
            || !self.platform.is_connected()
            || resize_edges == 0
        {
            return None;
        }
        let surface = self.surfaces.get(&basket).filter(|surface| {
            surface.hwnd == source_hwnd && surface.expanded && surface.phase == Phase::Ready
        })?;
        let forbidden = match surface.placement.edge {
            DesktopEdge::Left => RESIZE_EDGE_LEFT,
            DesktopEdge::Right => RESIZE_EDGE_RIGHT,
            DesktopEdge::Top => RESIZE_EDGE_TOP,
            DesktopEdge::Bottom => RESIZE_EDGE_BOTTOM,
        };
        if (resize_edges & forbidden) != 0 {
            return None;
        }
        let display = self.environment.as_ref().and_then(|env| {
            env.displays
                .iter()
                .find(|display| {
                    display
                        .device_name
                        .eq_ignore_ascii_case(&surface.placement.device_name)
                })
                .or_else(|| env.displays.iter().find(|display| display.is_primary))
                .or_else(|| env.displays.first())
        })?;
        let dpi = surface.placement.dpi.max(96);
        let scale = f64::from(dpi) / 96.0;
        let area = display.work_area;
        let area_width = (area.right - area.left).max(1);
        let area_height = (area.bottom - area.top).max(1);
        let min_width = ((280.0 * scale).round() as i32).min(area_width).max(1);
        let min_height = ((240.0 * scale).round() as i32).min(area_height).max(1);
        let max_width = (2560.0 * scale).round() as i32;
        let max_height = (1600.0 * scale).round() as i32;
        let rect = surface.rect();
        let max_bounds = DesktopRect {
            left: if (resize_edges & RESIZE_EDGE_LEFT) != 0 {
                area.left.max(rect.right - max_width)
            } else {
                area.left
            },
            top: if (resize_edges & RESIZE_EDGE_TOP) != 0 {
                area.top.max(rect.bottom - max_height)
            } else {
                area.top
            },
            right: if (resize_edges & RESIZE_EDGE_RIGHT) != 0 {
                area.right.min(rect.left + max_width)
            } else {
                area.right
            },
            bottom: if (resize_edges & RESIZE_EDGE_BOTTOM) != 0 {
                area.bottom.min(rect.top + max_height)
            } else {
                area.bottom
            },
        };
        let token = Uuid::new_v4();
        let command = DesktopTabMoveCommand {
            version: 1,
            operation_id: token,
            session_id: self.session,
            generation: self.generation,
            source_window_handle: source_hwnd,
            source_process_id: std::process::id(),
            resize_edges,
            min_width: Some(min_width),
            min_height: Some(min_height),
            max_bounds: Some(max_bounds),
        };
        if !command.is_valid() {
            return None;
        }
        Some(PreparedTabDrag {
            token,
            command: PlatformCommand::MoveDesktopTab(command),
            drag: TabDrag {
                basket,
                command,
                client: rect,
                tab: surface.placement.tab_rect,
                is_resize: true,
                resize_edges,
                dpi,
            },
        })
    }
    pub(super) fn cancel_drawer_content_exits(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        for surface in self.surfaces.values_mut().filter(|surface| surface.closing) {
            surface.motion = None;
            surface.closing = false;
            surface.content_epoch = Uuid::new_v4();
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }
    fn schedule_drawer_enter_settle(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(surface) = self.surfaces.get_mut(&id) else {
            return;
        };
        if !surface.entering || surface.closing {
            return;
        }
        let epoch = surface.content_epoch;
        surface.motion = Some(cx.spawn(async move |owner, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(DRAWER_ENTER_DURATION_MS))
                .await;
            let _ = owner.update(cx, |owner, cx| {
                if let Some(surface) = owner.surfaces.get_mut(&id)
                    && surface.content_epoch == epoch
                    && surface.entering
                    && !surface.closing
                {
                    surface.entering = false;
                    surface.motion = None;
                    cx.notify();
                }
            });
        }));
    }
    pub(crate) fn drawer_content_motion(&self, id: Uuid) -> Option<(Uuid, bool, bool)> {
        self.surfaces.get(&id).and_then(|surface| {
            if !surface.entering && !surface.closing {
                return None;
            }
            Some((
                surface.content_epoch,
                surface.closing,
                surface.phase == Phase::Ready,
            ))
        })
    }
    pub(crate) fn adopt_tab_drag(&mut self, prepared: PreparedTabDrag, cx: &mut Context<Self>) {
        if let Some(surface) = self.surfaces.get_mut(&prepared.drag.basket) {
            surface.timer = None;
            surface.motion = None;
            if surface.closing {
                surface.closing = false;
                surface.content_epoch = Uuid::new_v4();
            }
        }
        self.tab_drag = Some(prepared.drag);
        self.cancel_drawer_content_exits(cx);
        tracing::info!(event="desktop_management.placement.started",correlation_id=%prepared.token,"desktop tab gesture dispatched");
        cx.notify();
    }
    fn finish_tab_drag(&mut self, result: &PlatformCommandResult, cx: &mut Context<Self>) {
        let Some(drag) = self.tab_drag.as_ref() else {
            return;
        };
        let reply = result
            .success
            .then(|| {
                result
                    .data
                    .as_deref()
                    .and_then(|data| serde_json::from_str::<DesktopTabMoveReply>(data).ok())
            })
            .flatten();
        if result.success
            && reply
                .as_ref()
                .is_none_or(|reply| !reply.is_for(&drag.command))
        {
            self.fail("标签移动回执尚未确认，请等待实际手势结束。", cx);
            return;
        }
        let drag = self.tab_drag.take().expect("current tab drag");
        tracing::info!(event="desktop_management.placement.completed",correlation_id=%drag.command.operation_id,is_resize=drag.is_resize,outcome=?reply.as_ref().map(|reply| reply.outcome),native_error_code=?result.native_error_code,"desktop drawer gesture returned");
        if drag.is_resize {
            let resized = reply
                .as_ref()
                .filter(|reply| reply.outcome == DesktopTabMoveOutcome::Changed)
                .and_then(|reply| reply.final_bounds)
                .filter(|rect| rect.is_valid())
                .and_then(|final_rect| {
                    let basket = self
                        .settings
                        .baskets
                        .iter()
                        .find(|basket| basket.id == drag.basket)?;
                    let scale = f64::from(drag.dpi.max(96)) / 96.0;
                    let panel_width = ((f64::from(final_rect.right - final_rect.left) / scale)
                        .round() as f32)
                        .clamp(280.0, 2560.0);
                    let panel_height = ((f64::from(final_rect.bottom - final_rect.top) / scale)
                        .round() as f32)
                        .clamp(240.0, 1600.0);
                    let cross_axis_moved = match basket.edge {
                        DesktopEdge::Left | DesktopEdge::Right => {
                            (drag.resize_edges & (RESIZE_EDGE_TOP | RESIZE_EDGE_BOTTOM)) != 0
                        }
                        DesktopEdge::Top | DesktopEdge::Bottom => {
                            (drag.resize_edges & (RESIZE_EDGE_LEFT | RESIZE_EDGE_RIGHT)) != 0
                        }
                    };
                    let anchor = if cross_axis_moved {
                        self.environment.as_ref().and_then(|env| {
                            placement::anchor_for_panel_rect(basket, final_rect, &env.displays)
                        })
                    } else {
                        None
                    };
                    Some((panel_width, panel_height, anchor))
                });
            if let Some((panel_width, panel_height, anchor)) = resized {
                self.edit(
                    Edit::Resize {
                        basket: drag.basket,
                        panel_width,
                        panel_height,
                        anchor,
                    },
                    drag.command.operation_id,
                    cx,
                );
            } else {
                self.restore_drawer_placement(drag.basket, cx);
            }
        } else {
            let saved = reply
                .as_ref()
                .filter(|reply| reply.outcome == DesktopTabMoveOutcome::Changed)
                .and_then(|reply| reply.final_bounds)
                .and_then(|final_rect| {
                    let xscale = f64::from(final_rect.right - final_rect.left)
                        / f64::from(drag.client.right - drag.client.left);
                    let yscale = f64::from(final_rect.bottom - final_rect.top)
                        / f64::from(drag.client.bottom - drag.client.top);
                    let tab = DesktopRect {
                        left: final_rect.left
                            + (f64::from(drag.tab.left - drag.client.left) * xscale).round() as i32,
                        top: final_rect.top
                            + (f64::from(drag.tab.top - drag.client.top) * yscale).round() as i32,
                        right: final_rect.left
                            + (f64::from(drag.tab.right - drag.client.left) * xscale).round()
                                as i32,
                        bottom: final_rect.top
                            + (f64::from(drag.tab.bottom - drag.client.top) * yscale).round()
                                as i32,
                    };
                    placement::snap_placement(
                        self.settings
                            .baskets
                            .iter()
                            .find(|basket| basket.id == drag.basket)?,
                        tab,
                        &self.environment.as_ref()?.displays,
                    )
                });
            if let Some(saved) = saved {
                self.edit(
                    Edit::Placement {
                        basket: drag.basket,
                        placement: saved,
                    },
                    drag.command.operation_id,
                    cx,
                );
            } else {
                self.restore_drawer_placement(drag.basket, cx);
            }
        }
        self.flush_pending_metadata_edits(cx);
        self.resume_drawer_retracts(cx);
        cx.notify();
    }
    pub(super) fn restore_drawer_placement(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if !self.settings.enabled || self.environment.is_none() {
            return;
        }
        let placements = placement::compute_placements(
            &self.settings.baskets,
            &self
                .environment
                .as_ref()
                .expect("current environment")
                .displays,
        );
        if let Some(placement) = placements.into_iter().find(|p| p.basket_id == id)
            && let Some(surface) = self.surfaces.get_mut(&id)
        {
            surface.placement = placement;
            self.prepare_drawer(id, false, cx);
        }
    }
}

fn client_bounds_command(
    hwnd: i64,
    operation_id: Uuid,
    session_id: Uuid,
    generation: u64,
    bounds: DesktopRect,
    topmost: bool,
) -> PlatformCommand {
    PlatformCommand::DesktopManagement(DesktopManagementCommand::ApplyClientBounds(
        nxtools_protocol::desktop_management::DesktopClientBoundsCommand {
            version: 1,
            operation_id,
            session_id,
            generation,
            source_window_handle: hwnd,
            source_process_id: std::process::id(),
            bounds,
            topmost,
        },
    ))
}
#[allow(
    clippy::too_many_arguments,
    reason = "verifies exact bounds command identity, geometry, Z-order and native facts"
)]
fn client_bounds_match(
    result: &PlatformCommandResult,
    operation_id: Uuid,
    session_id: Uuid,
    generation: u64,
    hwnd: i64,
    bounds: DesktopRect,
    topmost: bool,
    facts: (u32, bool),
) -> bool {
    let command = nxtools_protocol::desktop_management::DesktopClientBoundsCommand {
        version: 1,
        operation_id,
        session_id,
        generation,
        source_window_handle: hwnd,
        source_process_id: std::process::id(),
        bounds,
        topmost,
    };
    result
        .data
        .as_deref()
        .and_then(|data| {
            serde_json::from_str::<nxtools_protocol::desktop_management::DesktopClientBoundsReply>(
                data,
            )
            .ok()
        })
        .is_some_and(|reply| {
            reply.is_for(&command) && reply.dpi == facts.0 && reply.visible == facts.1
        })
}

#[cfg(test)]
mod tests;

fn create_drawer_surface(
    owner: gpui_kit::WeakEntity<DesktopManagementApplication>,
    placement: BasketPlacement,
    cx: &mut gpui_kit::App,
) -> Result<DrawerSurface, ()> {
    let id = placement.basket_id;
    let mut view = None;
    let mut hwnd = 0;
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                size(px(112.), px(32.)),
            ))),
            titlebar: None,
            kind: WindowKind::PopUp,
            show: false,
            focus: false,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            inactive_frame_interval: None,
            ..Default::default()
        },
        |window, cx| {
            window.set_window_title("NxTools.DesktopBasket");
            hwnd = crate::ui::native_window_handle(window).unwrap_or_default();
            #[cfg(test)]
            if hwnd == 0 {
                static NEXT_HWND: std::sync::atomic::AtomicI64 =
                    std::sync::atomic::AtomicI64::new(1000);
                hwnd = NEXT_HWND.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            let content = cx.new(|cx| DrawerView::new(owner, id, window, cx));
            view = Some(content.clone());
            cx.new(|cx| crate::ui::popup_surface::root(content, window, cx))
        },
    );
    match (opened, view) {
        (Ok(window), Some(view)) if hwnd != 0 => {
            let window: AnyWindowHandle = window.into();
            #[cfg(test)]
            runtime::set_test_window_handle(window, hwnd, cx);
            Ok(DrawerSurface {
                window,
                view,
                hwnd,
                placement,
                expanded: false,
                sticky: false,
                pinned: false,
                hovered: false,
                drag_over: false,
                explicit: false,
                pending_focus: None,
                no_activate_applied: None,
                topmost_applied: None,
                opened_at: None,
                origin: None,
                epoch: Uuid::new_v4(),
                phase: Phase::Hidden,
                pending: None,
                bounds_generation: 0,
                content_epoch: Uuid::new_v4(),
                entering: false,
                closing: false,
                motion: None,
                visible: false,
                timer: None,
                timer_epoch: Uuid::new_v4(),
            })
        }
        (Ok(window), _) => {
            let _ = window.update(cx, |_, window, _| window.remove_window());
            Err(())
        }
        _ => Err(()),
    }
}
