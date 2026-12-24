//! Top-edge centered three-form paste queue capsule: placement math, spring motion, and
//! single reusable non-activating HWND lifecycle.

use std::time::{Duration, Instant};

use gpui_kit::{
    AnyWindowHandle, Bounds, Context, Entity, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowKind, WindowOptions, point, prelude::*, px, size,
};
use nxtools_protocol::{
    CursorMonitorSnapshot, PlatformCommand, SetWindowBoundsCommand, SetWindowNoActivateCommand,
    SetWindowTopmostCommand, SetWindowVisibilityCommand,
};
use tracing::{info, warn};

use super::paste_queue::{DEFAULT_COMPLETED_RETAIN_SECS, PasteQueueSnapshot, QueueStepDirection};
use super::{ClipboardApplication, native_window_handle};

pub(crate) const CAPSULE_HOVER_EXPAND_DELAY: Duration = Duration::from_millis(160);
pub(crate) const CAPSULE_ACTION_COMPACT_DURATION: Duration = Duration::from_millis(2_000);
pub(crate) const CAPSULE_LEAVE_COLLAPSE_DELAY: Duration = Duration::from_millis(550);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CapsuleForm {
    #[default]
    Minimal,
    Compact,
    Expanded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CapsuleFrame {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
}

/// Compute logical DIP size for each capsule form.
pub(crate) fn capsule_logical_size(form: CapsuleForm, snapshot: &PasteQueueSnapshot) -> (f32, f32) {
    let count = snapshot.len;
    match form {
        CapsuleForm::Minimal => {
            let extra_digits = count.max(1).ilog10() as f32;
            let has_marker = snapshot.loop_paste || snapshot.is_completed;
            (
                76.0 + 16.0 * extra_digits + if has_marker { 18.0 } else { 0.0 },
                28.0,
            )
        }
        CapsuleForm::Compact => (316.0, 44.0),
        CapsuleForm::Expanded => {
            let rows = count.clamp(3, 6) as f32;
            (376.0, 124.0 + rows * 38.0)
        }
    }
}

/// Place the capsule flush against the top edge of `work_area` (`(left, top, width, height)` in
/// physical device pixels), horizontally centered and clamped inside `work_area`.
pub(crate) fn place_capsule_top_center(
    work_area: (i32, i32, i32, i32),
    scale: f32,
    logical_width: f32,
    logical_height: f32,
) -> CapsuleFrame {
    let scale = scale.max(1.0);
    let area_x = work_area.0 as f32;
    let area_y = work_area.1 as f32;
    let area_w = (work_area.2.max(1)) as f32;
    let area_h = (work_area.3.max(1)) as f32;

    let gap = (10.0 * scale).round().min(area_w / 4.0).min(area_h / 4.0);
    let width = (logical_width * scale)
        .round()
        .clamp(1.0, (area_w - gap * 2.0).max(1.0));
    let height = (logical_height * scale)
        .round()
        .clamp(1.0, (area_h - gap).max(1.0));
    let x = (area_x + (area_w - width) / 2.0).round();
    let y = area_y.round();
    CapsuleFrame {
        x: x as i32,
        y: y as i32,
        width: width as i32,
        height: height as i32,
    }
}

#[derive(Clone, Copy, Debug)]
struct AxisSpring {
    position: f32,
    velocity: f32,
}

impl AxisSpring {
    fn step(&mut self, target: f32, dt: f32) -> bool {
        const STIFFNESS: f32 = 820.0;
        const DAMPING: f32 = 44.0;
        let force = -STIFFNESS * (self.position - target) - DAMPING * self.velocity;
        self.velocity += force * dt;
        self.position += self.velocity * dt;
        if (self.position - target).abs() < 0.15 && self.velocity.abs() < 6.0 {
            self.position = target;
            self.velocity = 0.0;
            true
        } else {
            false
        }
    }
}

/// Critically damped two-axis spring preserving velocity across mid-flight form reversals.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CapsuleSpringMotion {
    width: AxisSpring,
    height: AxisSpring,
}

impl CapsuleSpringMotion {
    pub(crate) fn new(initial: (f32, f32)) -> Self {
        Self {
            width: AxisSpring {
                position: initial.0,
                velocity: 0.0,
            },
            height: AxisSpring {
                position: initial.1,
                velocity: 0.0,
            },
        }
    }

    pub(crate) fn current(&self) -> (f32, f32) {
        (self.width.position, self.height.position)
    }

    pub(crate) fn snap(&mut self, target: (f32, f32)) {
        self.width = AxisSpring {
            position: target.0,
            velocity: 0.0,
        };
        self.height = AxisSpring {
            position: target.1,
            velocity: 0.0,
        };
    }

    pub(crate) fn advance(&mut self, target: (f32, f32), dt: f32) -> bool {
        let dt = dt.clamp(0.001, 0.04);
        let done_w = self.width.step(target.0, dt);
        let done_h = self.height.step(target.1, dt);
        done_w && done_h
    }
}

#[derive(Default)]
pub(crate) struct QueueCapsuleSession {
    pub(crate) window: Option<AnyWindowHandle>,
    pub(crate) view: Option<Entity<crate::ui::queue_capsule::PasteQueueCapsuleView>>,
    pub(crate) native_hwnd: i64,
    pub(crate) visible: bool,
    pub(crate) form: CapsuleForm,
    pub(crate) pinned: bool,
    pub(crate) editing: bool,
    pub(crate) dragging: bool,
    pub(crate) hovered: bool,
    pub(crate) manually_hidden: bool,
    pub(crate) generation: u64,
    pub(crate) hover_generation: u64,
    pub(crate) completed_clear_generation: u64,
    pub(crate) monitor: Option<CursorMonitorSnapshot>,
    pub(crate) motion: Option<CapsuleSpringMotion>,
}

impl QueueCapsuleSession {
    pub(crate) fn next_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.generation
    }

    pub(crate) fn next_hover_generation(&mut self) -> u64 {
        self.hover_generation = self.hover_generation.wrapping_add(1).max(1);
        self.hover_generation
    }

    pub(crate) fn next_completed_clear_generation(&mut self) -> u64 {
        self.completed_clear_generation = self.completed_clear_generation.wrapping_add(1).max(1);
        self.completed_clear_generation
    }
}

impl ClipboardApplication {
    pub(crate) fn sync_queue_capsule_after_update(
        &mut self,
        preferred_form: Option<CapsuleForm>,
        cx: &mut Context<Self>,
    ) {
        let snapshot = self.paste_queue.snapshot();
        if snapshot.len == 0
            || !self.config.clipboard.enabled
            || !self.config.clipboard.paste_queue.capsule_enabled
        {
            self.hide_queue_capsule("queue_empty", cx);
            return;
        }
        if self.queue_capsule.manually_hidden && preferred_form != Some(CapsuleForm::Expanded) {
            self.push_capsule_snapshot(cx);
            return;
        }
        self.queue_capsule.manually_hidden = false;

        let target_form = if let Some(explicit) = preferred_form {
            explicit
        } else if self.queue_capsule.form == CapsuleForm::Expanded
            || self.queue_capsule.pinned
            || self.queue_capsule.editing
        {
            CapsuleForm::Expanded
        } else {
            CapsuleForm::Compact
        };

        self.present_queue_capsule(target_form, cx);

        if target_form == CapsuleForm::Compact && !self.queue_capsule.pinned {
            self.schedule_capsule_collapse(CAPSULE_ACTION_COMPACT_DURATION, cx);
        }
        self.reconcile_completed_clear_timer(&snapshot, cx);
    }

    pub(crate) fn open_queue_capsule_expanded(&mut self, cx: &mut Context<Self>) {
        self.queue_capsule.manually_hidden = false;
        self.present_queue_capsule(CapsuleForm::Expanded, cx);
    }

    pub(crate) fn toggle_queue_capsule_expanded(&mut self, cx: &mut Context<Self>) {
        if self.queue_capsule.editing {
            return;
        }
        if self.queue_capsule.visible && self.queue_capsule.form == CapsuleForm::Expanded {
            self.collapse_queue_capsule_to_minimal(cx);
        } else {
            self.open_queue_capsule_expanded(cx);
        }
    }

    pub(crate) fn collapse_queue_capsule_to_minimal(&mut self, cx: &mut Context<Self>) {
        if self.paste_queue.is_empty() {
            self.hide_queue_capsule("collapse_empty", cx);
            return;
        }
        self.queue_capsule.editing = false;
        self.present_queue_capsule(CapsuleForm::Minimal, cx);
    }

    pub(crate) fn hide_queue_capsule(&mut self, reason: &'static str, cx: &mut Context<Self>) {
        let generation = self.queue_capsule.next_generation();
        self.queue_capsule.next_hover_generation();
        self.queue_capsule.visible = false;
        self.queue_capsule.editing = false;
        self.queue_capsule.dragging = false;
        self.queue_capsule.hovered = false;
        if reason == "user_close" {
            self.queue_capsule.manually_hidden = true;
        }
        let native = self.queue_capsule.native_hwnd;
        if native != 0 {
            let _ = self
                .platform
                .send_command(PlatformCommand::SetWindowVisibility(
                    SetWindowVisibilityCommand {
                        window_handle: native,
                        visible: false,
                    },
                ));
        }
        info!(
            event = "clipboard.queue.capsule_hidden",
            generation,
            reason,
            window_handle = native
        );
        cx.notify();
    }

    pub(crate) fn set_queue_capsule_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.queue_capsule.hovered = hovered;
        if !self.queue_capsule.visible
            || self.queue_capsule.form == CapsuleForm::Expanded
            || self.queue_capsule.pinned
            || self.queue_capsule.editing
        {
            return;
        }
        if hovered && self.queue_capsule.form == CapsuleForm::Minimal {
            let token = self.queue_capsule.next_hover_generation();
            cx.spawn(async move |owner, cx| {
                cx.background_executor()
                    .timer(CAPSULE_HOVER_EXPAND_DELAY)
                    .await;
                let _ = owner.update(cx, |owner, cx| {
                    if owner.queue_capsule.hover_generation == token
                        && owner.queue_capsule.hovered
                        && owner.queue_capsule.visible
                        && owner.queue_capsule.form == CapsuleForm::Minimal
                    {
                        owner.present_queue_capsule(CapsuleForm::Compact, cx);
                    }
                });
            })
            .detach();
        } else if !hovered && self.queue_capsule.form == CapsuleForm::Compact {
            self.schedule_capsule_collapse(CAPSULE_LEAVE_COLLAPSE_DELAY, cx);
        }
    }

    pub(crate) fn set_queue_capsule_pinned(&mut self, pinned: bool, cx: &mut Context<Self>) {
        self.queue_capsule.pinned = pinned;
        self.push_capsule_snapshot(cx);
        cx.notify();
    }

    pub(crate) fn set_queue_capsule_editing(&mut self, editing: bool, cx: &mut Context<Self>) {
        self.queue_capsule.editing = editing;
        let native = self.queue_capsule.native_hwnd;
        if native != 0 {
            let _ = self
                .platform
                .send_command(PlatformCommand::SetWindowNoActivate(
                    SetWindowNoActivateCommand {
                        window_handle: native,
                        enabled: !editing,
                    },
                ));
            if editing {
                let _ = self.platform.send_command(PlatformCommand::ActivateWindow(
                    nxtools_protocol::ActivateWindowCommand {
                        window_handle: native,
                    },
                ));
            }
        }
        if !editing {
            let snapshot = self.paste_queue.snapshot();
            self.reconcile_completed_clear_timer(&snapshot, cx);
        }
        cx.notify();
    }

    pub(crate) fn handle_queue_capsule_outside_click(&mut self, cx: &mut Context<Self>) {
        if !self.queue_capsule.visible
            || self.queue_capsule.form != CapsuleForm::Expanded
            || self.queue_capsule.pinned
            || self.queue_capsule.editing
            || self.queue_capsule.dragging
        {
            return;
        }
        self.collapse_queue_capsule_to_minimal(cx);
    }

    fn schedule_capsule_collapse(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let token = self.queue_capsule.next_hover_generation();
        cx.spawn(async move |owner, cx| {
            cx.background_executor().timer(delay).await;
            let _ = owner.update(cx, |owner, cx| {
                if owner.queue_capsule.hover_generation == token
                    && owner.queue_capsule.visible
                    && owner.queue_capsule.form == CapsuleForm::Compact
                    && !owner.queue_capsule.hovered
                    && !owner.queue_capsule.pinned
                    && !owner.queue_capsule.editing
                {
                    owner.present_queue_capsule(CapsuleForm::Minimal, cx);
                }
            });
        })
        .detach();
    }

    fn reconcile_completed_clear_timer(
        &mut self,
        snapshot: &PasteQueueSnapshot,
        cx: &mut Context<Self>,
    ) {
        let token = self.queue_capsule.next_completed_clear_generation();
        if !snapshot.is_completed || snapshot.keep_completed || self.queue_capsule.editing {
            return;
        }
        cx.spawn(async move |owner, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(DEFAULT_COMPLETED_RETAIN_SECS))
                .await;
            let _ = owner.update(cx, |owner, cx| {
                if owner.queue_capsule.completed_clear_generation == token
                    && owner.paste_queue.is_completed()
                    && !owner.paste_queue.options().retains_completed()
                    && !owner.queue_capsule.editing
                {
                    owner.clear_paste_queue(None, cx);
                }
            });
        })
        .detach();
    }

    fn present_queue_capsule(&mut self, form: CapsuleForm, cx: &mut Context<Self>) {
        let prev_form = self.queue_capsule.form;
        let generation = self.queue_capsule.next_generation();
        let snapshot = self.paste_queue.snapshot();
        let target_logical = capsule_logical_size(form, &snapshot);

        let placement = crate::ui::monitor_placement::owner_monitor_placement(
            self.queue_capsule.monitor,
            self.queue_capsule
                .window
                .or_else(|| self.popup.lifecycle.current().map(|popup| popup.window)),
            cx,
        );
        let scale = placement.scale;
        let device_work_area = placement.work_area.to_device_pixels(scale);
        let work_area = (
            i32::from(device_work_area.origin.x),
            i32::from(device_work_area.origin.y),
            i32::from(device_work_area.size.width),
            i32::from(device_work_area.size.height),
        );

        self.ensure_queue_capsule_window(form, target_logical, work_area, scale, cx);
        self.queue_capsule.form = form;
        self.push_capsule_snapshot(cx);

        let native = self.queue_capsule.native_hwnd;
        if native == 0 {
            return;
        }

        if !self.queue_capsule.visible {
            let _ = self
                .platform
                .send_command(PlatformCommand::SetWindowNoActivate(
                    SetWindowNoActivateCommand {
                        window_handle: native,
                        enabled: !self.queue_capsule.editing,
                    },
                ));
            let _ = self
                .platform
                .send_command(PlatformCommand::SetWindowTopmost(SetWindowTopmostCommand {
                    window_handle: native,
                    enabled: true,
                }));
        }

        let animate = crate::ui::motion::motion_allowed(cx)
            && self.queue_capsule.visible
            && prev_form != form;

        if animate {
            let motion = self
                .queue_capsule
                .motion
                .get_or_insert_with(|| CapsuleSpringMotion::new(target_logical));
            let _ = motion;
            self.drive_capsule_spring(
                generation,
                target_logical,
                work_area,
                scale,
                Instant::now(),
                cx,
            );
        } else {
            let mut motion = self
                .queue_capsule
                .motion
                .unwrap_or_else(|| CapsuleSpringMotion::new(target_logical));
            motion.snap(target_logical);
            self.queue_capsule.motion = Some(motion);
            let frame =
                place_capsule_top_center(work_area, scale, target_logical.0, target_logical.1);
            let _ = self.platform.send_command(PlatformCommand::SetWindowBounds(
                SetWindowBoundsCommand {
                    window_handle: native,
                    x: frame.x,
                    y: frame.y,
                    width: frame.width,
                    height: frame.height,
                },
            ));
        }

        if !self.queue_capsule.visible {
            self.queue_capsule.visible = true;
            let _ = self
                .platform
                .send_command(PlatformCommand::SetWindowVisibility(
                    SetWindowVisibilityCommand {
                        window_handle: native,
                        visible: true,
                    },
                ));
        }

        info!(
            event = "clipboard.queue.capsule_transition",
            generation,
            from_form = ?prev_form,
            to_form = ?form,
            queue_len = snapshot.len
        );
        cx.notify();
    }

    fn drive_capsule_spring(
        &mut self,
        generation: u64,
        target: (f32, f32),
        work_area: (i32, i32, i32, i32),
        scale: f32,
        last: Instant,
        cx: &mut Context<Self>,
    ) {
        let Some(window_handle) = self.queue_capsule.window else {
            return;
        };
        let owner = cx.entity().downgrade();
        let _ = window_handle.update(cx, |_, window, _| {
            window.on_next_frame(move |_, cx| {
                cx.defer(move |cx| {
                    let _ = owner.update(cx, |owner, cx| {
                        if owner.queue_capsule.generation != generation
                            || !owner.queue_capsule.visible
                        {
                            return;
                        }
                        let now = Instant::now();
                        let dt = now.duration_since(last).as_secs_f32();
                        let Some(mut motion) = owner.queue_capsule.motion else {
                            return;
                        };
                        let done = motion.advance(target, dt);
                        owner.queue_capsule.motion = Some(motion);
                        let (w, h) = motion.current();
                        let frame = place_capsule_top_center(work_area, scale, w, h);
                        let native = owner.queue_capsule.native_hwnd;
                        if native != 0 {
                            let _ = owner
                                .platform
                                .send_command(PlatformCommand::SetWindowBounds(
                                    SetWindowBoundsCommand {
                                        window_handle: native,
                                        x: frame.x,
                                        y: frame.y,
                                        width: frame.width,
                                        height: frame.height,
                                    },
                                ));
                        }
                        if !done {
                            owner.drive_capsule_spring(
                                generation, target, work_area, scale, now, cx,
                            );
                        }
                    });
                });
            });
            window.refresh();
        });
    }

    fn ensure_queue_capsule_window(
        &mut self,
        form: CapsuleForm,
        logical_size: (f32, f32),
        work_area: (i32, i32, i32, i32),
        scale: f32,
        cx: &mut Context<Self>,
    ) {
        if self.queue_capsule.window.is_some() && self.queue_capsule.view.is_some() {
            return;
        }
        let frame = place_capsule_top_center(work_area, scale, logical_size.0, logical_size.1);
        let bounds = Bounds::new(
            point(px(frame.x as f32 / scale), px(frame.y as f32 / scale)),
            size(
                px(frame.width as f32 / scale),
                px(frame.height as f32 / scale),
            ),
        );
        let application = cx.entity().downgrade();
        let snapshot = self.paste_queue.snapshot();
        let pinned = self.queue_capsule.pinned;
        let view_slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let hwnd_slot = std::rc::Rc::new(std::cell::RefCell::new(0_i64));
        let opened_view = std::rc::Rc::clone(&view_slot);
        let opened_hwnd = std::rc::Rc::clone(&hwnd_slot);

        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                focus: false,
                show: false,
                kind: WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                display_id: None,
                window_background: WindowBackgroundAppearance::Transparent,
                app_id: Some("NxTools.PasteQueueCapsule".into()),
                window_min_size: Some(size(px(48.0), px(24.0))),
                window_decorations: Some(WindowDecorations::Client),
                app_owns_titlebar_drag: false,
                inactive_frame_interval: None,
                icon: None,
                tabbing_identifier: None,
                ..Default::default()
            },
            move |window, cx| {
                *opened_hwnd.borrow_mut() = native_window_handle(window).unwrap_or(0);
                let view = cx.new(|cx| {
                    crate::ui::queue_capsule::PasteQueueCapsuleView::new(
                        form,
                        snapshot,
                        pinned,
                        application,
                        window,
                        cx,
                    )
                });
                *opened_view.borrow_mut() = Some(view.clone());
                cx.new(|cx| crate::ui::popup_surface::root(view, window, cx))
            },
        );

        match result {
            Ok(handle) => {
                self.queue_capsule.window = Some(handle.into());
                self.queue_capsule.view = view_slot.borrow_mut().take();
                self.queue_capsule.native_hwnd = *hwnd_slot.borrow();
                self.queue_capsule.motion = Some(CapsuleSpringMotion::new(logical_size));
            }
            Err(error) => {
                warn!(%error, "failed to open paste queue capsule window");
            }
        }
    }

    fn push_capsule_snapshot(&self, cx: &mut Context<Self>) {
        let Some(view) = self.queue_capsule.view.clone() else {
            return;
        };
        let form = self.queue_capsule.form;
        let pinned = self.queue_capsule.pinned;
        let snapshot = self.paste_queue.snapshot();
        cx.defer(move |cx| {
            view.update(cx, |view, cx| {
                view.sync_state(form, snapshot, pinned, cx);
            });
        });
    }

    /// Execute a directional queue paste step (`Next`, `Previous`, `Repeat`) against the captured
    /// foreground target (or current foreground when invoked via global hotkey / capsule click).
    pub(crate) fn execute_queue_step(
        &mut self,
        dir: QueueStepDirection,
        target: nxtools_protocol::ForegroundContext,
        action: nxtools_clipboard::ClipboardAction,
        panel: Option<gpui_kit::WeakEntity<crate::ui::ClipboardPanel>>,
        cx: &mut Context<Self>,
    ) {
        if !self.config.clipboard.enabled {
            if let Some(panel) = panel {
                let _ = panel.update(cx, |panel, cx| {
                    panel.set_operation_status_error("剪贴板历史功能已停用".into(), cx);
                });
            }
            return;
        }
        if self.pending_queue_paste.is_some() {
            return;
        }
        let Some((_, entry)) = self.paste_queue.target_entry(dir) else {
            if let Some(panel) = panel {
                let notice = if self.paste_queue.is_empty() {
                    "粘贴队列为空"
                } else {
                    "粘贴队列已全部完成"
                };
                let _ = panel.update(cx, |panel, cx| {
                    panel.set_operation_status_notice(notice.into(), cx);
                });
            }
            return;
        };
        if action != nxtools_clipboard::ClipboardAction::CopyOnly && target.window_handle == 0 {
            if let Some(panel) = panel {
                let _ = panel.update(cx, |panel, cx| {
                    panel.set_operation_status_error("原目标窗口已经不可用".into(), cx);
                });
            }
            return;
        }
        let uid = entry.uid;
        let entry_snapshot = entry.effective_item();
        let source_item_id = entry.source_item_id;
        let has_edited_plain_text = entry.edited_plain_text.is_some();
        let item_id_for_tracking = source_item_id.unwrap_or(entry_snapshot.id);
        let command_id = uuid::Uuid::new_v4();
        let remaining_before = self.paste_queue.snapshot().pending_len;
        self.pending_queue_paste = Some((command_id, item_id_for_tracking, action));
        self.pending_queue_step = Some((command_id, uid, dir));
        info!(
            event = "clipboard.paste_queue.paste_next.started",
            correlation_id = %command_id,
            item_id = item_id_for_tracking,
            uid,
            ?dir,
            remaining_before,
            ?action,
            "clipboard sequential paste step started"
        );

        let worker = self.history_worker.clone();
        let application = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let hydrated_with_formats = if let Some(item_id) = source_item_id
                && !has_edited_plain_text
            {
                match worker.active_item_async(item_id).await {
                    Ok(item)
                        if item.kind != nxtools_clipboard::ClipboardKind::Image
                            || (!item.image_path.trim().is_empty()
                                && std::path::Path::new(&item.image_path).is_file()) =>
                    {
                        let native_formats = worker
                            .native_formats_async(item_id)
                            .await
                            .unwrap_or_default();
                        Some((item, native_formats))
                    }
                    _ => None,
                }
            } else if entry_snapshot.kind != nxtools_clipboard::ClipboardKind::Image
                || (!entry_snapshot.image_path.trim().is_empty()
                    && std::path::Path::new(&entry_snapshot.image_path).is_file())
            {
                Some((entry_snapshot, Vec::new()))
            } else {
                None
            };

            let Some((hydrated, native_formats)) = hydrated_with_formats else {
                let _ = application.update(cx, |application, cx| {
                    if application
                        .pending_queue_step
                        .is_none_or(|(id, _, _)| id != command_id)
                    {
                        return;
                    }
                    application.pending_queue_paste = None;
                    application.pending_queue_step = None;
                    application.paste_queue.remove_uid(uid);
                    let remaining = application.paste_queue.snapshot().pending_len;
                    warn!(
                        event = "clipboard.paste_queue.paste_next.skipped_missing",
                        correlation_id = %command_id,
                        item_id = item_id_for_tracking,
                        uid,
                        remaining_after = remaining,
                        "dropped missing or purged clipboard item from sequential paste queue"
                    );
                    application.sync_panel_paste_queue(panel.clone(), cx);
                    application.sync_queue_capsule_after_update(None, cx);
                    if dir == QueueStepDirection::Next
                        && application
                            .paste_queue
                            .target_entry(QueueStepDirection::Next)
                            .is_some()
                    {
                        application.execute_queue_step(dir, target, action, panel, cx);
                    } else if let Some(panel) = panel {
                        let _ = panel.update(cx, |panel, cx| {
                            panel.set_operation_status_notice(
                                "队列中的条目已失效，队列已清空".into(),
                                cx,
                            );
                        });
                    }
                    cx.notify();
                });
                return;
            };

            let _ = application.update(cx, |application, cx| {
                if application
                    .pending_queue_step
                    .is_none_or(|(id, _, _)| id != command_id)
                {
                    return;
                }
                match application.send_clipboard_action_with_native_formats(
                    &hydrated,
                    &target,
                    action,
                    native_formats,
                    command_id,
                ) {
                    Ok(_) => {
                        if let Some(panel) = panel {
                            let _ = panel.update(cx, |panel, cx| {
                                panel.set_operation_status_notice("正在顺序粘贴…".into(), cx);
                            });
                        }
                    }
                    Err(error) => {
                        application.pending_queue_paste = None;
                        application.pending_queue_step = None;
                        warn!(
                            event = "clipboard.paste_queue.paste_next.completed",
                            correlation_id = %command_id,
                            item_id = item_id_for_tracking,
                            success = false,
                            reason = %error,
                            "clipboard sequential paste dispatch failed"
                        );
                        if let Some(panel) = panel {
                            let _ = panel.update(cx, |panel, cx| {
                                panel.set_operation_status_error(
                                    format!("顺序粘贴失败：{error}"),
                                    cx,
                                );
                            });
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn queue_move_entry(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if self.paste_queue.move_entry(from, to) {
            self.sync_panel_paste_queue(None, cx);
            self.push_capsule_snapshot(cx);
            cx.notify();
        }
    }

    pub(crate) fn queue_reverse_pending(&mut self, cx: &mut Context<Self>) {
        self.paste_queue.reverse_pending();
        self.sync_panel_paste_queue(None, cx);
        self.push_capsule_snapshot(cx);
        cx.notify();
    }

    pub(crate) fn queue_swap_next_two(&mut self, cx: &mut Context<Self>) {
        if self.paste_queue.swap_next_two() {
            self.sync_panel_paste_queue(None, cx);
            self.push_capsule_snapshot(cx);
            cx.notify();
        }
    }

    pub(crate) fn queue_reset_cursor(&mut self, cx: &mut Context<Self>) {
        self.paste_queue.reset_cursor();
        self.sync_panel_paste_queue(None, cx);
        self.push_capsule_snapshot(cx);
        cx.notify();
    }

    pub(crate) fn queue_toggle_loop(&mut self, cx: &mut Context<Self>) {
        self.paste_queue.toggle_loop_paste();
        self.sync_panel_paste_queue(None, cx);
        self.sync_queue_capsule_after_update(Some(self.queue_capsule.form), cx);
        cx.notify();
    }

    pub(crate) fn queue_remove_uid(&mut self, uid: u64, cx: &mut Context<Self>) {
        if self.paste_queue.remove_uid(uid) {
            self.sync_panel_paste_queue(None, cx);
            self.sync_queue_capsule_after_update(
                if self.paste_queue.is_empty() {
                    None
                } else {
                    Some(self.queue_capsule.form)
                },
                cx,
            );
            cx.notify();
        }
    }

    pub(crate) fn queue_edit_plain_text(&mut self, uid: u64, text: String, cx: &mut Context<Self>) {
        if self.paste_queue.edit_entry_plain_text(uid, text) {
            self.sync_panel_paste_queue(None, cx);
            self.push_capsule_snapshot(cx);
            cx.notify();
        }
    }

    pub(crate) fn queue_paste_uid_direct(&mut self, uid: u64, cx: &mut Context<Self>) {
        if !self.paste_queue.set_next_entry(uid) {
            return;
        }
        let Some(target) = self.last_external_foreground.clone() else {
            return;
        };
        self.execute_queue_step(
            QueueStepDirection::Next,
            target,
            nxtools_clipboard::ClipboardAction::OriginalPaste,
            None,
            cx,
        );
    }

    pub(crate) fn handle_clipboard_queue_hotkey(
        &mut self,
        event: nxtools_protocol::ClipboardQueueHotKeyEvent,
        cx: &mut Context<Self>,
    ) {
        if !self.admits_feature_event(event.requested_at_unix_ms)
            || self.management_operation_active
            || self.clipboard_hotkey_recording_active()
        {
            return;
        }
        if event.cursor_monitor.is_some() {
            self.queue_capsule.monitor = event.cursor_monitor;
        }
        if event.target.window_handle != 0 && event.target.process_id != std::process::id() {
            self.last_external_foreground = Some(event.target.clone());
        }
        match event.action {
            nxtools_protocol::ClipboardQueueHotKeyAction::CollectSelection => {
                self.collect_selection_into_queue(
                    event.target,
                    event.cursor_monitor,
                    event.correlation_id,
                    cx,
                );
            }
            nxtools_protocol::ClipboardQueueHotKeyAction::PasteNext => {
                self.execute_queue_step(
                    QueueStepDirection::Next,
                    event.target,
                    nxtools_clipboard::ClipboardAction::OriginalPaste,
                    None,
                    cx,
                );
            }
            nxtools_protocol::ClipboardQueueHotKeyAction::PastePrevious => {
                self.execute_queue_step(
                    QueueStepDirection::Previous,
                    event.target,
                    nxtools_clipboard::ClipboardAction::OriginalPaste,
                    None,
                    cx,
                );
            }
        }
    }

    fn collect_selection_into_queue(
        &mut self,
        target: nxtools_protocol::ForegroundContext,
        monitor: Option<CursorMonitorSnapshot>,
        correlation_id: Option<uuid::Uuid>,
        cx: &mut Context<Self>,
    ) {
        if target.window_handle == 0
            || target.process_id == 0
            || target.process_id == std::process::id()
            || is_terminal_process(&target.process_name)
        {
            info!(
                event = "clipboard.queue.collect_skipped",
                reason = "ineligible_target",
                process = %target.process_name
            );
            return;
        }
        let command_id = uuid::Uuid::new_v4();
        let started = Instant::now();
        let command = PlatformCommand::ReadSelectedText {
            target_window: target.window_handle as isize,
            focus_window: target.focus_window_handle as isize,
            target_process_id: target.process_id,
        };
        let queued = match correlation_id {
            Some(cid) => self
                .platform
                .send_command_with_id_correlated(command, command_id, cid),
            None => self.platform.send_command_with_id(command, command_id),
        };
        match queued {
            Ok(_) => {
                self.pending_queue_collect = Some((command_id, target, monitor, started));
                info!(
                    event = "clipboard.queue.collect_started",
                    correlation_id = %correlation_id.unwrap_or(command_id),
                    %command_id
                );
            }
            Err(error) => {
                warn!(
                    event = "clipboard.queue.collect_failed",
                    %command_id,
                    reason = %error
                );
            }
        }
        cx.notify();
    }

    pub(crate) fn finish_pending_queue_collect(
        &mut self,
        correlation_id: uuid::Uuid,
        result: &nxtools_protocol::PlatformCommandResult,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((pending_id, _, _, _)) = self.pending_queue_collect.as_ref() else {
            return false;
        };
        if *pending_id != correlation_id {
            return false;
        }
        let (_, target, monitor, started) = self
            .pending_queue_collect
            .take()
            .expect("matching queue collect must exist");
        let elapsed_ms = started.elapsed().as_millis();
        if !result.success {
            warn!(
                event = "clipboard.queue.collect_completed",
                %correlation_id,
                success = false,
                reason = result.error.as_deref().unwrap_or("unknown"),
                native_error_code = ?result.native_error_code,
                elapsed_ms
            );
            return true;
        }
        let text = result
            .data
            .as_deref()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
            .and_then(|val| {
                val.get("text")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned)
            })
            .unwrap_or_default();
        if text.is_empty() {
            info!(
                event = "clipboard.queue.collect_completed",
                %correlation_id,
                success = false,
                reason = "empty_selection",
                elapsed_ms
            );
            return true;
        }
        if monitor.is_some() {
            self.queue_capsule.monitor = monitor;
        }
        let now = nxtools_ipc::unix_time_ms();
        let item = nxtools_clipboard::ClipboardItem {
            id: 0,
            kind: nxtools_clipboard::ClipboardKind::Text,
            text,
            image_path: String::new(),
            image_width: 0,
            image_height: 0,
            file_paths: Vec::new(),
            source: nxtools_clipboard::CaptureSource {
                window_handle: target.window_handle,
                process_id: target.process_id,
                process_name: target.process_name,
                process_icon_path: String::new(),
                window_title: target.window_title,
            },
            captured_at_unix_ms: now,
            last_used_at_unix_ms: now,
            copy_count: 0,
            is_favorite: false,
            is_pinned: false,
            deleted_at_unix_ms: None,
        };
        let enqueued = self.paste_queue.enqueue_snapshot(item, None);
        info!(
            event = "clipboard.queue.collect_completed",
            %correlation_id,
            success = enqueued.is_ok(),
            queue_len = self.paste_queue.len(),
            elapsed_ms
        );
        if enqueued.is_ok() {
            self.sync_panel_paste_queue(None, cx);
            self.sync_queue_capsule_after_update(None, cx);
        }
        cx.notify();
        true
    }
}

fn is_terminal_process(process_name: &str) -> bool {
    let name = std::path::Path::new(process_name.trim())
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(process_name)
        .to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    matches!(
        name,
        "windowsterminal"
            | "openconsole"
            | "conhost"
            | "cmd"
            | "powershell"
            | "pwsh"
            | "wezterm-gui"
            | "alacritty"
            | "mintty"
            | "kitty"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capsule_placement_centers_flush_on_negative_secondary_monitor_and_clamps_small_areas() {
        let negative_area = (-1920, -300, 1920, 1080);
        let frame = place_capsule_top_center(negative_area, 1.5, 316.0, 44.0);
        assert_eq!(frame.y, -300);
        assert_eq!(frame.width, 474);
        assert_eq!(frame.height, 66);
        assert!(((frame.x + frame.width / 2) - (-960)).abs() <= 1);

        let small_area = (0, 40, 320, 260);
        let clamped = place_capsule_top_center(small_area, 2.0, 376.0, 360.0);
        assert!(clamped.width <= 320);
        assert!(clamped.height <= 260);
        assert_eq!(clamped.y, 40);
    }

    #[test]
    fn capsule_spring_preserves_velocity_on_mid_flight_reversal_and_settles() {
        let mut spring = CapsuleSpringMotion::new((100.0, 28.0));
        for _ in 0..4 {
            spring.advance((376.0, 352.0), 1.0 / 60.0);
        }
        let mid_w = spring.current().0;
        assert!(mid_w > 100.0 && mid_w < 376.0);

        // Reverse direction mid-flight: first tiny step keeps outward momentum before turning back.
        spring.advance((100.0, 28.0), 0.002);
        assert!(spring.current().0 > mid_w);

        let mut settled = false;
        for _ in 0..120 {
            if spring.advance((100.0, 28.0), 1.0 / 60.0) {
                settled = true;
                break;
            }
        }
        assert!(settled, "spring should settle cleanly to target");
        assert_eq!(spring.current(), (100.0, 28.0));
    }
}
