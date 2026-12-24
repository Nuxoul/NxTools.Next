//! Pinned in-place clipboard OCR image overlay with selectable text boxes.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::{
    Bounds, Context, Corners, FocusHandle, Focusable, MouseButton, ObjectFit, Pixels, Render,
    WeakEntity, Window, div, hsla, img, point, prelude::*, px, size,
};
use nxtools_ocr::OcrRecognition;

use crate::clipboard::ClipboardApplication;
use crate::theme::Theme;
use crate::ui::metrics::RADIUS_CONTROL;
use crate::ui::popup_surface;
use crate::ui::typography::{TEXT_META, active_ui_font_family};

const MIN_WINDOW_WIDTH: f32 = 380.0;
const MIN_IMAGE_AREA_HEIGHT: f32 = 120.0;
const BOTTOM_BAR_HEIGHT: f32 = 40.0;
const BORDER_INSET: f32 = 1.0;
const WORK_AREA_WIDTH_FRACTION: f32 = 0.85;
const WORK_AREA_HEIGHT_FRACTION: f32 = 0.82;
const HIT_PADDING_PX: f32 = 3.0;
const MARQUEE_DRAG_THRESHOLD_PX: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct OcrOverlayPlan {
    pub window_width: f32,
    pub window_height: f32,
    pub stage_width: f32,
    pub stage_height: f32,
    pub image_left: f32,
    pub image_top: f32,
    pub image_width: f32,
    pub image_height: f32,
    pub source_width: u32,
    pub source_height: u32,
}

pub(crate) fn plan_ocr_overlay(
    source_width: u32,
    source_height: u32,
    work_area: Bounds<Pixels>,
    dpi_scale: f32,
) -> OcrOverlayPlan {
    let dpi = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    };
    let src_w = source_width.max(1);
    let src_h = source_height.max(1);
    let nat_w = src_w as f32 / dpi;
    let nat_h = src_h as f32 / dpi;

    let min_stage_w = MIN_WINDOW_WIDTH - BORDER_INSET * 2.0;
    let max_stage_w = (work_area.size.width.as_f32() * WORK_AREA_WIDTH_FRACTION
        - BORDER_INSET * 2.0)
        .max(min_stage_w);
    let max_stage_h = (work_area.size.height.as_f32() * WORK_AREA_HEIGHT_FRACTION
        - BOTTOM_BAR_HEIGHT
        - BORDER_INSET * 2.0)
        .max(MIN_IMAGE_AREA_HEIGHT);

    let fit = (max_stage_w / nat_w).min(max_stage_h / nat_h).min(1.0);
    let image_width = (nat_w * fit).max(1.0);
    let image_height = (nat_h * fit).max(1.0);

    let stage_width = image_width.max(min_stage_w);
    let stage_height = image_height.max(MIN_IMAGE_AREA_HEIGHT);
    let image_left = ((stage_width - image_width) * 0.5).max(0.0);
    let image_top = ((stage_height - image_height) * 0.5).max(0.0);

    OcrOverlayPlan {
        window_width: stage_width + BORDER_INSET * 2.0,
        window_height: stage_height + BOTTOM_BAR_HEIGHT + BORDER_INSET * 2.0,
        stage_width,
        stage_height,
        image_left,
        image_top,
        image_width,
        image_height,
        source_width: src_w,
        source_height: src_h,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct OcrRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl OcrRect {
    pub(crate) fn from_points(a: [f32; 2], b: [f32; 2]) -> Self {
        Self {
            left: a[0].min(b[0]),
            top: a[1].min(b[1]),
            right: a[0].max(b[0]),
            bottom: a[1].max(b[1]),
        }
    }

    pub(crate) fn width(self) -> f32 {
        (self.right - self.left).max(0.0)
    }

    pub(crate) fn height(self) -> f32 {
        (self.bottom - self.top).max(0.0)
    }

    pub(crate) fn area(self) -> f32 {
        self.width() * self.height()
    }

    pub(crate) fn contains_padded(self, x: f32, y: f32, pad: f32) -> bool {
        x >= self.left - pad
            && x <= self.right + pad
            && y >= self.top - pad
            && y <= self.bottom + pad
    }

    pub(crate) fn intersects(self, other: Self) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }

    fn distance_squared_to(self, x: f32, y: f32) -> f32 {
        let dx = if x < self.left {
            self.left - x
        } else if x > self.right {
            x - self.right
        } else {
            0.0
        };
        let dy = if y < self.top {
            self.top - y
        } else if y > self.bottom {
            y - self.bottom
        } else {
            0.0
        };
        dx * dx + dy * dy
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OcrDisplayLine {
    pub text: String,
    char_offsets: Vec<usize>,
    pub quad: [[f32; 2]; 4],
    pub bounds: OcrRect,
    pub vertical: bool,
}

impl OcrDisplayLine {
    fn from_source(
        text: String,
        source_quad: [[f32; 2]; 4],
        scale_x: f32,
        scale_y: f32,
        max_w: f32,
        max_h: f32,
    ) -> Option<Self> {
        let mut char_offsets: Vec<usize> = text.char_indices().map(|(idx, _)| idx).collect();
        char_offsets.push(text.len());
        let char_count = char_offsets.len().saturating_sub(1);
        if char_count == 0 {
            return None;
        }
        let quad = source_quad.map(|[x, y]| {
            [
                (x * scale_x).clamp(0.0, max_w),
                (y * scale_y).clamp(0.0, max_h),
            ]
        });
        let left = quad
            .iter()
            .map(|p| p[0])
            .fold(f32::INFINITY, f32::min)
            .clamp(0.0, max_w);
        let right = quad
            .iter()
            .map(|p| p[0])
            .fold(f32::NEG_INFINITY, f32::max)
            .clamp(0.0, max_w);
        let top = quad
            .iter()
            .map(|p| p[1])
            .fold(f32::INFINITY, f32::min)
            .clamp(0.0, max_h);
        let bottom = quad
            .iter()
            .map(|p| p[1])
            .fold(f32::NEG_INFINITY, f32::max)
            .clamp(0.0, max_h);
        let bounds = OcrRect {
            left,
            top,
            right: right.max(left + 2.0).min(max_w),
            bottom: bottom.max(top + 2.0).min(max_h),
        };
        let vertical = bounds.height() > bounds.width() * 1.5 && char_count > 1;
        Some(Self {
            text,
            char_offsets,
            quad,
            bounds,
            vertical,
        })
    }

    pub(crate) fn char_count(&self) -> usize {
        self.char_offsets.len().saturating_sub(1)
    }

    pub(crate) fn slice_chars(&self, start: usize, end: usize) -> &str {
        let count = self.char_count();
        let s = start.min(count);
        let e = end.min(count).max(s);
        &self.text[self.char_offsets[s]..self.char_offsets[e]]
    }

    pub(crate) fn char_index_at(&self, x: f32, y: f32) -> usize {
        let count = self.char_count();
        if count == 0 {
            return 0;
        }
        let t = if self.vertical {
            ((y - self.bounds.top) / self.bounds.height().max(1.0)).clamp(0.0, 1.0)
        } else {
            ((x - self.bounds.left) / self.bounds.width().max(1.0)).clamp(0.0, 1.0)
        };
        (t * count as f32).round().clamp(0.0, count as f32) as usize
    }

    pub(crate) fn sub_rect(&self, start_char: usize, end_char: usize) -> Option<OcrRect> {
        let count = self.char_count();
        if count == 0 {
            return None;
        }
        let s = start_char.min(count);
        let e = end_char.min(count);
        if e <= s {
            return None;
        }
        let t0 = s as f32 / count as f32;
        let t1 = e as f32 / count as f32;
        if self.vertical {
            let h = self.bounds.height();
            Some(OcrRect {
                left: self.bounds.left,
                top: self.bounds.top + h * t0,
                right: self.bounds.right,
                bottom: self.bounds.top + h * t1,
            })
        } else {
            let w = self.bounds.width();
            Some(OcrRect {
                left: self.bounds.left + w * t0,
                top: self.bounds.top,
                right: self.bounds.left + w * t1,
                bottom: self.bounds.bottom,
            })
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct OcrTextPosition {
    pub line_index: usize,
    pub char_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OcrSelection {
    None,
    Range {
        anchor: OcrTextPosition,
        focus: OcrTextPosition,
    },
    Lines(Vec<usize>),
    All,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum OcrDragState {
    Idle,
    TextSelection,
    Marquee {
        origin: [f32; 2],
        current: [f32; 2],
        threshold_reached: bool,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct OcrOverlayPresentation {
    pub lines: Vec<OcrDisplayLine>,
    selection: OcrSelection,
    drag: OcrDragState,
    hovered_line: Option<usize>,
    image_width: f32,
    image_height: f32,
}

impl OcrOverlayPresentation {
    pub(crate) fn from_recognition(
        recognition: &OcrRecognition,
        display_width: f32,
        display_height: f32,
    ) -> Self {
        let src_w = recognition.image_width.max(1) as f32;
        let src_h = recognition.image_height.max(1) as f32;
        let disp_w = display_width.max(1.0);
        let disp_h = display_height.max(1.0);
        let scale_x = disp_w / src_w;
        let scale_y = disp_h / src_h;

        let lines = recognition
            .lines
            .iter()
            .filter_map(|line| {
                OcrDisplayLine::from_source(
                    line.text.clone(),
                    line.quad,
                    scale_x,
                    scale_y,
                    disp_w,
                    disp_h,
                )
            })
            .collect();

        Self {
            lines,
            selection: OcrSelection::None,
            drag: OcrDragState::Idle,
            hovered_line: None,
            image_width: disp_w,
            image_height: disp_h,
        }
    }

    pub(crate) fn line_at(&self, x: f32, y: f32) -> Option<usize> {
        let exact = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.bounds.contains_padded(x, y, 0.0))
            .min_by(|(_, a), (_, b)| a.bounds.area().total_cmp(&b.bounds.area()))
            .map(|(idx, _)| idx);
        if exact.is_some() {
            return exact;
        }
        self.lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.bounds.contains_padded(x, y, HIT_PADDING_PX))
            .min_by(|(_, a), (_, b)| {
                a.bounds
                    .distance_squared_to(x, y)
                    .total_cmp(&b.bounds.distance_squared_to(x, y))
            })
            .map(|(idx, _)| idx)
    }

    pub(crate) fn text_position_at(
        &self,
        x: f32,
        y: f32,
        use_closest: bool,
    ) -> Option<OcrTextPosition> {
        let line_index = self.line_at(x, y).or_else(|| {
            if !use_closest {
                return None;
            }
            self.lines
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| {
                    a.bounds
                        .distance_squared_to(x, y)
                        .total_cmp(&b.bounds.distance_squared_to(x, y))
                })
                .map(|(idx, _)| idx)
        })?;
        let line = self.lines.get(line_index)?;
        Some(OcrTextPosition {
            line_index,
            char_index: line.char_index_at(x, y),
        })
    }

    pub(crate) fn pointer_down(&mut self, x: f32, y: f32, click_count: usize) {
        let clamped_x = x.clamp(0.0, self.image_width);
        let clamped_y = y.clamp(0.0, self.image_height);
        if let Some(pos) = self.text_position_at(clamped_x, clamped_y, false) {
            if click_count >= 2 {
                let count = self.lines[pos.line_index].char_count();
                self.selection = OcrSelection::Range {
                    anchor: OcrTextPosition {
                        line_index: pos.line_index,
                        char_index: 0,
                    },
                    focus: OcrTextPosition {
                        line_index: pos.line_index,
                        char_index: count,
                    },
                };
                self.drag = OcrDragState::Idle;
                return;
            }
            self.selection = OcrSelection::Range {
                anchor: pos,
                focus: pos,
            };
            self.drag = OcrDragState::TextSelection;
            return;
        }
        self.drag = OcrDragState::Marquee {
            origin: [clamped_x, clamped_y],
            current: [clamped_x, clamped_y],
            threshold_reached: false,
        };
    }

    pub(crate) fn pointer_move(&mut self, x: f32, y: f32) -> bool {
        let clamped_x = x.clamp(0.0, self.image_width);
        let clamped_y = y.clamp(0.0, self.image_height);
        let next_hover = self.line_at(clamped_x, clamped_y);
        let mut changed = next_hover != self.hovered_line;
        self.hovered_line = next_hover;

        match &mut self.drag {
            OcrDragState::Idle => {}
            OcrDragState::TextSelection => {
                if let Some(next_focus) = self.text_position_at(clamped_x, clamped_y, true)
                    && let OcrSelection::Range { focus, .. } = &mut self.selection
                    && *focus != next_focus
                {
                    *focus = next_focus;
                    changed = true;
                }
            }
            OcrDragState::Marquee {
                origin,
                current,
                threshold_reached,
            } => {
                let next = [clamped_x, clamped_y];
                if *current != next {
                    *current = next;
                    if !*threshold_reached {
                        let dx = next[0] - origin[0];
                        let dy = next[1] - origin[1];
                        if (dx * dx + dy * dy).sqrt() >= MARQUEE_DRAG_THRESHOLD_PX {
                            *threshold_reached = true;
                        }
                    }
                    changed = true;
                }
            }
        }
        changed
    }

    pub(crate) fn pointer_up(&mut self, x: f32, y: f32) {
        let clamped_x = x.clamp(0.0, self.image_width);
        let clamped_y = y.clamp(0.0, self.image_height);
        match self.drag {
            OcrDragState::Idle => {}
            OcrDragState::TextSelection => {
                if let OcrSelection::Range { anchor, focus } = self.selection
                    && anchor == focus
                {
                    self.selection = OcrSelection::None;
                }
            }
            OcrDragState::Marquee {
                origin,
                threshold_reached,
                ..
            } => {
                if threshold_reached {
                    let rect = OcrRect::from_points(origin, [clamped_x, clamped_y]);
                    let hits: Vec<usize> = self
                        .lines
                        .iter()
                        .enumerate()
                        .filter(|(_, line)| line.bounds.intersects(rect))
                        .map(|(idx, _)| idx)
                        .collect();
                    self.selection = if hits.is_empty() {
                        OcrSelection::None
                    } else {
                        OcrSelection::Lines(hits)
                    };
                } else {
                    self.selection = OcrSelection::None;
                }
            }
        }
        self.drag = OcrDragState::Idle;
    }

    pub(crate) fn cancel_drag(&mut self) -> bool {
        match self.drag {
            OcrDragState::Idle => false,
            OcrDragState::TextSelection => {
                self.drag = OcrDragState::Idle;
                true
            }
            OcrDragState::Marquee { .. } => {
                self.drag = OcrDragState::Idle;
                true
            }
        }
    }

    pub(crate) fn is_dragging(&self) -> bool {
        !matches!(self.drag, OcrDragState::Idle)
    }

    pub(crate) fn is_marquee_active(&self) -> bool {
        matches!(
            self.drag,
            OcrDragState::Marquee {
                threshold_reached: true,
                ..
            }
        )
    }

    pub(crate) fn active_marquee_rect(&self) -> Option<OcrRect> {
        match self.drag {
            OcrDragState::Marquee {
                origin,
                current,
                threshold_reached: true,
            } => Some(OcrRect::from_points(origin, current)),
            _ => None,
        }
    }

    pub(crate) fn select_all(&mut self) {
        self.drag = OcrDragState::Idle;
        self.selection = if self.lines.is_empty() {
            OcrSelection::None
        } else {
            OcrSelection::All
        };
    }

    pub(crate) fn line_selection_range(&self, line_index: usize) -> Option<(usize, usize)> {
        let line = self.lines.get(line_index)?;
        let count = line.char_count();
        if count == 0 {
            return None;
        }
        if let Some(marquee) = self.active_marquee_rect() {
            return line.bounds.intersects(marquee).then_some((0, count));
        }
        match &self.selection {
            OcrSelection::None => None,
            OcrSelection::All => Some((0, count)),
            OcrSelection::Lines(indices) => {
                indices.binary_search(&line_index).ok().map(|_| (0, count))
            }
            OcrSelection::Range { anchor, focus } => {
                if anchor == focus {
                    return None;
                }
                let (first, last) = if anchor <= focus {
                    (*anchor, *focus)
                } else {
                    (*focus, *anchor)
                };
                if line_index < first.line_index || line_index > last.line_index {
                    return None;
                }
                let start = if line_index == first.line_index {
                    first.char_index.min(count)
                } else {
                    0
                };
                let end = if line_index == last.line_index {
                    last.char_index.min(count)
                } else {
                    count
                };
                (end > start).then_some((start, end))
            }
        }
    }

    pub(crate) fn has_selection(&self) -> bool {
        match &self.selection {
            OcrSelection::None => false,
            OcrSelection::All => !self.lines.is_empty(),
            OcrSelection::Lines(indices) => !indices.is_empty(),
            OcrSelection::Range { anchor, focus } => anchor != focus,
        }
    }

    pub(crate) fn selected_text(&self) -> Option<String> {
        if !self.has_selection() {
            return None;
        }
        let mut parts = Vec::new();
        for (idx, line) in self.lines.iter().enumerate() {
            if let Some((start, end)) = self.line_selection_range(idx) {
                let slice = line.slice_chars(start, end);
                if !slice.is_empty() {
                    parts.push(slice);
                }
            }
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("\n"))
        }
    }

    pub(crate) fn all_text(&self) -> String {
        self.lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Returns `(text_to_copy, is_partial_selection)` matching Snow Shot:
    /// selected subset if any, otherwise all recognized text.
    pub(crate) fn copy_payload(&self) -> Option<(String, bool)> {
        if let Some(selected) = self.selected_text() {
            return Some((selected, true));
        }
        let all = self.all_text();
        if all.trim().is_empty() {
            None
        } else {
            Some((all, false))
        }
    }

    pub(crate) fn hovered_line(&self) -> Option<usize> {
        self.hovered_line
    }
}

#[derive(Debug, Clone)]
pub(crate) enum OcrOverlayStatus {
    Recognizing,
    Ready(OcrOverlayPresentation),
    Empty,
    Failed(String),
}

pub(crate) struct ClipboardOcrOverlay {
    item_id: i64,
    operation_id: uuid::Uuid,
    image_path: PathBuf,
    plan: OcrOverlayPlan,
    status: OcrOverlayStatus,
    show_recognized_text: bool,
    application: WeakEntity<ClipboardApplication>,
    focus_handle: FocusHandle,
    stage_bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl ClipboardOcrOverlay {
    pub(crate) fn new(
        item_id: i64,
        operation_id: uuid::Uuid,
        image_path: PathBuf,
        plan: OcrOverlayPlan,
        application: WeakEntity<ClipboardApplication>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            item_id,
            operation_id,
            image_path,
            plan,
            status: OcrOverlayStatus::Recognizing,
            show_recognized_text: false,
            application,
            focus_handle: cx.focus_handle(),
            stage_bounds: Rc::new(Cell::new(Bounds::default())),
        }
    }

    pub(crate) fn with_initial_recognition(mut self, recognition: Option<OcrRecognition>) -> Self {
        if let Some(recognition) = recognition {
            let presentation = OcrOverlayPresentation::from_recognition(
                &recognition,
                self.plan.image_width,
                self.plan.image_height,
            );
            self.status = if presentation.lines.is_empty() {
                OcrOverlayStatus::Empty
            } else {
                OcrOverlayStatus::Ready(presentation)
            };
        }
        self
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
    }

    pub(crate) fn set_result(
        &mut self,
        result: Result<OcrRecognition, String>,
        cx: &mut Context<Self>,
    ) {
        self.status = match result {
            Ok(recognition) => {
                let presentation = OcrOverlayPresentation::from_recognition(
                    &recognition,
                    self.plan.image_width,
                    self.plan.image_height,
                );
                if presentation.lines.is_empty() {
                    OcrOverlayStatus::Empty
                } else {
                    OcrOverlayStatus::Ready(presentation)
                }
            }
            Err(message) => OcrOverlayStatus::Failed(message),
        };
        cx.notify();
    }

    fn image_local_coords(&self, window_position: gpui_kit::Point<Pixels>) -> (f32, f32) {
        let stage = self.stage_bounds.get();
        let x = window_position.x.as_f32() - stage.origin.x.as_f32() - self.plan.image_left;
        let y = window_position.y.as_f32() - stage.origin.y.as_f32() - self.plan.image_top;
        (x, y)
    }

    fn copy_and_close(&mut self, cx: &mut Context<Self>) {
        let payload = match &self.status {
            OcrOverlayStatus::Ready(presentation) => presentation.copy_payload(),
            _ => None,
        };
        let Some((text, is_selection)) = payload else {
            return;
        };
        let line_count = match &self.status {
            OcrOverlayStatus::Ready(presentation) => presentation.lines.len(),
            _ => 0,
        };
        let application = self.application.clone();
        let operation_id = self.operation_id;
        let item_id = self.item_id;
        cx.defer(move |cx| {
            let _ = application.update(cx, |app, cx| {
                app.copy_ocr_overlay_and_close(
                    item_id,
                    operation_id,
                    text,
                    is_selection,
                    line_count,
                    cx,
                );
            });
        });
    }

    fn request_close(&mut self, reason: &'static str, cx: &mut Context<Self>) {
        let application = self.application.clone();
        cx.defer(move |cx| {
            let _ = application.update(cx, |app, cx| {
                app.close_ocr_overlay(reason, cx);
            });
        });
    }

    fn request_window_drag(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(handle) = crate::ui::native_window_handle(window) else {
            return;
        };
        let application = self.application.clone();
        cx.defer(move |cx| {
            let _ = application.update(cx, |app, _| {
                app.begin_ocr_overlay_move(handle);
            });
        });
    }

    fn render_overlay_canvas(&self) -> impl IntoElement {
        let stage_bounds = Rc::clone(&self.stage_bounds);
        let plan = self.plan;
        let show_recognized_text = self.show_recognized_text;
        let snapshot = match &self.status {
            OcrOverlayStatus::Ready(presentation) => {
                let boxes: Vec<(OcrRect, bool, Option<OcrRect>)> = presentation
                    .lines
                    .iter()
                    .enumerate()
                    .map(|(idx, line)| {
                        let hovered = presentation.hovered_line() == Some(idx);
                        let selected = presentation
                            .line_selection_range(idx)
                            .and_then(|(s, e)| line.sub_rect(s, e));
                        (line.bounds, hovered, selected)
                    })
                    .collect();
                Some((boxes, presentation.active_marquee_rect()))
            }
            _ => None,
        };

        gpui_kit::canvas(
            move |bounds, _, _| {
                stage_bounds.set(bounds);
                bounds
            },
            move |bounds, _, window, _| {
                let Some((boxes, marquee)) = snapshot else {
                    return;
                };
                let origin_x = bounds.origin.x.as_f32() + plan.image_left;
                let origin_y = bounds.origin.y.as_f32() + plan.image_top;

                let idle_fill = hsla(212.0 / 360.0, 0.95, 0.58, 0.08);
                let idle_border = hsla(212.0 / 360.0, 0.90, 0.58, 0.28);
                let hover_fill = hsla(212.0 / 360.0, 0.95, 0.58, 0.16);
                let hover_border = hsla(212.0 / 360.0, 0.95, 0.62, 0.62);
                let selection_fill = hsla(212.0 / 360.0, 1.0, 0.62, 0.42);
                let marquee_fill = hsla(212.0 / 360.0, 1.0, 0.62, 0.16);
                let marquee_border = hsla(212.0 / 360.0, 1.0, 0.62, 0.85);

                for (rect, hovered, selected) in boxes {
                    let box_bounds = Bounds::new(
                        point(px(origin_x + rect.left), px(origin_y + rect.top)),
                        size(px(rect.width()), px(rect.height())),
                    );
                    if !show_recognized_text {
                        let fill_color = if hovered { hover_fill } else { idle_fill };
                        let border_color = if hovered { hover_border } else { idle_border };
                        window.paint_quad(
                            gpui_kit::fill(box_bounds, fill_color)
                                .corner_radii(Corners::all(px(2.0))),
                        );
                        window.paint_quad(
                            gpui_kit::outline(
                                box_bounds,
                                border_color,
                                gpui_kit::BorderStyle::Solid,
                            )
                            .corner_radii(Corners::all(px(2.0))),
                        );
                    }
                    if let Some(sel) = selected {
                        let sel_bounds = Bounds::new(
                            point(px(origin_x + sel.left), px(origin_y + sel.top)),
                            size(px(sel.width()), px(sel.height())),
                        );
                        window.paint_quad(
                            gpui_kit::fill(sel_bounds, selection_fill)
                                .corner_radii(Corners::all(px(2.0))),
                        );
                    }
                }

                if let Some(marquee) = marquee
                    && marquee.width() > 0.0
                    && marquee.height() > 0.0
                {
                    let rect_bounds = Bounds::new(
                        point(px(origin_x + marquee.left), px(origin_y + marquee.top)),
                        size(px(marquee.width()), px(marquee.height())),
                    );
                    window.paint_quad(gpui_kit::fill(rect_bounds, marquee_fill));
                    window.paint_quad(gpui_kit::outline(
                        rect_bounds,
                        marquee_border,
                        gpui_kit::BorderStyle::Solid,
                    ));
                }
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    }

    fn render_in_place_text_layer(&self, theme: Theme) -> Option<gpui_kit::AnyElement> {
        if !self.show_recognized_text {
            return None;
        }
        let OcrOverlayStatus::Ready(presentation) = &self.status else {
            return None;
        };
        let mut pill_bg = if theme.canvas.a == 0.0 {
            theme.surface_raised
        } else {
            theme.canvas
        };
        pill_bg.a = 0.88;
        let plan = self.plan;
        let nodes = presentation
            .lines
            .iter()
            .enumerate()
            .map(|(idx, line)| {
                let font_size = (line.bounds.height() * 0.72).clamp(10.0, 36.0);
                div()
                    .id(("ocr-text-line", idx))
                    .absolute()
                    .left(px(plan.image_left + line.bounds.left))
                    .top(px(plan.image_top + line.bounds.top))
                    .w(px(line.bounds.width().max(8.0)))
                    .h(px(line.bounds.height().max(12.0)))
                    .rounded(px(2.0))
                    .bg(pill_bg)
                    .border_1()
                    .border_color(theme.border_subtle)
                    .text_size(px(font_size))
                    .line_height(px(line.bounds.height().max(12.0)))
                    .text_color(theme.text)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .flex()
                    .items_center()
                    .px(px(2.0))
                    .child(line.text.clone())
            })
            .collect::<Vec<_>>();
        Some(
            div()
                .absolute()
                .inset_0()
                .size_full()
                .children(nodes)
                .into_any_element(),
        )
    }

    #[cfg(test)]
    pub(crate) fn status(&self) -> &OcrOverlayStatus {
        &self.status
    }
}

impl Focusable for ClipboardOcrOverlay {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ClipboardOcrOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ui::motion::observe_motion(window, cx);
        crate::theme::observe_theme(window, cx);
        let theme = Theme::active(cx);
        let ui_font = active_ui_font_family(cx);
        let plan = self.plan;

        let (cursor_is_text, cursor_is_crosshair) = match &self.status {
            OcrOverlayStatus::Ready(presentation) => (
                presentation.hovered_line().is_some()
                    || (presentation.is_dragging() && !presentation.is_marquee_active()),
                presentation.is_marquee_active(),
            ),
            _ => (false, false),
        };

        let status_summary = match &self.status {
            OcrOverlayStatus::Recognizing => ("正在识别图片文字…".to_owned(), false),
            OcrOverlayStatus::Ready(presentation) => {
                if let Some(selected) = presentation.selected_text() {
                    let chars = selected.chars().count();
                    (format!("已选 {chars} 字 · Ctrl+C 复制并关闭"), false)
                } else {
                    (
                        format!(
                            "已识别 {} 行 · 拖选文字，Ctrl+C 复制并关闭",
                            presentation.lines.len()
                        ),
                        false,
                    )
                }
            }
            OcrOverlayStatus::Empty => (
                "图片中未识别到文字 · 点击外部或按 Esc 关闭".to_owned(),
                false,
            ),
            OcrOverlayStatus::Failed(message) => (message.clone(), true),
        };

        let (has_lines, has_selection) = match &self.status {
            OcrOverlayStatus::Ready(presentation) => {
                (!presentation.lines.is_empty(), presentation.has_selection())
            }
            _ => (false, false),
        };

        let mut stage = div()
            .id("clipboard-ocr-stage")
            .relative()
            .w(px(plan.stage_width))
            .h(px(plan.stage_height))
            .bg(theme.canvas)
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui_kit::MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle, cx);
                    let (x, y) = this.image_local_coords(event.position);
                    if let OcrOverlayStatus::Ready(presentation) = &mut this.status {
                        presentation.pointer_down(x, y, event.click_count);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(
                cx.listener(|this, event: &gpui_kit::MouseMoveEvent, _, cx| {
                    let (x, y) = this.image_local_coords(event.position);
                    if let OcrOverlayStatus::Ready(presentation) = &mut this.status {
                        if presentation.is_dragging()
                            && event.pressed_button != Some(MouseButton::Left)
                        {
                            presentation.pointer_up(x, y);
                            cx.notify();
                            return;
                        }
                        if presentation.pointer_move(x, y) {
                            cx.notify();
                        }
                    }
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(px(plan.image_left))
                    .top(px(plan.image_top))
                    .w(px(plan.image_width))
                    .h(px(plan.image_height))
                    .child(
                        img(self.image_path.clone())
                            .w(px(plan.image_width))
                            .h(px(plan.image_height))
                            .object_fit(ObjectFit::Fill),
                    ),
            );

        if cursor_is_text {
            stage = stage.cursor_text();
        } else if cursor_is_crosshair {
            stage = stage.cursor_crosshair();
        }

        if let Some(text_layer) = self.render_in_place_text_layer(theme) {
            stage = stage.child(text_layer);
        }

        stage = stage.child(self.render_overlay_canvas());

        if matches!(self.status, OcrOverlayStatus::Recognizing) {
            let mut badge_bg = theme.surface_raised;
            badge_bg.a = 0.92;
            stage = stage.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded(px(RADIUS_CONTROL))
                            .border_1()
                            .border_color(theme.border_active)
                            .bg(badge_bg)
                            .shadow_md()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(TEXT_META))
                            .text_color(theme.text)
                            .child(Spinner::new())
                            .child("正在识别文字…"),
                    ),
            );
        }

        let mut bar_actions = div().flex().items_center().gap_1().flex_shrink_0();
        if has_lines {
            let toggle_label = if self.show_recognized_text {
                "看原图"
            } else {
                "显文字"
            };
            bar_actions = bar_actions
                .child(
                    Button::new("ocr-overlay-toggle-text")
                        .label(toggle_label)
                        .outline()
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_recognized_text = !this.show_recognized_text;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("ocr-overlay-select-all")
                        .label("全选")
                        .outline()
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let OcrOverlayStatus::Ready(presentation) = &mut this.status {
                                presentation.select_all();
                                cx.notify();
                            }
                        })),
                )
                .child(
                    Button::new("ocr-overlay-copy")
                        .label(if has_selection {
                            "复制选中"
                        } else {
                            "复制全部"
                        })
                        .primary()
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.copy_and_close(cx);
                        })),
                );
        }
        bar_actions = bar_actions.child(
            Button::new("ocr-overlay-close")
                .label("关闭")
                .outline()
                .xsmall()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.request_close("close_button", cx);
                })),
        );

        let bottom_bar = div()
            .id("clipboard-ocr-bar")
            .w_full()
            .h(px(BOTTOM_BAR_HEIGHT))
            .px_3()
            .bg(theme.surface)
            .border_t_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .id("clipboard-ocr-drag-region")
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .flex()
                    .items_center()
                    .cursor_grab()
                    .text_size(px(TEXT_META))
                    .text_color(if status_summary.1 {
                        theme.danger
                    } else {
                        theme.text_muted
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui_kit::MouseDownEvent, window, cx| {
                            if event.click_count == 1 {
                                this.request_window_drag(window, cx);
                            }
                        }),
                    )
                    .child(status_summary.0),
            )
            .child(bar_actions);

        popup_surface::round(
            div()
                .id("clipboard-ocr-overlay")
                .track_focus(&self.focus_handle)
                .font_family(ui_font)
                .size_full()
                .overflow_hidden()
                .border_1()
                .border_color(theme.window_border)
                .bg(theme.canvas)
                .text_color(theme.text)
                .flex()
                .flex_col()
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, event: &gpui_kit::MouseUpEvent, _, cx| {
                        let (x, y) = this.image_local_coords(event.position);
                        if let OcrOverlayStatus::Ready(presentation) = &mut this.status
                            && presentation.is_dragging()
                        {
                            presentation.pointer_up(x, y);
                            cx.notify();
                        }
                    }),
                )
                .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, _, cx| {
                    let key = event.keystroke.key.as_str();
                    let ctrl = event.keystroke.modifiers.control
                        || event.keystroke.modifiers.secondary(cx);
                    let alt = event.keystroke.modifiers.alt;

                    if key.eq_ignore_ascii_case("escape") {
                        if let OcrOverlayStatus::Ready(presentation) = &mut this.status
                            && presentation.cancel_drag()
                        {
                            cx.notify();
                            cx.stop_propagation();
                            return;
                        }
                        this.request_close("escape", cx);
                        cx.stop_propagation();
                        return;
                    }
                    if ctrl && !alt && key.eq_ignore_ascii_case("a") {
                        if let OcrOverlayStatus::Ready(presentation) = &mut this.status {
                            presentation.select_all();
                            cx.notify();
                            cx.stop_propagation();
                        }
                        return;
                    }
                    if ctrl && !alt && key.eq_ignore_ascii_case("c") {
                        this.copy_and_close(cx);
                        cx.stop_propagation();
                    }
                }))
                .child(stage)
                .child(bottom_bar),
            popup_surface::corners(window, cx),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxtools_ocr::OcrLine;

    fn sample_recognition() -> OcrRecognition {
        OcrRecognition {
            lines: vec![
                OcrLine {
                    text: "你好世界".to_owned(),
                    score: 0.99,
                    quad: [[20.0, 20.0], [180.0, 20.0], [180.0, 60.0], [20.0, 60.0]],
                },
                OcrLine {
                    text: "Hello OCR".to_owned(),
                    score: 0.98,
                    quad: [[20.0, 90.0], [200.0, 90.0], [200.0, 130.0], [20.0, 130.0]],
                },
                OcrLine {
                    text: "第三行测试".to_owned(),
                    score: 0.97,
                    quad: [[20.0, 160.0], [220.0, 160.0], [220.0, 200.0], [20.0, 200.0]],
                },
            ],
            text: "你好世界\nHello OCR\n第三行测试".to_owned(),
            image_width: 400,
            image_height: 300,
            elapsed_ms: 50,
        }
    }

    #[test]
    fn plan_scales_large_images_into_work_area_and_never_upscales_small_images() {
        let work = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1040.0)));
        let large = plan_ocr_overlay(3840, 2160, work, 1.0);
        assert!(large.window_width <= 1920.0 * WORK_AREA_WIDTH_FRACTION + 1.0);
        assert!(large.window_height <= 1040.0 * WORK_AREA_HEIGHT_FRACTION + 1.0);
        assert!(
            (large.image_width / large.image_height - 3840.0 / 2160.0).abs() < 0.01,
            "aspect ratio must be preserved"
        );

        let small = plan_ocr_overlay(200, 100, work, 2.0);
        assert!((small.image_width - 100.0).abs() < 0.01);
        assert!((small.image_height - 50.0).abs() < 0.01);
        assert!(small.window_width >= MIN_WINDOW_WIDTH);
        assert!(small.image_left > 0.0);
    }

    #[test]
    fn character_drag_and_cross_line_selection_extracts_exact_cjk_and_ascii_slices() {
        let mut pres =
            OcrOverlayPresentation::from_recognition(&sample_recognition(), 400.0, 300.0);

        // Drag from middle of line 0 ("好世界") to middle of line 1 ("Hello")
        pres.pointer_down(60.0, 40.0, 1);
        pres.pointer_move(120.0, 110.0);
        pres.pointer_up(120.0, 110.0);

        assert!(pres.has_selection());
        let selected = pres.selected_text().expect("selected text");
        assert!(selected.starts_with("好世界\n"), "got: {selected:?}");
        assert!(selected.contains("Hello"), "got: {selected:?}");

        let (payload, is_partial) = pres.copy_payload().expect("copy payload");
        assert!(is_partial);
        assert_eq!(payload, selected);
    }

    #[test]
    fn double_click_selects_full_line_and_blank_click_clears_selection() {
        let mut pres =
            OcrOverlayPresentation::from_recognition(&sample_recognition(), 400.0, 300.0);

        pres.pointer_down(50.0, 40.0, 2);
        assert_eq!(pres.selected_text().as_deref(), Some("你好世界"));

        // Click on empty space without dragging clears selection
        pres.pointer_down(350.0, 280.0, 1);
        pres.pointer_up(350.0, 280.0);
        assert!(!pres.has_selection());

        // With no selection, copy_payload falls back to all recognized text
        let (all, is_partial) = pres.copy_payload().expect("all payload");
        assert!(!is_partial);
        assert_eq!(all, "你好世界\nHello OCR\n第三行测试");
    }

    #[test]
    fn blank_drag_marquee_selects_intersected_lines_in_reading_order() {
        let mut pres =
            OcrOverlayPresentation::from_recognition(&sample_recognition(), 400.0, 300.0);

        // Start in blank space above/right of line 1 & 2, drag across line 1 and line 2
        pres.pointer_down(300.0, 80.0, 1);
        assert!(!pres.is_marquee_active());
        pres.pointer_move(50.0, 180.0);
        assert!(pres.is_marquee_active());
        assert!(pres.line_selection_range(0).is_none());
        assert!(pres.line_selection_range(1).is_some());
        assert!(pres.line_selection_range(2).is_some());

        pres.pointer_up(50.0, 180.0);
        assert!(!pres.is_marquee_active());
        assert_eq!(
            pres.selected_text().as_deref(),
            Some("Hello OCR\n第三行测试")
        );
    }
}
