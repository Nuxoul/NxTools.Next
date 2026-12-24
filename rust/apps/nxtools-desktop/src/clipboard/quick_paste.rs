//! Hold-to-scroll Quick Paste overlay session controller and global number-key paste helper.

use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::{
    AnyWindowHandle, Bounds, Context, Entity, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowKind, WindowOptions, point, prelude::*, px, size,
};
use nxtools_clipboard::{
    CleanupRuleCondition, CleanupRuleField, CleanupRuleOp, CleanupRuleSpec, CleanupRuleTimeUnit,
    ClipboardAction, ClipboardItem, ClipboardKind,
};
use nxtools_core::{
    CleanupField, CleanupOp, CleanupTimeUnit, ClipboardCleanupRule, ClipboardPreviewTrigger,
};
use nxtools_protocol::{
    ClipboardNumberKeyEvent, ClipboardQuickPasteAction, ClipboardQuickPasteEvent,
    CursorMonitorSnapshot, ForegroundContext, PlatformCommand, SetWindowBoundsCommand,
    SetWindowNoActivateCommand, SetWindowOpacityCommand, SetWindowTopmostCommand,
    SetWindowVisibilityCommand, window_material::MaterialSurface,
};
use tracing::{info, warn};

use super::{
    ClipboardApplication, PreviewCandidate, SuppressedWritePayload, command_for_action,
    native_window_handle,
};
use crate::ui::image_release::drop_images_deferred;
use crate::ui::materials::decode_thumbnail;
use crate::ui::quick_paste::{
    QUICK_PASTE_CANCEL_HEIGHT, QUICK_PASTE_HEADER_HEIGHT, QUICK_PASTE_THUMB_WIDTH,
    QuickPasteContent, QuickPasteOverlayView, QuickPasteThumbnails, quick_paste_logical_height,
};

const QUICK_PASTE_MATERIAL_TIMEOUT: Duration = Duration::from_millis(200);
const QUICK_PASTE_CURSOR_GAP_X: f32 = 10.0;
const QUICK_PASTE_CURSOR_GAP_Y: f32 = 8.0;
/// Opacity while the pointer is away from the overlay, so the text beneath stays readable.
const QUICK_PASTE_DIMMED_PERCENT: u8 = 25;
const QUICK_PASTE_PREVIEW_DELAY: Duration = Duration::from_millis(200);
/// The native drag takes over the pressed button before its source window disappears.
const QUICK_PASTE_DRAG_HIDE_DELAY: Duration = Duration::from_millis(250);
/// Lets the native hide finish before the thumbnails go, so no row flashes its fallback icon.
const QUICK_PASTE_RELEASE_DELAY: Duration = Duration::from_millis(300);
const QUICK_PASTE_THUMBNAIL_BATCH: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum QuickPasteTab {
    #[default]
    History,
    Favorites,
}

impl QuickPasteTab {
    pub(crate) fn toggle(self) -> Self {
        match self {
            Self::History => Self::Favorites,
            Self::Favorites => Self::History,
        }
    }
}

/// Slot 0 (`Cancel`) is the default safe resting selection so accidentally releasing the
/// modifier key or peeking at history never triggers an unintended paste.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum QuickPasteSelection {
    #[default]
    Cancel,
    Item(usize),
}

impl QuickPasteSelection {
    pub(crate) fn step(self, delta: isize, item_count: usize) -> Self {
        if item_count == 0 {
            return Self::Cancel;
        }
        let total_slots = (item_count + 1) as isize;
        let current_slot = match self {
            Self::Cancel => 0,
            Self::Item(index) => (index + 1).min(item_count) as isize,
        };
        let next_slot = (current_slot + delta).rem_euclid(total_slots) as usize;
        if next_slot == 0 {
            Self::Cancel
        } else {
            Self::Item(next_slot - 1)
        }
    }

    pub(crate) fn clamp(self, item_count: usize) -> Self {
        match self {
            Self::Cancel => Self::Cancel,
            Self::Item(index) if index < item_count => Self::Item(index),
            Self::Item(_) => Self::Cancel,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuickPasteCommit {
    Paste,
    /// Pastes the file path of an image; other records paste as usual.
    ImagePath,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct QuickPasteFrame {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
}

#[derive(Default)]
pub(crate) struct QuickPasteSession {
    pub(crate) active: bool,
    pub(crate) visible: bool,
    pub(crate) material_registered: bool,
    pub(crate) window: Option<AnyWindowHandle>,
    pub(crate) view: Option<Entity<QuickPasteOverlayView>>,
    pub(crate) native_hwnd: i64,
    pub(crate) tab: QuickPasteTab,
    pub(crate) items: Vec<ClipboardItem>,
    pub(crate) used_ids: HashSet<i64>,
    pub(crate) thumbnails: QuickPasteThumbnails,
    pub(crate) selection: QuickPasteSelection,
    pub(crate) target: Option<ForegroundContext>,
    pub(crate) cursor_x: i32,
    pub(crate) cursor_y: i32,
    pub(crate) cursor_dpi: u32,
    pub(crate) cursor_monitor: Option<CursorMonitorSnapshot>,
    pub(crate) last_frame: Option<QuickPasteFrame>,
    pub(crate) dimmed: bool,
    /// The image shown in the shared side preview on behalf of this overlay.
    pub(crate) preview_item_id: Option<i64>,
    pub(crate) generation: u64,
    pub(crate) correlation_id: uuid::Uuid,
    pub(crate) loading: bool,
    pub(crate) pending_steps: isize,
    pub(crate) pending_commit: Option<QuickPasteCommit>,
}

impl QuickPasteSession {
    fn next_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.generation
    }

    fn selected_item(&self) -> Option<&ClipboardItem> {
        match self.selection {
            QuickPasteSelection::Cancel => None,
            QuickPasteSelection::Item(index) => self.items.get(index),
        }
    }

    fn content(&self) -> QuickPasteContent {
        QuickPasteContent {
            tab: self.tab,
            items: self.items.clone(),
            used_ids: self.used_ids.clone(),
            thumbnails: Rc::clone(&self.thumbnails),
            selection: self.selection,
        }
    }
}

/// Computes physical device-pixel bounds anchored directly beside the pointer using quadrant
/// flipping (right -> left, aligned -> above) so the overlay stays adjacent to the cursor and
/// never spawns underneath the pointer when near screen edges.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_quick_paste_frame(
    cursor_x: i32,
    cursor_y: i32,
    logical_width: f32,
    items: &[ClipboardItem],
    dpi: u32,
    monitor: Option<CursorMonitorSnapshot>,
    last_origin: Option<(i32, i32)>,
    keep_last_position: bool,
) -> QuickPasteFrame {
    let effective_dpi = monitor.map_or(dpi, |m| m.dpi).max(96);
    let scale = (effective_dpi as f32) / 96.0;
    let (area_left, area_top, area_w, area_h) = match monitor {
        Some(m) => (
            m.work_left,
            m.work_top,
            m.work_width as i32,
            m.work_height as i32,
        ),
        None => (0, 0, 1920, 1040),
    };
    let work_height_dip = (area_h.max(240) as f32) / scale;
    let logical_height = quick_paste_logical_height(items).min((work_height_dip - 24.0).max(180.0));
    let width = (logical_width.clamp(280.0, 520.0) * scale).round() as i32;
    let height = (logical_height * scale).round() as i32;

    let area_right = area_left.saturating_add(area_w.max(width));
    let area_bottom = area_top.saturating_add(area_h.max(height));
    let max_x = (area_right - width).max(area_left);
    let max_y = (area_bottom - height).max(area_top);

    let (x, y) = if keep_last_position && let Some((lx, ly)) = last_origin {
        (lx.clamp(area_left, max_x), ly.clamp(area_top, max_y))
    } else {
        let gap_x = (QUICK_PASTE_CURSOR_GAP_X * scale).round() as i32;
        let gap_y = (QUICK_PASTE_CURSOR_GAP_Y * scale).round() as i32;
        // Horizontally: prefer strictly to the right of cursor; if that overflows, flip cleanly
        // to the left so the overlay hugs the cursor without landing underneath it.
        let right_x = cursor_x.saturating_add(gap_x);
        let left_x = cursor_x.saturating_sub(gap_x).saturating_sub(width);
        let desired_x = if right_x.saturating_add(width) <= area_right {
            right_x
        } else if left_x >= area_left {
            left_x
        } else {
            right_x
        };

        // Vertically: align the top Cancel slot with cursor eye-level; if the bottom overflows,
        // flip above the cursor rather than clamping across the pointer.
        let align_offset =
            ((QUICK_PASTE_HEADER_HEIGHT + QUICK_PASTE_CANCEL_HEIGHT * 0.5) * scale).round() as i32;
        let aligned_y = cursor_y.saturating_sub(align_offset);
        let above_y = cursor_y.saturating_sub(gap_y).saturating_sub(height);
        let desired_y = if aligned_y >= area_top && aligned_y.saturating_add(height) <= area_bottom
        {
            aligned_y
        } else if aligned_y.saturating_add(height) > area_bottom && above_y >= area_top {
            above_y
        } else {
            aligned_y
        };

        (
            desired_x.clamp(area_left, max_x),
            desired_y.clamp(area_top, max_y),
        )
    };

    QuickPasteFrame {
        x,
        y,
        width,
        height,
    }
}

pub(crate) fn cleanup_rule_to_spec(rule: &ClipboardCleanupRule) -> CleanupRuleSpec {
    CleanupRuleSpec {
        id: rule.id.clone(),
        name: rule.name.clone(),
        match_all: rule.match_all,
        conditions: rule
            .conditions
            .iter()
            .map(|cond| CleanupRuleCondition {
                field: match cond.field {
                    CleanupField::Kind => CleanupRuleField::Kind,
                    CleanupField::Time => CleanupRuleField::Time,
                    CleanupField::Text => CleanupRuleField::Text,
                    CleanupField::Note => CleanupRuleField::Note,
                    CleanupField::Source => CleanupRuleField::Source,
                    CleanupField::Pastes => CleanupRuleField::Pastes,
                    CleanupField::Tag => CleanupRuleField::Tag,
                },
                op: match cond.op {
                    CleanupOp::Is => CleanupRuleOp::Is,
                    CleanupOp::IsNot => CleanupRuleOp::IsNot,
                    CleanupOp::Before => CleanupRuleOp::Before,
                    CleanupOp::After => CleanupRuleOp::After,
                    CleanupOp::Contains => CleanupRuleOp::Contains,
                    CleanupOp::NotContains => CleanupRuleOp::NotContains,
                    CleanupOp::Regex => CleanupRuleOp::Regex,
                    CleanupOp::GreaterThan => CleanupRuleOp::GreaterThan,
                    CleanupOp::LessThan => CleanupRuleOp::LessThan,
                    CleanupOp::In => CleanupRuleOp::In,
                    CleanupOp::NotIn => CleanupRuleOp::NotIn,
                },
                value: cond.value.clone(),
                unit: cond.unit.map(|unit| match unit {
                    CleanupTimeUnit::Hours => CleanupRuleTimeUnit::Hours,
                    CleanupTimeUnit::Days => CleanupRuleTimeUnit::Days,
                    CleanupTimeUnit::Months => CleanupRuleTimeUnit::Months,
                }),
            })
            .collect(),
        keep_pinned: rule.keep_pinned,
        keep_favorites: rule.keep_favorites,
        keep_tagged: rule.keep_tagged,
        keep_noted: rule.keep_noted,
    }
}

impl ClipboardApplication {
    pub(crate) fn handle_quick_paste_event(
        &mut self,
        event: ClipboardQuickPasteEvent,
        cx: &mut Context<Self>,
    ) {
        if !self.admits_feature_event(event.requested_at_unix_ms)
            || !self.config.clipboard.enabled
            || !self.config.clipboard.quick_paste.enabled
            || self.management_operation_active
            || self.clipboard_hotkey_recording_active()
        {
            return;
        }
        match event.action {
            ClipboardQuickPasteAction::Open => {
                let correlation_id = event.correlation_id.unwrap_or_else(uuid::Uuid::new_v4);
                self.quick_paste.active = true;
                self.quick_paste.tab = QuickPasteTab::History;
                self.quick_paste.items.clear();
                self.quick_paste.selection = QuickPasteSelection::Cancel;
                self.quick_paste.loading = true;
                self.quick_paste.pending_steps = 0;
                self.quick_paste.pending_commit = None;
                self.quick_paste.target = Some(event.target.clone());
                self.quick_paste.cursor_x = event.cursor_x;
                self.quick_paste.cursor_y = event.cursor_y;
                self.quick_paste.cursor_dpi = event.cursor_monitor_dpi.max(96);
                self.quick_paste.cursor_monitor = event.cursor_monitor;
                self.quick_paste.correlation_id = correlation_id;
                info!(
                    event = "clipboard.quick_paste.opened",
                    %correlation_id,
                    cursor_x = event.cursor_x,
                    cursor_y = event.cursor_y,
                    target_process = %event.target.process_name
                );
                self.reload_quick_paste_items(cx);
            }
            ClipboardQuickPasteAction::StepNext => {
                self.quick_paste_step(1, cx);
            }
            ClipboardQuickPasteAction::StepPrevious => {
                self.quick_paste_step(-1, cx);
            }
            ClipboardQuickPasteAction::SwitchTab => {
                if !self.quick_paste.active {
                    return;
                }
                let next_tab = self.quick_paste.tab.toggle();
                self.quick_paste_set_tab(next_tab, cx);
            }
            ClipboardQuickPasteAction::Commit => {
                self.quick_paste_commit(QuickPasteCommit::Paste, cx);
            }
            ClipboardQuickPasteAction::CommitImagePath => {
                self.quick_paste_commit(QuickPasteCommit::ImagePath, cx);
            }
            ClipboardQuickPasteAction::Cancel => {
                self.hide_quick_paste("cancelled", cx);
            }
        }
    }

    pub(crate) fn quick_paste_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if !self.quick_paste.active || delta == 0 {
            return;
        }
        self.set_quick_paste_dimmed(false);
        if self.quick_paste.loading {
            self.quick_paste.pending_steps = self.quick_paste.pending_steps.saturating_add(delta);
            return;
        }
        let next = self
            .quick_paste
            .selection
            .step(delta, self.quick_paste.items.len());
        self.apply_quick_paste_selection(next, cx);
    }

    fn apply_quick_paste_selection(
        &mut self,
        selection: QuickPasteSelection,
        cx: &mut Context<Self>,
    ) {
        if self.quick_paste.selection != selection {
            self.quick_paste.selection = selection;
            self.push_quick_paste_view(cx);
        }
        self.sync_quick_paste_preview(cx);
    }

    pub(crate) fn quick_paste_set_tab(&mut self, tab: QuickPasteTab, cx: &mut Context<Self>) {
        if !self.quick_paste.active {
            return;
        }
        self.set_quick_paste_dimmed(false);
        self.quick_paste.tab = tab;
        self.quick_paste.items.clear();
        self.quick_paste.selection = QuickPasteSelection::Cancel;
        self.quick_paste.loading = true;
        self.quick_paste.pending_steps = 0;
        self.quick_paste.pending_commit = None;
        self.reload_quick_paste_items(cx);
    }

    pub(crate) fn quick_paste_select(
        &mut self,
        selection: QuickPasteSelection,
        cx: &mut Context<Self>,
    ) {
        if !self.quick_paste.active {
            return;
        }
        let clamped = selection.clamp(self.quick_paste.items.len());
        self.apply_quick_paste_selection(clamped, cx);
    }

    /// Follows the pointer entering or leaving the overlay window.
    pub(crate) fn quick_paste_pointer_changed(&mut self, inside: bool, cx: &mut Context<Self>) {
        if !self.quick_paste.active || !self.quick_paste.visible {
            return;
        }
        self.set_quick_paste_dimmed(!inside);
        self.sync_quick_paste_preview(cx);
    }

    fn set_quick_paste_dimmed(&mut self, dimmed: bool) {
        if self.quick_paste.dimmed == dimmed || self.quick_paste.native_hwnd == 0 {
            return;
        }
        self.quick_paste.dimmed = dimmed;
        let _ = self
            .platform
            .send_command(PlatformCommand::SetWindowOpacity(SetWindowOpacityCommand {
                window_handle: self.quick_paste.native_hwnd,
                percent: if dimmed {
                    QUICK_PASTE_DIMMED_PERCENT
                } else {
                    100
                },
            }));
    }

    /// Shows the selected image in the shared side preview and withdraws the previous one.
    fn sync_quick_paste_preview(&mut self, cx: &mut Context<Self>) {
        let session = &self.quick_paste;
        let wanted = (session.active
            && session.visible
            && !session.dimmed
            && self.config.clipboard.preview_trigger != ClipboardPreviewTrigger::Off)
            .then(|| session.selected_item())
            .flatten()
            .filter(|item| item.kind == ClipboardKind::Image)
            .cloned();
        if wanted.as_ref().map(|item| item.id) == session.preview_item_id {
            return;
        }
        if self.quick_paste.preview_item_id.take().is_some() {
            self.dismiss_preview(cx);
        }
        let (Some(item), Some(frame)) = (wanted, self.quick_paste.last_frame) else {
            return;
        };
        self.quick_paste.preview_item_id = Some(item.id);
        let scale = self.quick_paste_scale();
        let candidate = PreviewCandidate {
            item,
            panel_bounds: Bounds::new(
                point(px(frame.x as f32 / scale), px(frame.y as f32 / scale)),
                size(
                    px(frame.width as f32 / scale),
                    px(frame.height as f32 / scale),
                ),
            ),
            pointer_position: point(
                px(self.quick_paste.cursor_x as f32 / scale),
                px(self.quick_paste.cursor_y as f32 / scale),
            ),
            panel_scale_factor: scale,
        };
        let correlation_id = self.quick_paste.correlation_id;
        self.request_preview(candidate, correlation_id, QUICK_PASTE_PREVIEW_DELAY, cx);
    }

    fn quick_paste_scale(&self) -> f32 {
        let dpi = self
            .quick_paste
            .cursor_monitor
            .map_or(self.quick_paste.cursor_dpi, |monitor| monitor.dpi);
        dpi.max(96) as f32 / 96.0
    }

    /// Hands the pressed row to a native drag. The session ends here, so releasing the modifier
    /// during the drag does not paste as well.
    pub(crate) fn begin_quick_paste_drag(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.quick_paste.active || self.quick_paste.native_hwnd == 0 {
            return;
        }
        let Some(item_id) = self.quick_paste.items.get(index).map(|item| item.id) else {
            return;
        };
        self.quick_paste.active = false;
        let generation = self.quick_paste.next_generation();
        self.sync_quick_paste_preview(cx);
        self.begin_clipboard_drag(item_id, self.quick_paste.native_hwnd, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(QUICK_PASTE_DRAG_HIDE_DELAY)
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.quick_paste.generation == generation {
                    app.hide_quick_paste("dragged_out", cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn quick_paste_cancel_now(&mut self, cx: &mut Context<Self>) {
        self.hide_quick_paste("cancelled_by_slot_zero", cx);
    }

    pub(crate) fn quick_paste_commit(&mut self, commit: QuickPasteCommit, cx: &mut Context<Self>) {
        if !self.quick_paste.active {
            return;
        }
        if self.quick_paste.loading {
            self.quick_paste.pending_commit = Some(commit);
            return;
        }
        let QuickPasteSelection::Item(index) = self.quick_paste.selection else {
            self.hide_quick_paste("cancelled_at_slot_zero", cx);
            return;
        };
        let selected = self.quick_paste.items.get(index).cloned();
        let action = match &selected {
            Some(item)
                if commit == QuickPasteCommit::ImagePath && item.kind == ClipboardKind::Image =>
            {
                ClipboardAction::PlainText
            }
            _ => ClipboardAction::OriginalPaste,
        };
        let target = self
            .quick_paste
            .target
            .clone()
            .or_else(|| self.last_external_foreground.clone());
        let correlation_id = self.quick_paste.correlation_id;
        self.hide_quick_paste("committed", cx);

        let (Some(item), Some(target)) = (selected, target) else {
            return;
        };
        if target.window_handle == 0 {
            return;
        }
        info!(
            event = "clipboard.quick_paste.committed",
            %correlation_id,
            item_id = item.id,
            ?action
        );
        self.paste_single_item_direct(item, target, action, correlation_id, cx);
    }

    pub(crate) fn hide_quick_paste(&mut self, reason: &'static str, cx: &mut Context<Self>) {
        let generation = self.quick_paste.next_generation();
        self.quick_paste.active = false;
        self.quick_paste.loading = false;
        self.quick_paste.pending_steps = 0;
        self.quick_paste.pending_commit = None;
        self.quick_paste.selection = QuickPasteSelection::Cancel;
        self.sync_quick_paste_preview(cx);
        if self.quick_paste.visible {
            self.quick_paste.visible = false;
            let native = self.quick_paste.native_hwnd;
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
                event = "clipboard.quick_paste.hidden",
                generation,
                reason,
                window_handle = native
            );
            self.set_quick_paste_dimmed(false);
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(QUICK_PASTE_RELEASE_DELAY)
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if app.quick_paste.generation == generation {
                        app.release_quick_paste_thumbnails(cx);
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn release_quick_paste_thumbnails(&mut self, cx: &mut Context<Self>) {
        let thumbnails = std::mem::take(&mut self.quick_paste.thumbnails);
        if thumbnails.is_empty() {
            return;
        }
        self.push_quick_paste_view(cx);
        drop_images_deferred(thumbnails.values().cloned().collect(), cx);
    }

    /// Fills in the image rows after the overlay is on screen; decoding never delays it.
    fn load_quick_paste_thumbnails(&mut self, cx: &mut Context<Self>) {
        let missing: Vec<PathBuf> = self
            .quick_paste
            .items
            .iter()
            .filter(|item| item.kind == ClipboardKind::Image && !item.image_path.is_empty())
            .map(|item| PathBuf::from(&item.image_path))
            .filter(|path| !self.quick_paste.thumbnails.contains_key(path))
            .collect();
        if missing.is_empty() {
            return;
        }
        let generation = self.quick_paste.generation;
        let side = (QUICK_PASTE_THUMB_WIDTH * self.quick_paste_scale()).ceil() as u32;
        let worker = self.history_worker.clone();
        cx.spawn(async move |this, cx| {
            for batch in missing.chunks(QUICK_PASTE_THUMBNAIL_BATCH) {
                let Ok(derived) = worker.list_thumbnails_async(batch.to_vec()).await else {
                    return;
                };
                let images = cx
                    .background_executor()
                    .spawn(async move {
                        derived
                            .into_iter()
                            .filter_map(|(path, file)| {
                                let image = decode_thumbnail(&file?, side)?;
                                Some((path, image))
                            })
                            .collect::<Vec<_>>()
                    })
                    .await;
                let current = this
                    .update(cx, |app, cx| {
                        if app.quick_paste.generation != generation {
                            return false;
                        }
                        Rc::make_mut(&mut app.quick_paste.thumbnails).extend(images);
                        app.push_quick_paste_view(cx);
                        true
                    })
                    .unwrap_or(false);
                if !current {
                    return;
                }
            }
        })
        .detach();
    }

    fn reload_quick_paste_items(&mut self, cx: &mut Context<Self>) {
        let generation = self.quick_paste.next_generation();
        let favorites_only = self.quick_paste.tab == QuickPasteTab::Favorites;
        let limit = usize::from(self.config.clipboard.quick_paste.visible_items).clamp(3, 12);
        let worker = self.history_worker.clone();
        let owner = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let (items, used_ids) = worker
                .quick_paste_items_async(favorites_only, limit)
                .await
                .unwrap_or_default();
            let _ = owner.update(cx, |app, cx| {
                if !app.quick_paste.active || app.quick_paste.generation != generation {
                    return;
                }
                app.quick_paste.loading = false;
                app.quick_paste.items = items;
                app.quick_paste.used_ids = used_ids;
                let steps = std::mem::take(&mut app.quick_paste.pending_steps);
                let pending_commit = app.quick_paste.pending_commit.take();
                app.quick_paste.selection =
                    QuickPasteSelection::Cancel.step(steps, app.quick_paste.items.len());
                if let Some(commit) = pending_commit {
                    app.quick_paste_commit(commit, cx);
                } else {
                    app.present_quick_paste_window(cx);
                    app.load_quick_paste_thumbnails(cx);
                }
            });
        })
        .detach();
    }

    fn present_quick_paste_window(&mut self, cx: &mut Context<Self>) {
        let settings = &self.config.clipboard.quick_paste;
        let frame = compute_quick_paste_frame(
            self.quick_paste.cursor_x,
            self.quick_paste.cursor_y,
            f32::from(settings.window_width),
            &self.quick_paste.items,
            self.quick_paste.cursor_dpi,
            self.quick_paste.cursor_monitor,
            self.quick_paste.last_frame.map(|frame| (frame.x, frame.y)),
            settings.keep_last_position,
        );
        self.quick_paste.last_frame = Some(frame);
        self.ensure_quick_paste_window(frame, cx);
        self.push_quick_paste_view(cx);

        let native = self.quick_paste.native_hwnd;
        let Some(window_handle) = self.quick_paste.window else {
            return;
        };
        if native == 0 {
            return;
        }
        self.apply_quick_paste_native_geometry(native, frame);

        if !self.quick_paste.material_registered {
            self.quick_paste.material_registered = true;
            let generation = self.quick_paste.generation;
            let platform = self.platform.clone();
            let owner = cx.entity().downgrade();
            cx.defer(move |cx| {
                crate::ui::material::runtime::when_ready(
                    window_handle,
                    platform,
                    MaterialSurface::Transient,
                    QUICK_PASTE_MATERIAL_TIMEOUT,
                    move |material_result, cx| {
                        let _ = owner.update(cx, |app, cx| {
                            app.reveal_quick_paste_after_material(
                                generation,
                                window_handle,
                                frame,
                                material_result,
                                cx,
                            );
                        });
                    },
                    cx,
                );
            });
            return;
        }

        self.reveal_quick_paste_window(native, cx);
    }

    fn reveal_quick_paste_window(&mut self, native: i64, cx: &mut Context<Self>) {
        if !self.quick_paste.visible {
            self.quick_paste.visible = true;
            let _ = self
                .platform
                .send_command(PlatformCommand::SetWindowVisibility(
                    SetWindowVisibilityCommand {
                        window_handle: native,
                        visible: true,
                    },
                ));
        }
        self.sync_quick_paste_preview(cx);
    }

    fn apply_quick_paste_native_geometry(&self, native: i64, frame: QuickPasteFrame) {
        let _ = self
            .platform
            .send_command(PlatformCommand::SetWindowNoActivate(
                SetWindowNoActivateCommand {
                    window_handle: native,
                    enabled: true,
                },
            ));
        let _ = self
            .platform
            .send_command(PlatformCommand::SetWindowTopmost(SetWindowTopmostCommand {
                window_handle: native,
                enabled: true,
            }));
        if let Err(error) =
            self.platform
                .send_command(PlatformCommand::SetWindowBounds(SetWindowBoundsCommand {
                    window_handle: native,
                    x: frame.x,
                    y: frame.y,
                    width: frame.width,
                    height: frame.height,
                }))
        {
            warn!(
                event = "clipboard.quick_paste.bounds_failed",
                window_handle = native,
                x = frame.x,
                y = frame.y,
                width = frame.width,
                height = frame.height,
                %error
            );
        }
    }

    fn reveal_quick_paste_after_material(
        &mut self,
        generation: u64,
        window_handle: AnyWindowHandle,
        frame: QuickPasteFrame,
        material_result: Result<(), &'static str>,
        cx: &mut Context<Self>,
    ) {
        if self.quick_paste.window != Some(window_handle) {
            return;
        }
        let native = self.quick_paste.native_hwnd;
        if let Err(reason) = material_result {
            warn!(
                event = "clipboard.quick_paste.material_fallback",
                window_handle = native,
                reason
            );
            crate::ui::material::runtime::watch(
                window_handle,
                self.platform.clone(),
                native,
                MaterialSurface::Transient,
                cx,
            );
        }
        if !self.quick_paste.active || self.quick_paste.generation != generation || native == 0 {
            return;
        }
        self.apply_quick_paste_native_geometry(native, frame);
        self.reveal_quick_paste_window(native, cx);
    }

    fn ensure_quick_paste_window(&mut self, frame: QuickPasteFrame, cx: &mut Context<Self>) {
        if let Some(existing) = self.quick_paste.window
            && !cx.windows().contains(&existing)
        {
            self.quick_paste.window = None;
            self.quick_paste.view = None;
            self.quick_paste.native_hwnd = 0;
            self.quick_paste.visible = false;
            self.quick_paste.dimmed = false;
            self.quick_paste.material_registered = false;
        }
        if self.quick_paste.window.is_some() && self.quick_paste.view.is_some() {
            return;
        }
        let effective_dpi = self
            .quick_paste
            .cursor_monitor
            .map_or(self.quick_paste.cursor_dpi, |m| m.dpi)
            .max(96);
        let placement = crate::ui::monitor_placement::cursor_monitor_placement(
            self.quick_paste.cursor_monitor,
            0,
            effective_dpi,
            cx,
        );
        let scale = placement.scale.max(1.0);
        let bounds = Bounds::new(
            point(px(frame.x as f32 / scale), px(frame.y as f32 / scale)),
            size(
                px(frame.width as f32 / scale),
                px(frame.height as f32 / scale),
            ),
        );
        let content = self.quick_paste.content();
        let application = cx.entity().downgrade();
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
                display_id: placement.display_id,
                window_background: WindowBackgroundAppearance::Transparent,
                app_id: Some("NxTools.QuickPasteOverlay".into()),
                window_min_size: Some(size(px(260.0), px(120.0))),
                window_decorations: Some(WindowDecorations::Client),
                app_owns_titlebar_drag: false,
                inactive_frame_interval: None,
                icon: None,
                tabbing_identifier: None,
                ..Default::default()
            },
            move |window, cx| {
                *opened_hwnd.borrow_mut() = native_window_handle(window).unwrap_or(0);
                let view = cx.new(|_| QuickPasteOverlayView::new(content, application));
                *opened_view.borrow_mut() = Some(view.clone());
                cx.new(|cx| crate::ui::popup_surface::root(view, window, cx))
            },
        );

        match result {
            Ok(handle) => {
                self.quick_paste.window = Some(handle.into());
                self.quick_paste.view = view_slot.borrow_mut().take();
                self.quick_paste.native_hwnd = *hwnd_slot.borrow();
                self.quick_paste.material_registered = false;
            }
            Err(error) => {
                warn!(%error, "failed to open quick paste overlay window");
            }
        }
    }

    fn push_quick_paste_view(&self, cx: &mut Context<Self>) {
        let Some(view) = self.quick_paste.view.clone() else {
            return;
        };
        let content = self.quick_paste.content();
        cx.defer(move |cx| {
            view.update(cx, |view, cx| view.set_content(content, cx));
        });
    }

    pub(crate) fn handle_global_number_key_event(
        &mut self,
        event: ClipboardNumberKeyEvent,
        cx: &mut Context<Self>,
    ) {
        if !self.admits_feature_event(event.requested_at_unix_ms)
            || !self.config.clipboard.enabled
            || self.config.clipboard.number_key_scope
                != nxtools_core::ClipboardNumberKeyScope::Global
            || self.management_operation_active
            || self.clipboard_hotkey_recording_active()
        {
            return;
        }
        let index = usize::from(event.index);
        if index >= 10 {
            return;
        }
        let target =
            if event.target.window_handle == 0 || event.target.process_id == std::process::id() {
                let Some(external) = self.last_external_foreground.clone() else {
                    return;
                };
                external
            } else {
                event.target
            };
        if target.window_handle == 0 {
            return;
        }
        let correlation_id = event.correlation_id.unwrap_or_else(uuid::Uuid::new_v4);
        if let Some(current) = self.popup.lifecycle.current().cloned() {
            let _ = current.window.update(cx, |_, window, app| {
                let _ = current.panel.update(app, |panel, cx| {
                    panel.close_with_reason(
                        window,
                        cx,
                        crate::popup_lifecycle::PopupCloseReason::PasteSuccess {
                            command_id: correlation_id,
                        },
                    );
                });
            });
        }
        let worker = self.history_worker.clone();
        let owner = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let (items, _) = worker
                .quick_paste_items_async(false, 10)
                .await
                .unwrap_or_default();
            let Some(item) = items.get(index).cloned() else {
                return;
            };
            let _ = owner.update(cx, |app, cx| {
                info!(
                    event = "clipboard.number_key.global_dispatched",
                    %correlation_id,
                    index = index + 1,
                    item_id = item.id
                );
                app.paste_single_item_direct(
                    item,
                    target,
                    ClipboardAction::OriginalPaste,
                    correlation_id,
                    cx,
                );
            });
        })
        .detach();
    }

    pub(crate) fn paste_single_item_direct(
        &mut self,
        item: ClipboardItem,
        target: ForegroundContext,
        action: ClipboardAction,
        correlation_id: uuid::Uuid,
        cx: &mut Context<Self>,
    ) {
        let worker = self.history_worker.clone();
        let owner = cx.entity().downgrade();
        let item_id = item.id;
        cx.spawn(async move |_, cx| {
            let native_formats = worker
                .native_formats_async(item_id)
                .await
                .unwrap_or_default();
            let _ = owner.update(cx, |app, cx| {
                let command = match command_for_action(&item, &target, action, native_formats) {
                    Ok(command) => command,
                    Err(error) => {
                        warn!(%error, %correlation_id, item_id, "direct clipboard paste failed");
                        return;
                    }
                };
                let command_id = uuid::Uuid::new_v4();
                let suppressed = SuppressedWritePayload::from_command(&command, &item);
                app.arm_action_capture_suppression(command_id, action, suppressed);
                if let Err(error) = app.platform.send_command_with_id_correlated(
                    command,
                    command_id,
                    correlation_id,
                ) {
                    if app
                        .capture_suppression
                        .as_ref()
                        .is_some_and(|s| s.command_id == Some(command_id))
                    {
                        app.capture_suppression = None;
                    }
                    warn!(%error, %correlation_id, item_id, "failed to dispatch direct paste");
                    return;
                }
                let worker_used = app.history_worker.clone();
                let used_at = nxtools_ipc::unix_time_ms();
                cx.spawn(async move |_, _| {
                    let _ = worker_used.mark_used_async(item_id, used_at).await;
                })
                .detach();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxtools_clipboard::CaptureSource;

    fn empty_source() -> CaptureSource {
        CaptureSource {
            window_handle: 0,
            process_id: 0,
            process_name: String::new(),
            window_title: String::new(),
            process_icon_path: String::new(),
        }
    }

    fn text_item(id: i64, text: &str) -> ClipboardItem {
        ClipboardItem {
            id,
            kind: ClipboardKind::Text,
            text: text.into(),
            image_path: String::new(),
            image_width: 0,
            image_height: 0,
            file_paths: Vec::new(),
            source: empty_source(),
            captured_at_unix_ms: 0,
            last_used_at_unix_ms: 0,
            copy_count: 1,
            is_favorite: false,
            is_pinned: false,
            deleted_at_unix_ms: None,
        }
    }

    fn image_item(id: i64) -> ClipboardItem {
        ClipboardItem {
            id,
            kind: ClipboardKind::Image,
            text: String::new(),
            image_path: "C:/sample.png".into(),
            image_width: 1920,
            image_height: 1080,
            file_paths: Vec::new(),
            source: empty_source(),
            captured_at_unix_ms: 0,
            last_used_at_unix_ms: 0,
            copy_count: 1,
            is_favorite: false,
            is_pinned: false,
            deleted_at_unix_ms: None,
        }
    }

    #[test]
    fn quick_paste_selection_starts_at_cancel_and_wraps_cleanly() {
        assert_eq!(QuickPasteSelection::default(), QuickPasteSelection::Cancel);
        assert_eq!(
            QuickPasteSelection::Cancel.step(1, 0),
            QuickPasteSelection::Cancel
        );
        assert_eq!(
            QuickPasteSelection::Cancel.step(1, 3),
            QuickPasteSelection::Item(0)
        );
        assert_eq!(
            QuickPasteSelection::Item(0).step(-1, 3),
            QuickPasteSelection::Cancel
        );
        assert_eq!(
            QuickPasteSelection::Cancel.step(-1, 3),
            QuickPasteSelection::Item(2)
        );
        assert_eq!(
            QuickPasteSelection::Item(2).step(1, 3),
            QuickPasteSelection::Cancel
        );
    }

    #[test]
    fn quick_paste_frame_flips_quadrants_beside_cursor_without_covering_pointer() {
        let monitor = CursorMonitorSnapshot {
            display_id: 1,
            work_left: 0,
            work_top: 0,
            work_width: 1920,
            work_height: 1040,
            dpi: 96,
        };
        let items = vec![
            text_item(1, "hello"),
            image_item(2),
            text_item(3, "world"),
            text_item(4, "#4f5fd8"),
        ];

        // Normal center-left cursor -> placed strictly to the right of cursor.
        let center =
            compute_quick_paste_frame(500, 400, 336.0, &items, 96, Some(monitor), None, false);
        assert!(center.x > 500, "expected popup right of cursor: {center:?}");
        assert!(center.x - 500 <= 16);
        assert!(center.y < 400 && center.y + center.height > 400);

        // Near right & bottom edges -> flips strictly left AND above cursor so pointer is never covered.
        let corner =
            compute_quick_paste_frame(1880, 990, 336.0, &items, 96, Some(monitor), None, false);
        assert!(
            corner.x + corner.width < 1880,
            "near right edge must flip left of cursor: {corner:?}"
        );
        assert!(
            corner.y + corner.height < 990,
            "near bottom edge must flip above cursor: {corner:?}"
        );
        assert!(corner.x >= 0 && corner.y >= 0);

        // Image rows allocate taller vertical height than pure-text lists of equal count.
        let pure_text = vec![
            text_item(1, "a"),
            text_item(2, "b"),
            text_item(3, "c"),
            text_item(4, "d"),
        ];
        let text_only =
            compute_quick_paste_frame(500, 400, 336.0, &pure_text, 96, Some(monitor), None, false);
        assert!(
            center.height > text_only.height,
            "image row must enlarge quick paste frame height: {center:?} vs {text_only:?}"
        );

        // Explicit keep_last_position still honors saved origin.
        let kept = compute_quick_paste_frame(
            100,
            100,
            336.0,
            &items,
            96,
            Some(monitor),
            Some((500, 400)),
            true,
        );
        assert_eq!((kept.x, kept.y), (500, 400));
    }

    #[gpui_kit::test]
    fn quick_paste_commit_on_cancel_slot_emits_zero_paste_commands_and_step_pastes_first_item(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("config.json");
        let mut config = nxtools_core::AppConfig::default();
        config.clipboard.quick_paste.enabled = true;
        config.save_to(&config_path).expect("seed config");
        let worker = crate::clipboard_worker::ClipboardCaptureWorkerHandle::spawn(
            dir.path().join("history.sqlite"),
            dir.path().join("images"),
            nxtools_clipboard::ClipboardRetentionPolicy {
                max_items: 100,
                retention_days: 0,
            },
            1000,
        )
        .expect("worker");
        let shutdown = worker.clone();
        let (platform, endpoint) = nxtools_ipc::platform_bridge(32);
        let _ = endpoint.open_connection_for_contract_test();
        let notifications =
            cx.update(|cx| cx.new(|_| crate::notifications::NotificationCenter::default()));
        let app = cx.update(|cx| {
            cx.new(|cx| {
                ClipboardApplication::new(
                    worker,
                    Rc::new(platform),
                    config,
                    config_path,
                    notifications,
                    cx,
                )
            })
        });
        while endpoint.try_receive_command_for_contract_test().is_ok() {}

        let drain_commands = || {
            let mut cmds = Vec::new();
            while let Ok(env) = endpoint.try_receive_command_for_contract_test() {
                if let nxtools_protocol::Message::PlatformCommand(cmd) = env.message {
                    cmds.push(cmd);
                }
            }
            cmds
        };

        let target = ForegroundContext {
            window_handle: 4242,
            focus_window_handle: 0,
            process_id: 9999,
            process_name: "notepad.exe".into(),
            window_title: "Untitled".into(),
        };

        // 1. Active session at default slot 0 (Cancel) -> Commit must close without pasting.
        app.update(cx, |app, cx| {
            app.quick_paste.active = true;
            app.quick_paste.loading = false;
            app.quick_paste.items = vec![text_item(1, "first-snippet"), text_item(2, "second")];
            app.quick_paste.selection = QuickPasteSelection::Cancel;
            app.quick_paste.target = Some(target.clone());
            app.quick_paste_commit(QuickPasteCommit::Paste, cx);
        });
        cx.run_until_parked();
        let cmds = drain_commands();
        assert!(
            !cmds.iter().any(|c| matches!(
                c,
                PlatformCommand::PasteText(_)
                    | PlatformCommand::PasteImage(_)
                    | PlatformCommand::PasteFiles(_)
                    | PlatformCommand::PasteNativeFormats(_)
            )),
            "committing at slot 0 cancel must never paste: {cmds:?}"
        );
        app.read_with(cx, |app, _| {
            assert!(!app.quick_paste.active);
            assert_eq!(app.quick_paste.selection, QuickPasteSelection::Cancel);
        });

        // 2. StepNext from slot 0 lands on Item(0), and Commit dispatches PasteText.
        app.update(cx, |app, cx| {
            app.quick_paste.active = true;
            app.quick_paste.loading = false;
            app.quick_paste.items = vec![text_item(1, "first-snippet"), text_item(2, "second")];
            app.quick_paste.selection = QuickPasteSelection::Cancel;
            app.quick_paste.target = Some(target.clone());
            app.quick_paste_step(1, cx);
            assert_eq!(app.quick_paste.selection, QuickPasteSelection::Item(0));
            app.quick_paste_commit(QuickPasteCommit::Paste, cx);
        });
        let mut cmds = Vec::new();
        for _ in 0..80 {
            cx.run_until_parked();
            cmds.extend(drain_commands());
            if cmds.iter().any(|c| matches!(
                c,
                PlatformCommand::PasteText(p) if p.text == "first-snippet" && p.paste_after_write
            )) {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(
            cmds.iter().any(|c| matches!(
                c,
                PlatformCommand::PasteText(p) if p.text == "first-snippet" && p.paste_after_write
            )),
            "committing after StepNext must paste first item: {cmds:?}"
        );

        // 3. Releasing with Shift held pastes the path of the selected image.
        app.update(cx, |app, cx| {
            app.quick_paste.active = true;
            app.quick_paste.loading = false;
            app.quick_paste.items = vec![image_item(3)];
            app.quick_paste.selection = QuickPasteSelection::Item(0);
            app.quick_paste.target = Some(target);
            app.quick_paste_commit(QuickPasteCommit::ImagePath, cx);
        });
        let mut cmds = Vec::new();
        let pasted_path = |cmds: &[PlatformCommand]| {
            cmds.iter().any(|c| {
                matches!(
                    c,
                    PlatformCommand::PasteText(p)
                        if p.text.contains("sample.png") && p.paste_after_write
                )
            })
        };
        for _ in 0..80 {
            cx.run_until_parked();
            cmds.extend(drain_commands());
            if pasted_path(&cmds) {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(
            pasted_path(&cmds),
            "Shift must paste the image path: {cmds:?}"
        );
        shutdown.shutdown().expect("stop worker");
    }
}
