//! Draggable bottom-right floating toolbar for the clipboard list.
//!
//! Adapted directly from QcClip (`src/windows/main/components/floating_toolbar.rs`):
//! - Shows "返回顶部" when scrolled past threshold (`clipboard-back-to-top`).
//! - Shows "新增收藏" when viewing Favorites (or in split mode).
//! - Includes a vertical drag handle at the top so the user can slide the toolbar up/down
//!   to avoid obstructing bottom-right item controls.
//! - Completely hidden when neither action button is applicable.

use std::rc::Rc;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{AnyElement, MouseButton, Pixels, Window, div, prelude::*, px};

use crate::icons::MaterialIcon;
use crate::theme::Theme;

pub(crate) const FLOATING_TOOLBAR_MIN_BOTTOM: f32 = 12.0;
pub(crate) const FLOATING_TOOLBAR_RIGHT_INSET: f32 = 16.0;
const FLOATING_TOOLBAR_BUTTON_HEIGHT: f32 = 24.0;
const FLOATING_TOOLBAR_DRAG_HANDLE_HEIGHT: f32 = 12.0;
const FLOATING_TOOLBAR_CHROME_HEIGHT: f32 = 16.0;

#[derive(Debug, Clone, Copy)]
pub(crate) struct FloatingToolbarDrag {
    pub(crate) start_mouse_y: Pixels,
    pub(crate) start_bottom: f32,
}

pub(crate) fn clamp_floating_toolbar_bottom(
    requested_bottom: f32,
    container_height: f32,
    show_scroll_top: bool,
    show_new_favorite: bool,
) -> f32 {
    let buttons = usize::from(show_scroll_top) + usize::from(show_new_favorite);
    let toolbar_h = FLOATING_TOOLBAR_CHROME_HEIGHT
        + FLOATING_TOOLBAR_DRAG_HANDLE_HEIGHT
        + (buttons as f32) * (FLOATING_TOOLBAR_BUTTON_HEIGHT + 4.0);
    let max_bottom = (container_height - toolbar_h - FLOATING_TOOLBAR_MIN_BOTTOM)
        .max(FLOATING_TOOLBAR_MIN_BOTTOM);
    requested_bottom.clamp(FLOATING_TOOLBAR_MIN_BOTTOM, max_bottom)
}

#[allow(clippy::type_complexity)]
pub(crate) struct FloatingToolbarCallbacks {
    pub(crate) on_scroll_top: Rc<dyn Fn(&mut Window, &mut gpui_kit::App)>,
    pub(crate) on_new_favorite: Rc<dyn Fn(&mut Window, &mut gpui_kit::App)>,
    pub(crate) on_drag_start: Rc<dyn Fn(Pixels, &mut gpui_kit::App)>,
    pub(crate) on_drag_move: Rc<dyn Fn(Pixels, &mut gpui_kit::App)>,
    pub(crate) on_drag_end: Rc<dyn Fn(&mut gpui_kit::App)>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_floating_toolbar(
    theme: Theme,
    bottom_px: f32,
    is_dragging: bool,
    horizontal: bool,
    show_scroll_top: bool,
    show_new_favorite: bool,
    callbacks: FloatingToolbarCallbacks,
) -> AnyElement {
    if !show_scroll_top && !show_new_favorite {
        return div().into_any_element();
    }

    let scroll_top_cb = Rc::clone(&callbacks.on_scroll_top);
    let new_fav_cb = Rc::clone(&callbacks.on_new_favorite);
    let drag_start_cb = Rc::clone(&callbacks.on_drag_start);
    let drag_move_cb = Rc::clone(&callbacks.on_drag_move);
    let drag_end_cb = Rc::clone(&callbacks.on_drag_end);
    let drag_end_out_cb = Rc::clone(&callbacks.on_drag_end);

    let drag_handle = div()
        .id("clipboard-floating-toolbar-drag")
        .debug_selector(|| "clipboard-floating-toolbar-drag".into())
        .w_full()
        .h(px(FLOATING_TOOLBAR_DRAG_HANDLE_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .cursor_ns_resize()
        .tooltip(|window, cx| Tooltip::new("上下拖动调整工具栏位置").build(window, cx))
        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
            cx.stop_propagation();
            drag_start_cb(event.position.y, cx);
        })
        .child(
            div()
                .w(px(16.0))
                .h(px(3.0))
                .rounded_full()
                .bg(if is_dragging {
                    theme.accent
                } else {
                    theme.border
                }),
        );

    let mut column = div()
        .id("clipboard-floating-toolbar")
        .debug_selector(|| "clipboard-floating-toolbar".into())
        .absolute()
        .right(px(FLOATING_TOOLBAR_RIGHT_INSET))
        .bottom(px(bottom_px))
        .p_1()
        .rounded_md()
        .border_1()
        .border_color(if is_dragging {
            theme.accent
        } else {
            theme.border
        })
        .bg(theme.surface_raised)
        .shadow_md()
        .occlude()
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .on_mouse_move(move |event, _, cx| {
            if is_dragging && event.pressed_button == Some(MouseButton::Left) {
                drag_move_cb(event.position.y, cx);
                cx.stop_propagation();
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            drag_end_cb(cx);
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            drag_end_out_cb(cx);
        })
        .child(drag_handle);

    if show_new_favorite {
        column = column.child(
            Button::new("clipboard-floating-new-favorite")
                .debug_selector(|| "clipboard-floating-new-favorite".into())
                .xsmall()
                .ghost()
                .icon(MaterialIcon::Add)
                .accessibility_label("新增收藏")
                .tooltip("新增收藏条目")
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    new_fav_cb(window, cx);
                }),
        );
    }

    if show_scroll_top {
        column = column.child(
            Button::new("back-to-top")
                .debug_selector(|| "clipboard-back-to-top".into())
                .xsmall()
                .ghost()
                .icon(if horizontal {
                    MaterialIcon::ChevronLeft
                } else {
                    MaterialIcon::ArrowUpward
                })
                .accessibility_label("回到开头")
                .tooltip("回到开头")
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    scroll_top_cb(window, cx);
                }),
        );
    }

    column.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_floating_toolbar_within_viewport_bounds() {
        assert_eq!(
            clamp_floating_toolbar_bottom(-10.0, 300.0, true, false),
            FLOATING_TOOLBAR_MIN_BOTTOM
        );
        let top = clamp_floating_toolbar_bottom(500.0, 300.0, true, true);
        assert!(top > FLOATING_TOOLBAR_MIN_BOTTOM && top < 300.0);
        // Very tiny container never underflows below min bottom.
        assert_eq!(
            clamp_floating_toolbar_bottom(200.0, 40.0, true, true),
            FLOATING_TOOLBAR_MIN_BOTTOM
        );
    }
}
