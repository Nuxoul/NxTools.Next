//! Full-screen click-through transparent gesture overlay modeled after Quicker's GestureWindow:
//! paints real-time vector stroke trails (valid/invalid color feedback) plus cursor-follow or
//! fixed bottom-center action name pill, without ever stealing focus or blocking pointer input.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::{Root, StyledExt as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, label::Label, tag::Tag};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, Context, Entity, IntoElement, Point, Render, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions, canvas,
    div, hsla, point, prelude::*, px, size, transparent_black,
};
use nxtools_core::format_gesture_pattern_arrows;
use nxtools_protocol::CursorMonitorSnapshot;
use nxtools_protocol::mouse_gestures::{
    MouseGestureCommand, MouseGestureHideOverlayCommand, MouseGestureOverlayCommand,
};

use super::preview::{paint_arrow_polyline, paint_dot, parse_hex_hsla};

pub(crate) const FALLBACK_OVERLAY_WIDTH: i32 = 1920;
pub(crate) const FALLBACK_OVERLAY_HEIGHT: i32 = 1040;
const HINT_PILL_EST_WIDTH: f32 = 280.0;
const HINT_PILL_EST_HEIGHT: f32 = 44.0;
const HINT_PILL_CANDIDATES_EST_HEIGHT: f32 = 76.0;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HudContent {
    pub pattern: String,
    pub action_label: Option<String>,
    pub candidates: Vec<(String, String)>,
    pub show_track: bool,
    pub stroke_width: f32,
    pub valid_stroke_color: String,
    pub invalid_stroke_color: String,
    pub show_hint: bool,
    pub fixed_hint_position: bool,
    pub monitor_origin_x: i32,
    pub monitor_origin_y: i32,
    pub monitor_width_px: i32,
    pub monitor_height_px: i32,
    pub dpi: u32,
    pub cursor_x: i32,
    pub cursor_y: i32,
    pub trail: Vec<(i32, i32)>,
}

pub(crate) struct HudView {
    content: Option<HudContent>,
}

impl HudView {
    pub(crate) fn new() -> Self {
        Self { content: None }
    }

    pub(crate) fn set_content(&mut self, content: Option<HudContent>, cx: &mut Context<Self>) {
        if self.content == content {
            return;
        }
        self.content = content;
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn content(&self) -> Option<&HudContent> {
        self.content.as_ref()
    }
}

impl Render for HudView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut surface = div()
            .id("mouse-gesture-hud")
            .debug_selector(|| "mouse-gesture-hud".into())
            .size_full()
            .relative()
            .bg(transparent_black());

        let Some(content) = &self.content else {
            return surface.into_any_element();
        };

        let matched = content.action_label.is_some();
        let stroke_color = if matched {
            parse_hex_hsla(&content.valid_stroke_color, 0.94, cx.theme().primary)
        } else {
            parse_hex_hsla(
                &content.invalid_stroke_color,
                0.84,
                hsla(0.0, 0.0, 0.56, 0.84),
            )
        };
        let window_scale = window.scale_factor();
        let scale = if window_scale > 0.0 {
            window_scale.max(1.0)
        } else {
            (content.dpi.max(96) as f32 / 96.0).max(1.0)
        };

        if content.show_track && !content.trail.is_empty() {
            let trail_dips: Vec<Point<gpui_kit::Pixels>> = content
                .trail
                .iter()
                .map(|&(sx, sy)| {
                    point(
                        px((sx - content.monitor_origin_x) as f32 / scale),
                        px((sy - content.monitor_origin_y) as f32 / scale),
                    )
                })
                .collect();
            let stroke_width = content.stroke_width.clamp(2.0, 12.0);
            surface = surface.child(
                div().absolute().inset_0().child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let offset: Vec<Point<gpui_kit::Pixels>> = trail_dips
                                .iter()
                                .map(|pt| point(bounds.origin.x + pt.x, bounds.origin.y + pt.y))
                                .collect();
                            if offset.len() == 1 {
                                paint_dot(
                                    window,
                                    offset[0],
                                    (stroke_width + 2.0).max(5.0),
                                    stroke_color.opacity(0.24),
                                );
                                paint_dot(window, offset[0], stroke_width.max(4.0), stroke_color);
                            } else if offset.len() >= 2 {
                                // Subtle contrast halo so the trail stays legible on both dark and white windows.
                                paint_arrow_polyline(
                                    window,
                                    &offset,
                                    stroke_color.opacity(0.22),
                                    stroke_width + 4.0,
                                    false,
                                    false,
                                );
                                paint_arrow_polyline(
                                    window,
                                    &offset,
                                    stroke_color,
                                    stroke_width,
                                    true,
                                    false,
                                );
                            }
                        },
                    )
                    .size_full(),
                ),
            );
        }

        if content.show_hint {
            let arrows = if content.pattern.is_empty() {
                "自由手势".to_owned()
            } else {
                format_gesture_pattern_arrows(&content.pattern)
            };
            let action_text = content
                .action_label
                .clone()
                .unwrap_or_else(|| "未绑定（松开取消）".into());
            let pill_bg = hsla(0.0, 0.0, 0.08, 0.82);
            let pill_border = if matched {
                stroke_color.opacity(0.88)
            } else {
                hsla(0.0, 0.0, 1.0, 0.18)
            };

            let top_row = div()
                .flex()
                .items_center()
                .gap_2p5()
                .child(
                    if matched {
                        Tag::primary().small()
                    } else {
                        Tag::secondary().small()
                    }
                    .child(arrows),
                )
                .child(
                    Label::new(action_text)
                        .text_sm()
                        .font_semibold()
                        .text_color(if matched {
                            hsla(0.0, 0.0, 1.0, 0.96)
                        } else {
                            hsla(0.0, 0.0, 0.84, 0.84)
                        }),
                );

            let mut pill = div()
                .id("mouse-gesture-hud-pill")
                .debug_selector(|| "mouse-gesture-hud-pill".into())
                .px_3p5()
                .py_2()
                .rounded(cx.theme().radius_tokens().lg)
                .border_1()
                .border_color(pill_border)
                .bg(pill_bg)
                .flex()
                .flex_col()
                .gap_1()
                .child(top_row);

            if !content.candidates.is_empty() {
                let mut hint_row = div()
                    .id("mouse-gesture-hud-candidates")
                    .debug_selector(|| "mouse-gesture-hud-candidates".into())
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Label::new("继续划动:")
                            .text_xs()
                            .text_color(hsla(0.0, 0.0, 0.78, 0.72)),
                    );
                for (suffix, name) in &content.candidates {
                    let suffix_arrows = format_gesture_pattern_arrows(suffix);
                    hint_row = hint_row.child(
                        Label::new(format!("{suffix_arrows} {name}"))
                            .text_xs()
                            .text_color(hsla(0.0, 0.0, 0.94, 0.88)),
                    );
                }
                pill = pill.child(hint_row);
            }

            if !content.show_track {
                let mut compact = div().absolute().inset_0().flex().justify_center();
                if content.fixed_hint_position {
                    compact = compact.items_end();
                } else {
                    compact = compact.items_start();
                }
                surface = surface.child(compact.child(pill.max_w_full().overflow_hidden()));
            } else if content.fixed_hint_position {
                surface = surface.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(140.0))
                        .flex()
                        .justify_center()
                        .child(pill),
                );
            } else {
                let (hint_x, hint_y) = compute_cursor_hint_offset_with_height(
                    content.cursor_x,
                    content.cursor_y,
                    content.monitor_origin_x,
                    content.monitor_origin_y,
                    content.monitor_width_px,
                    content.monitor_height_px,
                    scale,
                    if content.candidates.is_empty() {
                        HINT_PILL_EST_HEIGHT
                    } else {
                        HINT_PILL_CANDIDATES_EST_HEIGHT
                    },
                );
                surface = surface.child(
                    div()
                        .absolute()
                        .left(px(hint_x))
                        .top(px(hint_y))
                        .child(pill),
                );
            }
        }

        surface.into_any_element()
    }
}

pub(crate) struct HudSurface {
    pub window: AnyWindowHandle,
    pub view: Entity<HudView>,
    pub hwnd: i64,
    pub visible: bool,
    pub last_bounds: Option<(i32, i32, i32, i32)>,
    pub pending_command: Option<uuid::Uuid>,
    pub confirmed_visible: bool,
    refresh_token: Rc<Cell<u64>>,
    #[cfg(test)]
    pub(crate) deferred_refresh_runs: Rc<Cell<u64>>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct HudPlacement {
    pub monitor: Option<CursorMonitorSnapshot>,
}

impl HudSurface {
    pub(crate) fn open(cx: &mut App) -> Result<Self, ()> {
        let mut view = None;
        let mut hwnd = 0;
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.0), px(0.0)),
                    size(px(1.0), px(1.0)),
                ))),
                titlebar: None,
                kind: WindowKind::PopUp,
                show: false,
                focus: false,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                window_decorations: Some(WindowDecorations::Client),
                app_id: Some("NxTools.MouseGestureOverlay".into()),
                inactive_frame_interval: None,
                ..Default::default()
            },
            |window, cx| {
                window.set_window_title("NxTools.MouseGestureOverlay");
                hwnd = crate::ui::native_window_handle(window).unwrap_or_default();
                #[cfg(test)]
                if hwnd == 0 {
                    static NEXT_HUD_HWND: std::sync::atomic::AtomicI64 =
                        std::sync::atomic::AtomicI64::new(5000);
                    hwnd = NEXT_HUD_HWND.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                let content = cx.new(|_| HudView::new());
                view = Some(content.clone());
                let handle = window.window_handle();
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        if let Some(root) = window.root::<Root>().flatten() {
                            root.update(cx, |root, cx| {
                                root.style().background = Some(transparent_black().into());
                                cx.notify();
                            });
                        }
                    });
                });
                cx.new(|cx| Root::new(content, window, cx).bg(transparent_black()))
            },
        );
        match (opened, view) {
            (Ok(window), Some(view)) if hwnd != 0 => Ok(Self {
                window: window.into(),
                view,
                hwnd,
                visible: false,
                last_bounds: None,
                pending_command: None,
                confirmed_visible: false,
                refresh_token: Rc::new(Cell::new(0)),
                #[cfg(test)]
                deferred_refresh_runs: Rc::new(Cell::new(0)),
            }),
            (Ok(window), _) => {
                let _ = window.update(cx, |_, window, _| window.remove_window());
                Err(())
            }
            _ => Err(()),
        }
    }

    pub(crate) fn show_or_update(
        &mut self,
        session_id: Option<uuid::Uuid>,
        content: HudContent,
        placement: HudPlacement,
        sequence: &mut u64,
        cx: &mut App,
    ) -> Option<MouseGestureCommand> {
        let bounds = presentation_bounds(&content, placement);
        self.view
            .update(cx, |view, cx| view.set_content(Some(content), cx));
        let token = self.refresh_token.get().wrapping_add(1).max(1);
        self.refresh_token.set(token);
        let refresh_token = Rc::clone(&self.refresh_token);
        #[cfg(test)]
        let refresh_runs = Rc::clone(&self.deferred_refresh_runs);
        let hud_window = self.window;
        cx.defer(move |cx| {
            if refresh_token.get() != token {
                return;
            }
            #[cfg(test)]
            refresh_runs.set(refresh_runs.get() + 1);
            let _ = hud_window.update(cx, |_, window, _| window.refresh());
        });

        if self.visible && self.last_bounds == Some(bounds) {
            return None;
        }
        *sequence = sequence.wrapping_add(1).max(1);
        self.visible = true;
        self.last_bounds = Some(bounds);
        let (x, y, width, height) = bounds;
        Some(MouseGestureCommand::PrepareOverlay(
            MouseGestureOverlayCommand {
                window_handle: self.hwnd,
                x,
                y,
                width,
                height,
                visible: true,
                generation: *sequence,
                session_id,
            },
        ))
    }

    pub(crate) fn hide(&mut self, sequence: &mut u64, cx: &mut App) -> Option<MouseGestureCommand> {
        self.refresh_token
            .set(self.refresh_token.get().wrapping_add(1));
        self.view.update(cx, |view, cx| view.set_content(None, cx));
        if !self.visible {
            return None;
        }
        self.visible = false;
        *sequence = sequence.wrapping_add(1).max(1);
        Some(MouseGestureCommand::HideOverlay(
            MouseGestureHideOverlayCommand {
                window_handle: self.hwnd,
                generation: *sequence,
            },
        ))
    }

    pub(crate) fn destroy(self, cx: &mut App) {
        self.refresh_token
            .set(self.refresh_token.get().wrapping_add(1));
        let _ = self
            .window
            .update(cx, |_, window, _| window.remove_window());
    }
}

fn presentation_bounds(content: &HudContent, placement: HudPlacement) -> (i32, i32, i32, i32) {
    let area @ (left, top, width, height) = compute_overlay_bounds(placement);
    if content.show_track {
        return area;
    }
    let scale = content.dpi.max(96) as f32 / 96.0;
    let physical = |dip: f32| (dip * scale).ceil() as i32;
    let candidates = !content.candidates.is_empty();
    let w = physical(if candidates { 480.0 } else { 360.0 }).min(width);
    let h = physical(if candidates { 140.0 } else { 60.0 }).min(height);
    let (x, y) = if content.fixed_hint_position {
        (left + (width - w) / 2, top + height - h - physical(140.0))
    } else {
        let near = |cursor, origin, span, extent| {
            let after = cursor + physical(22.0);
            if after + extent <= origin + span {
                after
            } else {
                cursor - extent - physical(16.0)
            }
        };
        (
            near(content.cursor_x, left, width, w),
            near(content.cursor_y, top, height, h),
        )
    };
    (
        x.clamp(left, left + width - w),
        y.clamp(top, top + height - h),
        w,
        h,
    )
}

pub(crate) fn compute_overlay_bounds(placement: HudPlacement) -> (i32, i32, i32, i32) {
    if let Some(area) = placement.monitor
        && area.work_width > 0
        && area.work_height > 0
    {
        return (
            area.work_left,
            area.work_top,
            area.work_width as i32,
            area.work_height as i32,
        );
    }
    (0, 0, FALLBACK_OVERLAY_WIDTH, FALLBACK_OVERLAY_HEIGHT)
}

#[cfg(test)]
pub(crate) fn compute_cursor_hint_offset(
    cursor_x: i32,
    cursor_y: i32,
    origin_x: i32,
    origin_y: i32,
    width_px: i32,
    height_px: i32,
    scale: f32,
) -> (f32, f32) {
    compute_cursor_hint_offset_with_height(
        cursor_x,
        cursor_y,
        origin_x,
        origin_y,
        width_px,
        height_px,
        scale,
        HINT_PILL_EST_HEIGHT,
    )
}

#[allow(clippy::too_many_arguments)]
fn compute_cursor_hint_offset_with_height(
    cursor_x: i32,
    cursor_y: i32,
    origin_x: i32,
    origin_y: i32,
    width_px: i32,
    height_px: i32,
    scale: f32,
    est_height: f32,
) -> (f32, f32) {
    let scale = scale.max(1.0);
    let view_w = (width_px as f32 / scale).max(320.0);
    let view_h = (height_px as f32 / scale).max(240.0);
    let local_x = (cursor_x - origin_x) as f32 / scale;
    let local_y = (cursor_y - origin_y) as f32 / scale;

    let margin = 14.0;
    let mut x = local_x + 22.0;
    let mut y = local_y + 22.0;
    if x + HINT_PILL_EST_WIDTH + margin > view_w {
        x = (local_x - HINT_PILL_EST_WIDTH - 16.0).max(margin);
    }
    if y + est_height + margin > view_h {
        y = (local_y - est_height - 16.0).max(margin);
    }
    (
        x.clamp(margin, (view_w - HINT_PILL_EST_WIDTH - margin).max(margin)),
        y.clamp(margin, (view_h - est_height - margin).max(margin)),
    )
}
