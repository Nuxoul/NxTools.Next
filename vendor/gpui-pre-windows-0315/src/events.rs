use std::{cell::Cell, rc::Rc, sync::atomic::Ordering};

use anyhow::Context as _;
use gpui_util::ResultExt;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::SystemServices::*,
        UI::{
            Controls::*,
            HiDpi::*,
            Input::{Ime::*, KeyboardAndMouse::*},
            WindowsAndMessaging::*,
        },
    },
    core::PCWSTR,
};

use crate::*;
use gpui::*;

pub(crate) const WM_GPUI_CURSOR_STYLE_CHANGED: u32 = WM_USER + 1;
pub(crate) const WM_GPUI_CLOSE_ONE_WINDOW: u32 = WM_USER + 2;
pub(crate) const WM_GPUI_TASK_DISPATCHED_ON_MAIN_THREAD: u32 = WM_USER + 3;
pub(crate) const WM_GPUI_DOCK_MENU_ACTION: u32 = WM_USER + 4;
pub(crate) const WM_GPUI_FORCE_UPDATE_WINDOW: u32 = WM_USER + 5;
pub(crate) const WM_GPUI_KEYBOARD_LAYOUT_CHANGED: u32 = WM_USER + 6;
pub(crate) const WM_GPUI_GPU_DEVICE_LOST: u32 = WM_USER + 7;
pub(crate) const WM_GPUI_DISPLAYS_CHANGED: u32 = WM_USER + 10;
pub(crate) const WM_GPUI_PRESENTABILITY_CHANGED: u32 = WM_USER + 11;

const SIZE_MOVE_LOOP_TIMER_ID: usize = 1;
/// Reveals a translucent window after its first frame (see `handle_window_visibility_changed`).
const CLOAK_REVEAL_TIMER_ID: usize = 2;
/// Two frames at 60 Hz: the first presented frame and its system backdrop are composed.
const CLOAK_REVEAL_DELAY_MS: u32 = 34;

/// `DWMWA_CLOAK` can only be set by the process that owns the window.
fn set_cloaked(handle: HWND, cloaked: bool) -> bool {
    let value = windows::core::BOOL::from(cloaked);
    unsafe {
        windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(
            handle,
            windows::Win32::Graphics::Dwm::DWMWA_CLOAK,
            &value as *const windows::core::BOOL as *const _,
            std::mem::size_of::<windows::core::BOOL>() as u32,
        )
    }
    .is_ok()
}

/// Coordinates window draws on the UI thread. Owned by the platform and
/// shared with every window (like `WindowsPlatformState::cursor_visible`),
/// because the coordination is inherently cross-window: while window A is
/// drawing, a re-entrant paint request for window B must be deferred.
pub(crate) struct DrawCoordinator {
    /// Whether some window is currently inside `draw_window`. Win32 can
    /// re-enter the window procedure while a draw is in progress (e.g.
    /// cross-thread `SendMessage` dispatch during message pumping, or modal
    /// message loops entered by COM calls), and drawing re-entrantly would
    /// nest GPUI draws. Nested draws are wasted work whose output is
    /// immediately redrawn, so we defer them instead.
    drawing: Cell<bool>,
    /// Number of windows on this UI thread currently inside a pure move modal
    /// loop (`WM_ENTERSIZEMOVE` with no `WM_SIZE` yet). While non-zero, non-forced
    /// repaints on this thread are validated and deferred until resize or loop exit
    /// so VSync invalidations, `high_rate_input` presents, and companion-window
    /// animations do not stall fast window dragging or DWM backdrop composition.
    pure_move_depth: Cell<u32>,
}

impl DrawCoordinator {
    pub(crate) fn new() -> Self {
        Self {
            drawing: Cell::new(false),
            pure_move_depth: Cell::new(0),
        }
    }

    pub(crate) fn enter_pure_move(&self) {
        self.pure_move_depth
            .set(self.pure_move_depth.get().saturating_add(1));
    }

    pub(crate) fn leave_pure_move(&self) {
        self.pure_move_depth
            .set(self.pure_move_depth.get().saturating_sub(1));
    }

    pub(crate) fn is_in_pure_move(&self) -> bool {
        self.pure_move_depth.get() > 0
    }

    fn try_begin_draw(&self) -> Option<DrawWindowGuard<'_>> {
        // This only covers the `draw_window` span (which extends past the GPUI
        // draw, through presentation and IME updates). Requests that arrive
        // re-entrantly during GPUI-initiated draws (e.g. key dispatch or
        // opening a window draws synchronously) are deferred by GPUI's
        // `on_request_frame` callback itself, which no-ops in that case.
        if self.drawing.get() {
            None
        } else {
            self.drawing.set(true);
            Some(DrawWindowGuard { coordinator: self })
        }
    }
}

struct DrawWindowGuard<'a> {
    coordinator: &'a DrawCoordinator,
}

impl Drop for DrawWindowGuard<'_> {
    fn drop(&mut self) {
        self.coordinator.drawing.set(false);
    }
}

impl WindowsWindowInner {
    pub(crate) fn handle_msg(
        self: &Rc<Self>,
        handle: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let handled = match msg {
            // `DefWindowProc` answers `MA_NOACTIVATE` for a left click on `HTCAPTION`.
            // The activation is only triggered when `DefWindowProc` handles the following `WM_NCLBUTTONDOWN`.
            // The GPUI event is dispatched in between, so a click handler runs while `active_window` is still
            // whichever window was active before the click. If that handler consumes the
            // press, `DefWindowProc` never sees it, so the window is never activated at all.
            // Preserve eager activation for ordinary windows, but respect the
            // native policy applied by the application's Windows adapter.
            WM_MOUSEACTIVATE => {
                let no_activate = unsafe { GetWindowLongPtrW(handle, GWL_EXSTYLE) }
                    & WS_EX_NOACTIVATE.0 as isize
                    != 0;
                Some(if no_activate {
                    MA_NOACTIVATE
                } else {
                    MA_ACTIVATE
                } as isize)
            }
            WM_ACTIVATE => self.handle_activate_msg(wparam),
            WM_SETFOCUS => self.handle_set_focus_msg(handle),
            WM_KILLFOCUS => self.handle_kill_focus_msg(),
            WM_CREATE => self.handle_create_msg(handle),
            WM_WINDOWPOSCHANGING => self.handle_window_pos_changing(handle, lparam),
            WM_WINDOWPOSCHANGED => {
                if should_refresh_border_offset(lparam) {
                    // The native client rect is final here. DefWindowProc sends WM_MOVE/WM_SIZE
                    // next, and their callbacks may immediately read saved window bounds.
                    self.state
                        .border_offset
                        .update(handle, self.state.is_fullscreen())
                        .log_err();
                }
                None
            }
            WM_MOVE => self.handle_move_msg(handle, lparam),
            WM_SIZE => self.handle_size_msg(handle, wparam, lparam),
            WM_GETMINMAXINFO => self.handle_get_min_max_info_msg(lparam),
            WM_ENTERSIZEMOVE => self.handle_size_move_loop(handle),
            WM_EXITSIZEMOVE => self.handle_size_move_loop_exit(handle),
            WM_ENTERMENULOOP => self.handle_menu_loop(handle),
            WM_EXITMENULOOP => self.handle_menu_loop_exit(handle),
            WM_TIMER => self.handle_timer_msg(handle, wparam),
            WM_NCCALCSIZE => self.handle_calc_client_size(handle, wparam, lparam),
            WM_DPICHANGED => self.handle_dpi_changed_msg(handle, wparam, lparam),
            WM_DISPLAYCHANGE => self.handle_display_change_msg(handle),
            WM_NCHITTEST => self.handle_hit_test_msg(handle, lparam),
            WM_PAINT => self.handle_paint_msg(handle),
            WM_CLOSE => self.handle_close_msg(),
            WM_DESTROY => self.handle_destroy_msg(handle),
            WM_MOUSEMOVE => self.handle_mouse_move_msg(handle, lparam, wparam),
            WM_MOUSELEAVE | WM_NCMOUSELEAVE => self.handle_mouse_leave_msg(),
            WM_NCMOUSEMOVE => self.handle_nc_mouse_move_msg(handle, lparam),
            // Treat double click as a second single click, since we track the double clicks ourselves.
            // If you don't interact with any elements, this will fall through to the windows default
            // behavior of toggling whether the window is maximized.
            WM_NCLBUTTONDBLCLK | WM_NCLBUTTONDOWN => {
                self.handle_nc_mouse_down_msg(handle, MouseButton::Left, wparam, lparam)
            }
            WM_NCRBUTTONDOWN => {
                self.handle_nc_mouse_down_msg(handle, MouseButton::Right, wparam, lparam)
            }
            WM_NCMBUTTONDOWN => {
                self.handle_nc_mouse_down_msg(handle, MouseButton::Middle, wparam, lparam)
            }
            WM_NCLBUTTONUP => {
                self.handle_nc_mouse_up_msg(handle, MouseButton::Left, wparam, lparam)
            }
            WM_NCRBUTTONUP => {
                self.handle_nc_mouse_up_msg(handle, MouseButton::Right, wparam, lparam)
            }
            WM_NCMBUTTONUP => {
                self.handle_nc_mouse_up_msg(handle, MouseButton::Middle, wparam, lparam)
            }
            WM_LBUTTONDOWN => self.handle_mouse_down_msg(handle, MouseButton::Left, lparam),
            WM_RBUTTONDOWN => self.handle_mouse_down_msg(handle, MouseButton::Right, lparam),
            WM_MBUTTONDOWN => self.handle_mouse_down_msg(handle, MouseButton::Middle, lparam),
            WM_XBUTTONDOWN => {
                self.handle_xbutton_msg(handle, wparam, lparam, Self::handle_mouse_down_msg)
            }
            WM_LBUTTONUP => self.handle_mouse_up_msg(handle, MouseButton::Left, lparam),
            WM_RBUTTONUP => self.handle_mouse_up_msg(handle, MouseButton::Right, lparam),
            WM_MBUTTONUP => self.handle_mouse_up_msg(handle, MouseButton::Middle, lparam),
            WM_XBUTTONUP => {
                self.handle_xbutton_msg(handle, wparam, lparam, Self::handle_mouse_up_msg)
            }
            WM_MOUSEWHEEL => self.handle_mouse_wheel_msg(handle, wparam, lparam),
            WM_MOUSEHWHEEL => self.handle_mouse_horizontal_wheel_msg(handle, wparam, lparam),
            WM_SYSKEYUP => self.handle_syskeyup_msg(wparam, lparam),
            WM_KEYUP => self.handle_keyup_msg(wparam, lparam),
            WM_CHAR => self.handle_char_msg(wparam),
            WM_IME_SETCONTEXT => self.handle_ime_set_context(handle, wparam, lparam),
            WM_IME_STARTCOMPOSITION => self.handle_ime_position(handle),
            WM_IME_COMPOSITION => self.handle_ime_composition(handle, wparam, lparam),
            WM_IME_NOTIFY => self.handle_ime_notify(handle, wparam),
            WM_IME_REQUEST => self.handle_ime_request(handle, wparam, lparam),
            WM_SETCURSOR => self.handle_set_cursor(handle, lparam),
            WM_SETTINGCHANGE => self.handle_system_settings_changed(handle, wparam, lparam),
            WM_INPUTLANGCHANGE => self.handle_input_language_changed(),
            WM_SHOWWINDOW => self.handle_window_visibility_changed(handle, wparam),
            DM_POINTERHITTEST => self.handle_dm_pointer_hit_test(wparam),
            WM_GETOBJECT => self.handle_wm_getobject(wparam, lparam),
            WM_GPUI_PRESENTABILITY_CHANGED => self.handle_presentability_changed(wparam),
            WM_GPUI_CURSOR_STYLE_CHANGED
            | WM_GPUI_FORCE_UPDATE_WINDOW
            | WM_GPUI_GPU_DEVICE_LOST => self.handle_gpui_events(handle, msg, wparam, lparam),
            _ => None,
        };
        if let Some(n) = handled {
            LRESULT(n)
        } else {
            unsafe { DefWindowProcW(handle, msg, wparam, lparam) }
        }
    }

    fn handle_move_msg(self: &Rc<Self>, handle: HWND, lparam: LPARAM) -> Option<isize> {
        let origin = logical_point(
            lparam.signed_loword() as f32,
            lparam.signed_hiword() as f32,
            self.state.scale_factor.get(),
        );
        self.state.origin.set(origin);
        let size = self.state.logical_size.get();
        let center_x = origin.x.as_f32() + size.width.as_f32() / 2.;
        let center_y = origin.y.as_f32() + size.height.as_f32() / 2.;
        let monitor_bounds = self.state.display.get().bounds();
        if center_x < monitor_bounds.left().as_f32()
            || center_x > monitor_bounds.right().as_f32()
            || center_y < monitor_bounds.top().as_f32()
            || center_y > monitor_bounds.bottom().as_f32()
        {
            // center of the window may have moved to another monitor
            let monitor = unsafe { MonitorFromWindow(handle, MONITOR_DEFAULTTONULL) };
            // minimize the window can trigger this event too, in this case,
            // monitor is invalid, we do nothing.
            if !monitor.is_invalid() && self.state.display.get().handle != monitor {
                // we will get the same monitor if we only have one
                self.set_display(WindowsDisplay::new(
                    WindowsDisplay::display_id_for_monitor(monitor),
                )?);
            }
        }
        if self.state.size_move_loop.get() {
            self.state.move_pending.set(true);
        } else {
            self.report_moved();
        }
        Some(0)
    }

    fn report_moved(&self) {
        if let Some(mut callback) = self.state.callbacks.moved.take() {
            callback();
            self.state.callbacks.moved.set(Some(callback));
        }
    }

    fn handle_get_min_max_info_msg(&self, lparam: LPARAM) -> Option<isize> {
        let min_size = self.state.min_size?;
        let scale_factor = self.state.scale_factor.get();
        let boarder_offset = &self.state.border_offset;

        unsafe {
            let minmax_info = &mut *(lparam.0 as *mut MINMAXINFO);
            minmax_info.ptMinTrackSize.x =
                min_size.width.scale(scale_factor).as_f32() as i32 + boarder_offset.width();
            minmax_info.ptMinTrackSize.y =
                min_size.height.scale(scale_factor).as_f32() as i32 + boarder_offset.height();
        }
        Some(0)
    }

    fn handle_size_msg(
        self: &Rc<Self>,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        // Transition from a pure move into a live resize loop as soon as WM_SIZE arrives
        // (including DPI-change resizes across monitors).
        if self.state.size_move_loop.get() && !self.state.size_changed_in_loop.get() {
            self.state.size_changed_in_loop.set(true);
            self.state.draw_coordinator.leave_pure_move();
            self.arm_modal_loop_timer(handle);
        }

        // Minimizing and restoring both arrive as `WM_SIZE`; the deferred report
        // reads `IsIconic` at delivery, so one call covers both directions.
        self.report_visibility();

        // Don't resize the renderer when the window is minimized, but record that it was minimized so
        // that on restore the swap chain can be recreated via `update_drawable_size_even_if_unchanged`.
        if wparam.0 == SIZE_MINIMIZED as usize {
            self.state
                .restore_from_minimized
                .set(self.state.callbacks.request_frame.take());
            return Some(0);
        }

        let width = lparam.loword().max(1) as i32;
        let height = lparam.hiword().max(1) as i32;
        let new_size = size(DevicePixels(width), DevicePixels(height));

        let scale_factor = self.state.scale_factor.get();
        let mut should_resize_renderer = false;
        if let Some(restore_from_minimized) = self.state.restore_from_minimized.take() {
            self.state
                .callbacks
                .request_frame
                .set(Some(restore_from_minimized));
        } else {
            should_resize_renderer = true;
        }

        self.handle_size_change(new_size, scale_factor, should_resize_renderer);
        Some(0)
    }

    fn handle_size_change(
        &self,
        device_size: Size<DevicePixels>,
        scale_factor: f32,
        should_resize_renderer: bool,
    ) {
        let new_logical_size = device_size.to_pixels(scale_factor);

        self.state.logical_size.set(new_logical_size);
        if should_resize_renderer
            && let Err(e) = self.state.renderer.borrow_mut().resize(device_size)
        {
            log::error!("Failed to resize renderer, invalidating devices: {}", e);
            self.state
                .invalidate_devices
                .store(true, std::sync::atomic::Ordering::Release);
        }
        if let Some(mut callback) = self.state.callbacks.resize.take() {
            callback(new_logical_size, scale_factor);
            self.state.callbacks.resize.set(Some(callback));
        }
    }

    fn arm_modal_loop_timer(&self, handle: HWND) {
        unsafe {
            let ret = SetTimer(
                Some(handle),
                SIZE_MOVE_LOOP_TIMER_ID,
                USER_TIMER_MINIMUM,
                None,
            );
            if ret == 0 {
                log::error!(
                    "unable to create timer: {}",
                    std::io::Error::last_os_error()
                );
            }
        }
    }

    fn handle_size_move_loop(&self, _handle: HWND) -> Option<isize> {
        if !self.state.size_move_loop.replace(true) {
            self.state.size_changed_in_loop.set(false);
            self.state.paint_deferred_in_move.set(false);
            self.state.draw_coordinator.enter_pure_move();
        }
        None
    }

    fn handle_size_move_loop_exit(&self, handle: HWND) -> Option<isize> {
        let was_in_loop = self.state.size_move_loop.take();
        let was_resizing = self.state.size_changed_in_loop.take();
        if was_resizing {
            unsafe {
                KillTimer(Some(handle), SIZE_MOVE_LOOP_TIMER_ID).log_err();
            }
        } else if was_in_loop {
            self.state.draw_coordinator.leave_pure_move();
        }
        if self.state.move_pending.take() {
            self.report_moved();
        }
        if self.state.paint_deferred_in_move.take() {
            unsafe {
                let _ = InvalidateRect(Some(handle), None, false);
            }
        }
        None
    }

    fn handle_menu_loop(&self, handle: HWND) -> Option<isize> {
        self.arm_modal_loop_timer(handle);
        None
    }

    fn handle_menu_loop_exit(&self, handle: HWND) -> Option<isize> {
        unsafe {
            KillTimer(Some(handle), SIZE_MOVE_LOOP_TIMER_ID).log_err();
        }
        None
    }

    fn handle_timer_msg(&self, handle: HWND, wparam: WPARAM) -> Option<isize> {
        if wparam.0 == SIZE_MOVE_LOOP_TIMER_ID {
            let mut runnables = self.main_receiver.clone().try_iter();
            while let Some(Ok(runnable)) = runnables.next() {
                WindowsDispatcher::execute_runnable(runnable);
            }
            self.handle_paint_msg(handle)
        } else if wparam.0 == CLOAK_REVEAL_TIMER_ID {
            unsafe { KillTimer(Some(handle), CLOAK_REVEAL_TIMER_ID).log_err() };
            set_cloaked(handle, false);
            Some(0)
        } else {
            None
        }
    }

    fn handle_paint_msg(&self, handle: HWND) -> Option<isize> {
        self.draw_window(handle, false)
    }

    fn handle_close_msg(&self) -> Option<isize> {
        let mut callback = self.state.callbacks.should_close.take()?;
        let should_close = callback();
        self.state.callbacks.should_close.set(Some(callback));
        if should_close { None } else { Some(0) }
    }

    fn handle_destroy_msg(&self, handle: HWND) -> Option<isize> {
        if self.state.size_move_loop.take() {
            if self.state.size_changed_in_loop.take() {
                unsafe {
                    KillTimer(Some(handle), SIZE_MOVE_LOOP_TIMER_ID).log_err();
                }
            } else {
                self.state.draw_coordinator.leave_pure_move();
            }
        }
        self.destroy_ime_caret();
        let callback = { self.state.callbacks.close.take() };
        // Re-enable parent window if this was a modal dialog
        if let Some(parent_hwnd) = self.parent_hwnd {
            unsafe {
                let _ = EnableWindow(parent_hwnd, true);
                let _ = SetForegroundWindow(parent_hwnd);
            }
        }

        if let Some(callback) = callback {
            callback();
        }
        unsafe {
            PostMessageW(
                Some(self.platform_window_handle),
                WM_GPUI_CLOSE_ONE_WINDOW,
                WPARAM(self.validation_number),
                LPARAM(handle.0 as isize),
            )
            .log_err();
        }
        Some(0)
    }

    fn handle_mouse_move_msg(&self, handle: HWND, lparam: LPARAM, wparam: WPARAM) -> Option<isize> {
        self.start_tracking_mouse(handle, TME_LEAVE);
        self.restore_cursor_after_hide();

        let x = lparam.signed_loword() as f32;
        let y = lparam.signed_hiword() as f32;
        let scale_factor = self.state.scale_factor.get();
        let new_position = logical_point(x, y, scale_factor);

        let pressed_button = match MODIFIERKEYS_FLAGS(wparam.loword() as u32) {
            flags if flags.contains(MK_LBUTTON) => Some(MouseButton::Left),
            flags if flags.contains(MK_RBUTTON) => Some(MouseButton::Right),
            flags if flags.contains(MK_MBUTTON) => Some(MouseButton::Middle),
            flags if flags.contains(MK_XBUTTON1) => {
                Some(MouseButton::Navigate(NavigationDirection::Back))
            }
            flags if flags.contains(MK_XBUTTON2) => {
                Some(MouseButton::Navigate(NavigationDirection::Forward))
            }
            _ => None,
        };

        // Suppress synthetic WM_MOUSEMOVE events that Windows fires when a window
        // repaints under the cursor (e.g. command palette opening). These are not
        // real mouse movements and should not move the editor cursor or clobber
        // selections. A real move always has a different position OR a button held.
        if pressed_button.is_none() && new_position == self.state.mouse_position.get() {
            return Some(1);
        }
        self.state.mouse_position.set(new_position);

        let Some(mut func) = self.state.callbacks.input.take() else {
            return Some(1);
        };

        let input = PlatformInput::MouseMove(MouseMoveEvent {
            position: new_position,
            pressed_button,
            modifiers: current_modifiers(),
        });
        let handled = !func(input).propagate;
        self.state.callbacks.input.set(Some(func));
        if handled { Some(0) } else { Some(1) }
    }

    fn handle_mouse_leave_msg(&self) -> Option<isize> {
        self.state.hovered.set(false);
        // The next window's `WM_SETCURSOR` picks its own cursor, so we just clear
        // the flag for tight `is_cursor_visible()` semantics.
        self.state.cursor_visible.store(true, Ordering::Relaxed);
        if let Some(mut callback) = self.state.callbacks.hovered_status_change.take() {
            callback(false);
            self.state
                .callbacks
                .hovered_status_change
                .set(Some(callback));
        }

        Some(0)
    }

    fn handle_syskeyup_msg(&self, wparam: WPARAM, lparam: LPARAM) -> Option<isize> {
        let input = handle_key_event(wparam, lparam, &self.state, |keystroke, _| {
            PlatformInput::KeyUp(KeyUpEvent { keystroke })
        })?;
        let mut func = self.state.callbacks.input.take()?;

        func(input);
        self.state.callbacks.input.set(Some(func));

        // Always return 0 to indicate that the message was handled, so we could properly handle `ModifiersChanged` event.
        Some(0)
    }

    // It's a known bug that you can't trigger `ctrl-shift-0`. See:
    // https://superuser.com/questions/1455762/ctrl-shift-number-key-combination-has-stopped-working-for-a-few-numbers
    pub(crate) fn handle_keydown_msg(&self, wparam: WPARAM, lparam: LPARAM) -> Option<isize> {
        let Some(input) = handle_key_event(
            wparam,
            lparam,
            &self.state,
            |keystroke, prefer_character_input| {
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke,
                    is_held: lparam.0 & (0x1 << 30) > 0,
                    prefer_character_input,
                })
            },
        ) else {
            return Some(1);
        };

        let Some(mut func) = self.state.callbacks.input.take() else {
            return Some(1);
        };

        let handled = !func(input).propagate;

        self.state.callbacks.input.set(Some(func));

        if handled { Some(0) } else { Some(1) }
    }

    fn handle_keyup_msg(&self, wparam: WPARAM, lparam: LPARAM) -> Option<isize> {
        let Some(input) = handle_key_event(wparam, lparam, &self.state, |keystroke, _| {
            PlatformInput::KeyUp(KeyUpEvent { keystroke })
        }) else {
            return Some(1);
        };

        let Some(mut func) = self.state.callbacks.input.take() else {
            return Some(1);
        };

        let handled = !func(input).propagate;
        self.state.callbacks.input.set(Some(func));

        if handled { Some(0) } else { Some(1) }
    }

    fn handle_char_msg(&self, wparam: WPARAM) -> Option<isize> {
        let input = self.parse_char_message(wparam)?;
        self.with_input_handler(|input_handler| {
            input_handler.replace_text_in_range(None, &input);
        });

        Some(0)
    }

    fn handle_mouse_down_msg(
        &self,
        handle: HWND,
        button: MouseButton,
        lparam: LPARAM,
    ) -> Option<isize> {
        unsafe { SetCapture(handle) };

        let Some(mut func) = self.state.callbacks.input.take() else {
            return Some(1);
        };
        let x = lparam.signed_loword();
        let y = lparam.signed_hiword();
        let physical_point = point(DevicePixels(x as i32), DevicePixels(y as i32));
        let click_count = self.state.click_state.update(button, physical_point);
        let scale_factor = self.state.scale_factor.get();

        let input = PlatformInput::MouseDown(MouseDownEvent {
            button,
            position: logical_point(x as f32, y as f32, scale_factor),
            modifiers: current_modifiers(),
            click_count,
            first_mouse: false,
        });
        let handled = !func(input).propagate;
        self.state.callbacks.input.set(Some(func));

        if handled { Some(0) } else { Some(1) }
    }

    fn handle_mouse_up_msg(
        &self,
        _handle: HWND,
        button: MouseButton,
        lparam: LPARAM,
    ) -> Option<isize> {
        unsafe { ReleaseCapture().log_err() };

        let Some(mut func) = self.state.callbacks.input.take() else {
            return Some(1);
        };
        let x = lparam.signed_loword() as f32;
        let y = lparam.signed_hiword() as f32;
        let click_count = self.state.click_state.current_count.get();
        let scale_factor = self.state.scale_factor.get();

        let input = PlatformInput::MouseUp(MouseUpEvent {
            button,
            position: logical_point(x, y, scale_factor),
            modifiers: current_modifiers(),
            click_count,
        });
        let handled = !func(input).propagate;
        self.state.callbacks.input.set(Some(func));

        if handled { Some(0) } else { Some(1) }
    }

    fn handle_xbutton_msg(
        &self,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
        handler: impl Fn(&Self, HWND, MouseButton, LPARAM) -> Option<isize>,
    ) -> Option<isize> {
        let nav_dir = match wparam.hiword() {
            XBUTTON1 => NavigationDirection::Back,
            XBUTTON2 => NavigationDirection::Forward,
            _ => return Some(1),
        };
        handler(self, handle, MouseButton::Navigate(nav_dir), lparam)
    }

    fn handle_mouse_wheel_msg(
        &self,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        let modifiers = current_modifiers();

        let Some(mut func) = self.state.callbacks.input.take() else {
            return Some(1);
        };
        let scale_factor = self.state.scale_factor.get();
        let wheel_scroll_amount = match modifiers.shift {
            true => self
                .system_settings()
                .mouse_wheel_settings
                .wheel_scroll_chars
                .get(),
            false => self
                .system_settings()
                .mouse_wheel_settings
                .wheel_scroll_lines
                .get(),
        };

        let wheel_distance =
            (wparam.signed_hiword() as f32 / WHEEL_DELTA as f32) * wheel_scroll_amount as f32;
        let mut cursor_point = POINT {
            x: lparam.signed_loword().into(),
            y: lparam.signed_hiword().into(),
        };
        unsafe { ScreenToClient(handle, &mut cursor_point).ok().log_err() };
        let input = PlatformInput::Scroll(ScrollEvent {
            position: logical_point(cursor_point.x as f32, cursor_point.y as f32, scale_factor),
            delta: ScrollDelta::Lines(match modifiers.shift {
                true => Point {
                    x: wheel_distance,
                    y: 0.0,
                },
                false => Point {
                    y: wheel_distance,
                    x: 0.0,
                },
            }),
            modifiers,
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        let handled = !func(input).propagate;
        self.state.callbacks.input.set(Some(func));

        if handled { Some(0) } else { Some(1) }
    }

    fn handle_mouse_horizontal_wheel_msg(
        &self,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        let Some(mut func) = self.state.callbacks.input.take() else {
            return Some(1);
        };
        let scale_factor = self.state.scale_factor.get();
        let wheel_scroll_chars = self
            .system_settings()
            .mouse_wheel_settings
            .wheel_scroll_chars
            .get();

        let wheel_distance =
            (-wparam.signed_hiword() as f32 / WHEEL_DELTA as f32) * wheel_scroll_chars as f32;
        let mut cursor_point = POINT {
            x: lparam.signed_loword().into(),
            y: lparam.signed_hiword().into(),
        };
        unsafe { ScreenToClient(handle, &mut cursor_point).ok().log_err() };
        let event = PlatformInput::Scroll(ScrollEvent {
            position: logical_point(cursor_point.x as f32, cursor_point.y as f32, scale_factor),
            delta: ScrollDelta::Lines(Point {
                x: wheel_distance,
                y: 0.0,
            }),
            modifiers: current_modifiers(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        let handled = !func(event).propagate;
        self.state.callbacks.input.set(Some(func));

        if handled { Some(0) } else { Some(1) }
    }

    fn retrieve_caret_bounds(&self) -> Option<RECT> {
        self.with_input_handler_and_scale_factor(|input_handler, scale_factor| {
            let caret_range = input_handler.selected_text_range(false)?;
            let caret_bounds = input_handler.bounds_for_range(caret_range.range)?;
            Some(ime_caret_rect(caret_bounds, scale_factor))
        })
    }

    fn retrieve_char_bounds(&self, char_pos: u32) -> Option<RECT> {
        self.with_input_handler_and_scale_factor(|input_handler, scale_factor| {
            if let Some(marked) = input_handler.marked_text_range() {
                let offset = (char_pos as usize).min(marked.len());
                let start = marked.start.saturating_add(offset);
                let end = start.saturating_add(1).min(marked.end);
                if let Some(bounds) = input_handler
                    .bounds_for_range(start..end)
                    .or_else(|| input_handler.bounds_for_range(start..start))
                {
                    return Some(ime_caret_rect(bounds, scale_factor));
                }
            }
            let caret_range = input_handler.selected_text_range(false)?;
            let caret_bounds = input_handler.bounds_for_range(caret_range.range)?;
            Some(ime_caret_rect(caret_bounds, scale_factor))
        })
    }

    fn handle_set_focus_msg(&self, handle: HWND) -> Option<isize> {
        // Ensure HIMC is attached before DefWindowProcW processes WM_SETFOCUS so TSF/CUAS
        // activates the input context immediately when a popup search field gains focus.
        let updated_position = if let Some(ime_enabled) =
            self.with_input_handler(|input_handler| input_handler.query_accepts_text_input())
        {
            self.apply_ime_enabled(handle, ime_enabled)
        } else {
            false
        };
        if !updated_position
            && self.state.ime_enabled.get()
            && let Some(caret_rect) = self.retrieve_caret_bounds()
        {
            self.update_ime_position(handle, caret_rect);
        }
        None
    }

    fn handle_kill_focus_msg(&self) -> Option<isize> {
        self.destroy_ime_caret();
        None
    }

    fn destroy_ime_caret(&self) {
        if self.state.ime_caret_active.replace(false) {
            unsafe { DestroyCaret() }.log_err();
        }
    }

    fn handle_ime_set_context(
        &self,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        let filtered = ime_setcontext_lparam(lparam);
        Some(unsafe { DefWindowProcW(handle, WM_IME_SETCONTEXT, wparam, filtered).0 })
    }

    fn handle_ime_position(&self, handle: HWND) -> Option<isize> {
        if let Some(caret_rect) = self.retrieve_caret_bounds() {
            self.update_ime_position(handle, caret_rect);
        }
        // Forward to DefWindowProcW so CUAS/TSF IMEs initialize candidate UI while
        // WM_IME_SETCONTEXT suppresses the legacy composition box.
        None
    }

    fn handle_ime_notify(&self, handle: HWND, wparam: WPARAM) -> Option<isize> {
        match wparam.0 as u32 {
            // Refresh caret/candidate geometry when an IME opens or updates its candidate UI;
            // never react to IMN_SETCOMPOSITIONWINDOW/IMN_SETCANDIDATEPOS to avoid recursion.
            IMN_OPENCANDIDATE | IMN_CHANGECANDIDATE => {
                if let Some(caret_rect) = self.retrieve_caret_bounds() {
                    self.update_ime_position(handle, caret_rect);
                }
            }
            _ => {}
        }
        None
    }

    fn handle_ime_request(
        &self,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        if wparam.0 as u32 != IMR_QUERYCHARPOSITION || lparam.0 == 0 {
            return None;
        }
        let char_pos = unsafe { &mut *(lparam.0 as *mut IMECHARPOSITION) };
        if (char_pos.dwSize as usize) < std::mem::size_of::<IMECHARPOSITION>() {
            return Some(0);
        }
        let caret_rect = self.retrieve_char_bounds(char_pos.dwCharPos)?;
        let mut client_origin = POINT::default();
        if !unsafe { ClientToScreen(handle, &mut client_origin) }.as_bool() {
            return Some(0);
        }
        let mut client_rect = RECT::default();
        if unsafe { GetClientRect(handle, &mut client_rect) }.is_err() {
            return Some(0);
        }
        populate_ime_char_position(char_pos, caret_rect, client_origin, client_rect);
        Some(1)
    }

    pub(crate) fn update_ime_position(&self, handle: HWND, caret_rect: RECT) {
        if unsafe { GetFocus() } == handle {
            let caret_height = (caret_rect.bottom - caret_rect.top).max(1);
            if unsafe { CreateCaret(handle, None, 1, caret_height) }.is_ok() {
                self.state.ime_caret_active.set(true);
                unsafe { SetCaretPos(caret_rect.left, caret_rect.top) }.log_err();
            }
        }
        let Some(ctx) = ImeContext::get(handle) else {
            return;
        };
        let composition_form = ime_composition_form(caret_rect);
        let candidate_form = ime_candidate_form(caret_rect);
        let mut logfont = LOGFONTW::default();
        logfont.lfHeight = -(caret_rect.bottom - caret_rect.top).max(1);
        unsafe {
            ImmSetCompositionFontW(*ctx, &logfont).ok().log_err();
            ImmSetCompositionWindow(*ctx, &composition_form)
                .ok()
                .log_err();
            ImmSetCandidateWindow(*ctx, &candidate_form).ok().log_err();
        }
    }

    fn update_ime_enabled(&self, handle: HWND) {
        let ime_enabled = self
            .with_input_handler(|input_handler| input_handler.query_accepts_text_input())
            .unwrap_or(false);
        self.apply_ime_enabled(handle, ime_enabled);
    }

    fn apply_ime_enabled(&self, handle: HWND, ime_enabled: bool) -> bool {
        if ime_enabled == self.state.ime_enabled.get() {
            return false;
        }
        self.state.ime_enabled.set(ime_enabled);
        unsafe {
            if ime_enabled {
                ImmAssociateContextEx(handle, HIMC::default(), IACE_DEFAULT)
                    .ok()
                    .log_err();
                if let Some(caret_rect) = self.retrieve_caret_bounds() {
                    self.update_ime_position(handle, caret_rect);
                    return true;
                }
            } else {
                self.destroy_ime_caret();
                // The IME context is per-thread, so without this check a change in this
                // window's text input state could commit an IME composition happening in another window.
                if GetFocus() == handle
                    && let Some(ctx) = ImeContext::get(handle)
                {
                    ImmNotifyIME(*ctx, NI_COMPOSITIONSTR, CPS_COMPLETE, 0)
                        .ok()
                        .log_err();
                }
                ImmAssociateContextEx(handle, HIMC::default(), 0)
                    .ok()
                    .log_err();
            }
        }
        false
    }

    fn handle_ime_composition(
        &self,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        let handled = {
            let ctx = ImeContext::get(handle)?;
            self.handle_ime_composition_inner(*ctx, lparam)
        };
        if let Some(caret_rect) = self.retrieve_caret_bounds() {
            self.update_ime_position(handle, caret_rect);
        }
        match handled {
            Some(_) => {
                if let Some(forward_lparam) = ime_composition_forward_lparam(lparam) {
                    Some(unsafe {
                        DefWindowProcW(handle, WM_IME_COMPOSITION, wparam, forward_lparam).0
                    })
                } else {
                    Some(0)
                }
            }
            None => None,
        }
    }

    fn handle_ime_composition_inner(&self, ctx: HIMC, lparam: LPARAM) -> Option<isize> {
        let lparam = lparam.0 as u32;
        if lparam == 0 {
            // Japanese IME may send this message with lparam = 0, which indicates that
            // there is no composition string.
            self.with_input_handler(|input_handler| {
                input_handler.replace_text_in_range(None, "");
            })?;
            Some(0)
        } else {
            if lparam & GCS_RESULTSTR.0 > 0 {
                let comp_result = parse_ime_composition_string(ctx, GCS_RESULTSTR)?;
                self.with_input_handler(|input_handler| {
                    input_handler
                        .replace_text_in_range(None, &String::from_utf16_lossy(&comp_result));
                })?;
            }
            if lparam & GCS_COMPSTR.0 > 0 {
                let comp_string = parse_ime_composition_string(ctx, GCS_COMPSTR)?;
                let caret_pos =
                    (!comp_string.is_empty() && lparam & GCS_CURSORPOS.0 > 0).then(|| {
                        let cursor_pos = retrieve_composition_cursor_position(ctx);
                        let pos = if should_use_ime_cursor_position(ctx, cursor_pos) {
                            cursor_pos
                        } else {
                            comp_string.len()
                        };
                        pos..pos
                    });
                self.with_input_handler(|input_handler| {
                    input_handler.replace_and_mark_text_in_range(
                        None,
                        &String::from_utf16_lossy(&comp_string),
                        caret_pos,
                    );
                })?;
            }
            if lparam & (GCS_RESULTSTR.0 | GCS_COMPSTR.0) > 0 {
                return Some(0);
            }

            // currently, we don't care other stuff
            None
        }
    }

    fn handle_calc_client_size(
        &self,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        calculate_frame_client_size(
            handle,
            wparam,
            lparam,
            self.hide_title_bar,
            self.state.is_fullscreen(),
        )
    }

    fn handle_activate_msg(self: &Rc<Self>, wparam: WPARAM) -> Option<isize> {
        let activated = wparam.loword() > 0;

        let events = self
            .state
            .a11y
            .try_borrow_mut()
            .ok()
            .and_then(|mut a11y| a11y.as_mut()?.adapter.update_window_focus_state(activated));
        if let Some(events) = events {
            events.raise();
        }

        let this = self.clone();

        if !activated {
            this.state.cursor_visible.store(true, Ordering::Relaxed);
        }

        // When the window is activated (gains focus), reset the modifier tracking state.
        // This fixes the issue where Alt-Tab away and back leaves stale modifier state
        // (especially the Alt key) because Windows doesn't always send key-up events to
        // windows that have lost focus.
        if activated {
            this.state.last_reported_modifiers.set(None);
            this.state.last_reported_capslock.set(None);

            if let Some(mut func) = this.state.callbacks.input.take() {
                let input = PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                    modifiers: current_modifiers(),
                    capslock: current_capslock(),
                });
                func(input);
                this.state.callbacks.input.set(Some(func));
            }
        }

        self.executor
            .spawn(async move {
                if let Some(mut func) = this.state.callbacks.active_status_change.take() {
                    func(activated);
                    this.state.callbacks.active_status_change.set(Some(func));
                }
            })
            .detach();

        None
    }

    fn handle_wm_getobject(&self, wparam: WPARAM, lparam: LPARAM) -> Option<isize> {
        let result = {
            let mut a11y = self.state.a11y.borrow_mut();
            let a11y = a11y.as_mut()?;
            a11y.adapter.handle_wm_getobject(
                accesskit_windows::WPARAM(wparam.0),
                accesskit_windows::LPARAM(lparam.0),
                &mut a11y.activation_handler,
            )?
        };
        // The borrow above must be dropped before calling `.into()`, because
        // it calls `UiaReturnRawElementProvider` which may send a nested
        // `WM_GETOBJECT` back into this window procedure.
        let lresult: accesskit_windows::LRESULT = result.into();
        Some(lresult.0)
    }

    fn handle_create_msg(&self, handle: HWND) -> Option<isize> {
        if self.hide_title_bar {
            notify_frame_changed(handle);
            Some(0)
        } else {
            None
        }
    }

    fn handle_dpi_changed_msg(
        &self,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        let new_dpi = wparam.loword() as f32;

        let is_maximized = self.state.is_maximized();
        let new_scale_factor = new_dpi / USER_DEFAULT_SCREEN_DPI as f32;
        self.state.scale_factor.set(new_scale_factor);

        self.state
            .direct_manipulation
            .set_scale_factor(new_scale_factor);

        if is_maximized {
            // Get the monitor and its work area at the new DPI
            let monitor = unsafe { MonitorFromWindow(handle, MONITOR_DEFAULTTONEAREST) };
            let mut monitor_info: MONITORINFO = unsafe { std::mem::zeroed() };
            monitor_info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if unsafe { GetMonitorInfoW(monitor, &mut monitor_info) }.as_bool() {
                let work_area = monitor_info.rcWork;
                // A custom maximized client fills rcWork; its native sizing frame
                // remains outside that area, as on an ordinary maximize transition.
                let rect = if self.hide_title_bar {
                    maximized_custom_frame_rect(work_area, new_dpi as u32)
                } else {
                    work_area
                };
                unsafe {
                    SetWindowPos(
                        handle,
                        None,
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    )
                    .context("unable to set maximized window position after dpi has changed")
                    .log_err();
                }

                // No size message is guaranteed when the outer size is unchanged.
                // Use the real final client, not the suggested/work-area outer size.
                let mut client = RECT::default();
                if unsafe { GetClientRect(handle, &mut client) }
                    .log_err()
                    .is_some()
                {
                    let device_size = size(
                        DevicePixels(client.right - client.left),
                        DevicePixels(client.bottom - client.top),
                    );
                    self.handle_size_change(device_size, new_scale_factor, true);
                }
            }
        } else {
            // For non-maximized windows, use the suggested RECT from the system
            let rect = unsafe { &*(lparam.0 as *const RECT) };
            let width = rect.right - rect.left;
            let height = rect.bottom - rect.top;
            // this will emit `WM_SIZE` and `WM_MOVE` right here
            // even before this function returns
            // the new size is handled in `WM_SIZE`
            unsafe {
                SetWindowPos(
                    handle,
                    None,
                    rect.left,
                    rect.top,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
                .context("unable to set window position after dpi has changed")
                .log_err();
            }
        }

        self.state
            .border_offset
            .update(handle, self.state.is_fullscreen())
            .log_err();

        Some(0)
    }

    fn handle_display_change_msg(self: &Rc<Self>, handle: HWND) -> Option<isize> {
        let new_monitor = unsafe { MonitorFromWindow(handle, MONITOR_DEFAULTTONULL) };
        if new_monitor.is_invalid() {
            log::error!("No monitor detected!");
            return None;
        }
        let new_display = WindowsDisplay::new(WindowsDisplay::display_id_for_monitor(new_monitor))?;
        self.set_display(new_display);
        Some(0)
    }

    // Windows can deliver `WM_DISPLAYCHANGE` and `WM_MOVE` while GPUI is
    // updating a window (e.g. a clipboard read during a draw pumps sent
    // messages), so report the change after that update completes.
    fn set_display(self: &Rc<Self>, display: WindowsDisplay) {
        self.state.display.set(display);
        let this = self.clone();
        self.executor
            .spawn(async move {
                if let Some(mut callback) = this.state.callbacks.display_changed.take() {
                    callback();
                    this.state.callbacks.display_changed.set(Some(callback));
                }
            })
            .detach();
    }

    fn handle_hit_test_msg(&self, handle: HWND, lparam: LPARAM) -> Option<isize> {
        if self.state.is_fullscreen() {
            return None;
        }

        let callback = self.state.callbacks.hit_test_window_control.take();
        let drag_area = if let Some(mut callback) = callback {
            let area = callback();
            self.state
                .callbacks
                .hit_test_window_control
                .set(Some(callback));
            area.and_then(|area| match area {
                WindowControlArea::Drag if self.is_movable => Some(HTCAPTION as _),
                WindowControlArea::Drag => None,
                WindowControlArea::Close => Some(HTCLOSE as _),
                WindowControlArea::Max if self.is_resizable => Some(HTMAXBUTTON as _),
                WindowControlArea::Max if self.is_movable => Some(HTCAPTION as _),
                WindowControlArea::Max => Some(HTNOWHERE as _),
                WindowControlArea::Min if self.is_minimizable => Some(HTMINBUTTON as _),
                WindowControlArea::Min if self.is_movable => Some(HTCAPTION as _),
                WindowControlArea::Min => Some(HTNOWHERE as _),
            })
        } else {
            None
        };

        if !self.hide_title_bar {
            // If the OS draws the title bar, we don't need to handle hit test messages.
            return drag_area;
        }

        if self.is_resizable
            && !self.state.is_maximized()
            && let Some(hit) = custom_frame_resize_hit_test(handle, lparam)
        {
            return Some(hit);
        }

        drag_area
    }

    fn handle_nc_mouse_move_msg(&self, handle: HWND, lparam: LPARAM) -> Option<isize> {
        self.start_tracking_mouse(handle, TME_LEAVE | TME_NONCLIENT);
        self.restore_cursor_after_hide();

        let mut func = self.state.callbacks.input.take()?;
        let scale_factor = self.state.scale_factor.get();

        let mut cursor_point = POINT {
            x: lparam.signed_loword().into(),
            y: lparam.signed_hiword().into(),
        };
        unsafe { ScreenToClient(handle, &mut cursor_point).ok().log_err() };
        let input = PlatformInput::MouseMove(MouseMoveEvent {
            position: logical_point(cursor_point.x as f32, cursor_point.y as f32, scale_factor),
            pressed_button: None,
            modifiers: current_modifiers(),
        });
        let handled = !func(input).propagate;
        self.state.callbacks.input.set(Some(func));

        if handled { Some(0) } else { None }
    }

    fn handle_nc_mouse_down_msg(
        &self,
        handle: HWND,
        button: MouseButton,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        if let Some(mut func) = self.state.callbacks.input.take() {
            let scale_factor = self.state.scale_factor.get();
            let mut cursor_point = POINT {
                x: lparam.signed_loword().into(),
                y: lparam.signed_hiword().into(),
            };
            unsafe { ScreenToClient(handle, &mut cursor_point).ok().log_err() };
            let physical_point = point(DevicePixels(cursor_point.x), DevicePixels(cursor_point.y));
            let click_count = self.state.click_state.update(button, physical_point);

            let input = PlatformInput::MouseDown(MouseDownEvent {
                button,
                position: logical_point(cursor_point.x as f32, cursor_point.y as f32, scale_factor),
                modifiers: current_modifiers(),
                click_count,
                first_mouse: false,
            });
            let handled = !func(input).propagate;
            self.state.callbacks.input.set(Some(func));

            if handled {
                return Some(0);
            }
        } else {
        };

        // Since these are handled in handle_nc_mouse_up_msg we must prevent the default window proc
        if button == MouseButton::Left {
            match wparam.0 as u32 {
                HTMINBUTTON => self.state.nc_button_pressed.set(Some(HTMINBUTTON)),
                HTMAXBUTTON => self.state.nc_button_pressed.set(Some(HTMAXBUTTON)),
                HTCLOSE => self.state.nc_button_pressed.set(Some(HTCLOSE)),
                _ => return None,
            };
            Some(0)
        } else {
            None
        }
    }

    fn handle_nc_mouse_up_msg(
        &self,
        handle: HWND,
        button: MouseButton,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        if let Some(mut func) = self.state.callbacks.input.take() {
            let scale_factor = self.state.scale_factor.get();

            let mut cursor_point = POINT {
                x: lparam.signed_loword().into(),
                y: lparam.signed_hiword().into(),
            };
            unsafe { ScreenToClient(handle, &mut cursor_point).ok().log_err() };
            let input = PlatformInput::MouseUp(MouseUpEvent {
                button,
                position: logical_point(cursor_point.x as f32, cursor_point.y as f32, scale_factor),
                modifiers: current_modifiers(),
                click_count: 1,
            });
            let handled = !func(input).propagate;
            self.state.callbacks.input.set(Some(func));

            if handled {
                return Some(0);
            }
        } else {
        }

        let last_pressed = self.state.nc_button_pressed.take();
        if button == MouseButton::Left
            && let Some(last_pressed) = last_pressed
        {
            let handled = match (wparam.0 as u32, last_pressed) {
                (HTMINBUTTON, HTMINBUTTON) if self.is_minimizable => {
                    unsafe { ShowWindowAsync(handle, SW_MINIMIZE).ok().log_err() };
                    true
                }
                (HTMINBUTTON, HTMINBUTTON) => true,
                (HTMAXBUTTON, HTMAXBUTTON) if self.is_resizable => {
                    if self.state.is_maximized() {
                        unsafe { ShowWindowAsync(handle, SW_NORMAL).ok().log_err() };
                    } else {
                        unsafe { ShowWindowAsync(handle, SW_MAXIMIZE).ok().log_err() };
                    }
                    true
                }
                (HTMAXBUTTON, HTMAXBUTTON) => true,
                (HTCLOSE, HTCLOSE) => {
                    unsafe {
                        PostMessageW(Some(handle), WM_CLOSE, WPARAM::default(), LPARAM::default())
                            .log_err()
                    };
                    true
                }
                _ => false,
            };
            if handled {
                return Some(0);
            }
        }

        None
    }

    fn handle_cursor_changed(&self, lparam: LPARAM) -> Option<isize> {
        let had_cursor = self.state.current_cursor.get().is_some();

        self.state.current_cursor.set(if lparam.0 == 0 {
            None
        } else {
            Some(HCURSOR(lparam.0 as _))
        });

        if had_cursor != self.state.current_cursor.get().is_some() {
            unsafe { SetCursor(self.state.current_cursor.get()) };
        }

        Some(0)
    }

    fn handle_set_cursor(&self, handle: HWND, lparam: LPARAM) -> Option<isize> {
        if unsafe { !IsWindowEnabled(handle).as_bool() }
            || matches!(
                lparam.loword() as u32,
                HTLEFT
                    | HTRIGHT
                    | HTTOP
                    | HTTOPLEFT
                    | HTTOPRIGHT
                    | HTBOTTOM
                    | HTBOTTOMLEFT
                    | HTBOTTOMRIGHT
            )
        {
            return None;
        }
        let cursor = if self.state.cursor_visible.load(Ordering::Relaxed) {
            self.state.current_cursor.get()
        } else {
            None
        };
        unsafe {
            SetCursor(cursor);
        };
        Some(0)
    }

    fn handle_system_settings_changed(
        &self,
        handle: HWND,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        if wparam.0 != 0 {
            self.state.click_state.system_update(wparam.0);
            self.state
                .border_offset
                .update(handle, self.state.is_fullscreen())
                .log_err();
            // system settings may emit a window message which wants to take the refcell self.state, so drop it

            self.system_settings().update(wparam.0);
        } else {
            self.handle_system_theme_changed(handle, lparam)?;
        };

        Some(0)
    }

    fn handle_system_theme_changed(&self, handle: HWND, lparam: LPARAM) -> Option<isize> {
        // lParam is a pointer to a string that indicates the area containing the system parameter
        // that was changed.
        let parameter = PCWSTR::from_raw(lparam.0 as _);
        if unsafe { !parameter.is_null() && !parameter.is_empty() }
            && let Some(parameter_string) = unsafe { parameter.to_string() }.log_err()
        {
            log::info!("System settings changed: {}", parameter_string);
            if parameter_string.as_str() == "ImmersiveColorSet" {
                let new_appearance = system_appearance()
                    .context("unable to get system appearance when handling ImmersiveColorSet")
                    .log_err()?;

                if new_appearance != self.state.appearance.get() {
                    self.state.appearance.set(new_appearance);
                    let mut callback = self.state.callbacks.appearance_changed.take()?;

                    callback();
                    self.state.callbacks.appearance_changed.set(Some(callback));
                    configure_dwm_dark_mode(handle, new_appearance);
                }
            }
        }
        Some(0)
    }

    fn handle_input_language_changed(&self) -> Option<isize> {
        unsafe {
            PostMessageW(
                Some(self.platform_window_handle),
                WM_GPUI_KEYBOARD_LAYOUT_CHANGED,
                WPARAM(self.validation_number),
                LPARAM(0),
            )
            .log_err();
        }
        Some(0)
    }

    fn handle_window_visibility_changed(
        self: &Rc<Self>,
        handle: HWND,
        wparam: WPARAM,
    ) -> Option<isize> {
        self.report_visibility();
        if wparam.0 == 1 {
            self.draw_window(handle, false);
        }
        None
    }

    /// The vsync thread saw the window become presentable or stop being so.
    /// Cloaking, e.g. switching virtual desktops, sends the window no message
    /// of its own.
    fn handle_presentability_changed(self: &Rc<Self>, wparam: WPARAM) -> Option<isize> {
        if wparam.0 != self.validation_number {
            return None;
        }
        self.report_visibility();
        Some(0)
    }

    /// A translucent window is composed over a system backdrop that DWM brings up with the
    /// window. Every show transition (`ShowWindow`, `SetWindowPlacement`, `SetWindowPos`) passes
    /// here with `SWP_SHOWWINDOW` before the window becomes visible, including the shows that send
    /// no `WM_SHOWWINDOW`. Keep the window cloaked through its first frame so neither an empty
    /// frame nor the unblurred desktop is shown, then reveal it two compositor frames later.
    fn handle_window_pos_changing(&self, handle: HWND, lparam: LPARAM) -> Option<isize> {
        if lparam.0 == 0 {
            return None;
        }
        let position = unsafe { &*(lparam.0 as *const WINDOWPOS) };
        if position.flags.0 & SWP_SHOWWINDOW.0 != 0
            && !unsafe { IsWindowVisible(handle) }.as_bool()
            && self.state.background_appearance.get() != WindowBackgroundAppearance::Opaque
            && set_cloaked(handle, true)
        {
            let timer = unsafe {
                SetTimer(
                    Some(handle),
                    CLOAK_REVEAL_TIMER_ID,
                    CLOAK_REVEAL_DELAY_MS,
                    None,
                )
            };
            if timer == 0 {
                set_cloaked(handle, false);
            }
        }
        None
    }

    // The window procedure can run while GPUI is updating this window (e.g.
    // `ShowWindow` from an action handler), so deliver observers after that
    // update completes, as activation does. The state is read at delivery so
    // a burst of messages collapses to the final value.
    fn report_visibility(self: &Rc<Self>) {
        if self.state.last_visibility.get().is_none() {
            return;
        }
        let this = self.clone();
        self.executor
            .spawn(async move {
                let visibility = this.visibility();
                if this.state.last_visibility.get() == Some(visibility) {
                    return;
                }
                this.state.last_visibility.set(Some(visibility));
                if let Some(mut callback) = this.state.callbacks.visibility_change.take() {
                    callback(visibility);
                    this.state.callbacks.visibility_change.set(Some(callback));
                }
            })
            .detach();
    }

    fn handle_gpui_events(
        &self,
        handle: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        if wparam.0 != self.validation_number {
            return None;
        }
        match message {
            WM_GPUI_CURSOR_STYLE_CHANGED => self.handle_cursor_changed(lparam),
            WM_GPUI_FORCE_UPDATE_WINDOW => self.draw_window(handle, true),
            WM_GPUI_GPU_DEVICE_LOST => self.handle_device_lost(lparam),
            _ => unreachable!(),
        }
    }

    fn handle_device_lost(&self, lparam: LPARAM) -> Option<isize> {
        if lparam.0 == 0 {
            return None;
        }
        let devices = lparam.0 as *const DirectXDevices;
        let devices = unsafe { &*devices };
        if let Err(err) = self
            .state
            .renderer
            .borrow_mut()
            .handle_device_lost(&devices)
        {
            panic!("Device lost: {err}");
        }
        // Make sure the first `draw_window` after recovery (whether it comes
        // from the forced WM_GPUI_FORCE_UPDATE_WINDOW or a stray WM_PAINT in
        // between) is treated as a forced render so it both clears
        // `skip_draws` and bypasses the view cache.
        self.state.force_render_pending.set(true);
        Some(0)
    }

    fn handle_dm_pointer_hit_test(&self, wparam: WPARAM) -> Option<isize> {
        self.state.direct_manipulation.on_pointer_hit_test(wparam);
        None
    }

    #[inline]
    fn draw_window(&self, handle: HWND, force_render: bool) -> Option<isize> {
        if !force_render && self.state.draw_coordinator.is_in_pure_move() {
            self.state.paint_deferred_in_move.set(true);
            unsafe { ValidateRect(Some(handle), None).ok().log_err() };
            return Some(0);
        }
        let Some(_guard) = self.state.draw_coordinator.try_begin_draw() else {
            log::debug!("deferring re-entrant draw of window {handle:?}");
            if force_render {
                self.state.force_render_pending.set(true);
            }
            // Validate the region so a nested message pump doesn't keep
            // re-dispatching WM_PAINT for the still-invalid region in a busy
            // loop until the in-progress draw unwinds. The vsync thread
            // re-invalidates every window on each vsync (see
            // `begin_vsync_thread`), so the deferred frame still gets drawn,
            // at most one vsync late.
            unsafe { ValidateRect(Some(handle), None).ok().log_err() };
            return Some(0);
        };
        let mut request_frame = self.state.callbacks.request_frame.take()?;

        self.state.direct_manipulation.update();

        let events = self.state.direct_manipulation.drain_events();
        if !events.is_empty() {
            if let Some(mut func) = self.state.callbacks.input.take() {
                for event in events {
                    func(event);
                }
                self.state.callbacks.input.set(Some(func));
            }
        }

        let force_render = force_render || self.state.force_render_pending.take();
        if force_render {
            // Re-enable drawing after a device loss recovery. The forced render
            // will rebuild the scene with fresh atlas textures.
            self.state.renderer.borrow_mut().mark_drawable();
        }
        let (signal_at, signal_source) = self.state.frame_signal.take().map_or(
            (None, FrameRequestSource::NativeCallback),
            |(at, source)| (Some(at), source),
        );
        request_frame(RequestFrameOptions {
            require_presentation: false,
            force_render,
            signal_at,
            signal_source,
        });

        self.state.callbacks.request_frame.set(Some(request_frame));
        self.update_ime_enabled(handle);
        unsafe { ValidateRect(Some(handle), None).ok().log_err() };

        Some(0)
    }

    #[inline]
    fn parse_char_message(&self, wparam: WPARAM) -> Option<String> {
        let code_point = wparam.loword();

        // https://www.unicode.org/versions/Unicode16.0.0/core-spec/chapter-3/#G2630
        match code_point {
            0xD800..=0xDBFF => {
                // High surrogate, wait for low surrogate
                self.state.pending_surrogate.set(Some(code_point));
                None
            }
            0xDC00..=0xDFFF => {
                if let Some(high_surrogate) = self.state.pending_surrogate.take() {
                    // Low surrogate, combine with pending high surrogate
                    String::from_utf16(&[high_surrogate, code_point]).ok()
                } else {
                    // Invalid low surrogate without a preceding high surrogate
                    log::warn!(
                        "Received low surrogate without a preceding high surrogate: {code_point:x}"
                    );
                    None
                }
            }
            _ => {
                self.state.pending_surrogate.set(None);
                char::from_u32(code_point as u32)
                    .filter(|c| !c.is_control())
                    .map(|c| c.to_string())
            }
        }
    }

    /// Clear the hidden flag and restore the cursor immediately
    fn restore_cursor_after_hide(&self) {
        if !self.state.cursor_visible.swap(true, Ordering::Relaxed) {
            unsafe {
                SetCursor(self.state.current_cursor.get());
            }
        }
    }

    fn start_tracking_mouse(&self, handle: HWND, flags: TRACKMOUSEEVENT_FLAGS) {
        if !self.state.hovered.get() {
            self.state.hovered.set(true);
            unsafe {
                TrackMouseEvent(&mut TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: flags,
                    hwndTrack: handle,
                    dwHoverTime: HOVER_DEFAULT,
                })
                .log_err()
            };
            if let Some(mut callback) = self.state.callbacks.hovered_status_change.take() {
                callback(true);
                self.state
                    .callbacks
                    .hovered_status_change
                    .set(Some(callback));
            }
        }
    }

    fn with_input_handler<F, R>(&self, f: F) -> Option<R>
    where
        F: FnOnce(&mut PlatformInputHandler) -> R,
    {
        let mut input_handler = self.state.input_handler.take()?;
        let result = f(&mut input_handler);
        self.state.input_handler.set(Some(input_handler));
        Some(result)
    }

    fn with_input_handler_and_scale_factor<F, R>(&self, f: F) -> Option<R>
    where
        F: FnOnce(&mut PlatformInputHandler, f32) -> Option<R>,
    {
        let mut input_handler = self.state.input_handler.take()?;
        let scale_factor = self.state.scale_factor.get();

        let result = f(&mut input_handler, scale_factor);
        self.state.input_handler.set(Some(input_handler));
        result
    }
}

struct ImeContext {
    hwnd: HWND,
    himc: HIMC,
}

impl ImeContext {
    fn get(hwnd: HWND) -> Option<Self> {
        let himc = unsafe { ImmGetContext(hwnd) };
        if himc.is_invalid() {
            return None;
        }
        Some(Self { hwnd, himc })
    }
}

impl std::ops::Deref for ImeContext {
    type Target = HIMC;
    fn deref(&self) -> &HIMC {
        &self.himc
    }
}

impl Drop for ImeContext {
    fn drop(&mut self) {
        unsafe {
            ImmReleaseContext(self.hwnd, self.himc).ok().log_err();
        }
    }
}

fn handle_key_event<F>(
    wparam: WPARAM,
    lparam: LPARAM,
    state: &WindowsWindowState,
    f: F,
) -> Option<PlatformInput>
where
    F: FnOnce(Keystroke, bool) -> PlatformInput,
{
    let virtual_key = VIRTUAL_KEY(wparam.loword());
    let modifiers = current_modifiers();

    match virtual_key {
        VK_SHIFT | VK_CONTROL | VK_MENU | VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN => {
            if state
                .last_reported_modifiers
                .get()
                .is_some_and(|prev_modifiers| prev_modifiers == modifiers)
            {
                return None;
            }
            state.last_reported_modifiers.set(Some(modifiers));
            Some(PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                modifiers,
                capslock: current_capslock(),
            }))
        }
        VK_PACKET => None,
        VK_CAPITAL => {
            let capslock = current_capslock();
            if state
                .last_reported_capslock
                .get()
                .is_some_and(|prev_capslock| prev_capslock == capslock)
            {
                return None;
            }
            state.last_reported_capslock.set(Some(capslock));
            Some(PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                modifiers,
                capslock,
            }))
        }
        vkey => {
            let keystroke = parse_normal_key(vkey, lparam, modifiers)?;
            Some(f(keystroke.0, keystroke.1))
        }
    }
}

fn parse_immutable(vkey: VIRTUAL_KEY) -> Option<String> {
    Some(
        match vkey {
            VK_SPACE => "space",
            VK_BACK => "backspace",
            VK_RETURN => "enter",
            VK_TAB => "tab",
            VK_UP => "up",
            VK_DOWN => "down",
            VK_RIGHT => "right",
            VK_LEFT => "left",
            VK_HOME => "home",
            VK_END => "end",
            VK_PRIOR => "pageup",
            VK_NEXT => "pagedown",
            VK_BROWSER_BACK => "back",
            VK_BROWSER_FORWARD => "forward",
            VK_ESCAPE => "escape",
            VK_INSERT => "insert",
            VK_DELETE => "delete",
            VK_APPS => "menu",
            VK_F1 => "f1",
            VK_F2 => "f2",
            VK_F3 => "f3",
            VK_F4 => "f4",
            VK_F5 => "f5",
            VK_F6 => "f6",
            VK_F7 => "f7",
            VK_F8 => "f8",
            VK_F9 => "f9",
            VK_F10 => "f10",
            VK_F11 => "f11",
            VK_F12 => "f12",
            VK_F13 => "f13",
            VK_F14 => "f14",
            VK_F15 => "f15",
            VK_F16 => "f16",
            VK_F17 => "f17",
            VK_F18 => "f18",
            VK_F19 => "f19",
            VK_F20 => "f20",
            VK_F21 => "f21",
            VK_F22 => "f22",
            VK_F23 => "f23",
            VK_F24 => "f24",
            _ => return None,
        }
        .to_string(),
    )
}

fn parse_normal_key(
    vkey: VIRTUAL_KEY,
    lparam: LPARAM,
    mut modifiers: Modifiers,
) -> Option<(Keystroke, bool)> {
    let (key_char, prefer_character_input) = process_key(vkey, lparam.hiword());

    let key = parse_immutable(vkey).or_else(|| {
        let scan_code = lparam.hiword() & 0xFF;
        get_keystroke_key(vkey, scan_code as u32, &mut modifiers)
    })?;

    Some((
        Keystroke {
            modifiers,
            key,
            key_char,
        },
        prefer_character_input,
    ))
}

fn process_key(vkey: VIRTUAL_KEY, scan_code: u16) -> (Option<String>, bool) {
    let mut keyboard_state = [0u8; 256];
    unsafe {
        if GetKeyboardState(&mut keyboard_state).is_err() {
            return (None, false);
        }
    }

    let mut buffer_c = [0u16; 8];
    let result_c = unsafe {
        ToUnicode(
            vkey.0 as u32,
            scan_code as u32,
            Some(&keyboard_state),
            &mut buffer_c,
            0x4,
        )
    };

    if result_c == 0 {
        return (None, false);
    }

    let c = &buffer_c[..result_c.unsigned_abs() as usize];
    let key_char = String::from_utf16(c)
        .ok()
        .filter(|s| !s.is_empty() && !s.chars().next().unwrap().is_control());

    if result_c < 0 {
        return (key_char, true);
    }

    if key_char.is_none() {
        return (None, false);
    }

    // Workaround for some bug that makes the compiler think keyboard_state is still zeroed out
    let keyboard_state = std::hint::black_box(keyboard_state);
    let ctrl_down = (keyboard_state[VK_CONTROL.0 as usize] & 0x80) != 0;
    let alt_down = (keyboard_state[VK_MENU.0 as usize] & 0x80) != 0;
    let win_down = (keyboard_state[VK_LWIN.0 as usize] & 0x80) != 0
        || (keyboard_state[VK_RWIN.0 as usize] & 0x80) != 0;

    let has_modifiers = ctrl_down || alt_down || win_down;
    if !has_modifiers {
        return (key_char, false);
    }

    let mut state_no_modifiers = keyboard_state;
    state_no_modifiers[VK_CONTROL.0 as usize] = 0;
    state_no_modifiers[VK_LCONTROL.0 as usize] = 0;
    state_no_modifiers[VK_RCONTROL.0 as usize] = 0;
    state_no_modifiers[VK_MENU.0 as usize] = 0;
    state_no_modifiers[VK_LMENU.0 as usize] = 0;
    state_no_modifiers[VK_RMENU.0 as usize] = 0;
    state_no_modifiers[VK_LWIN.0 as usize] = 0;
    state_no_modifiers[VK_RWIN.0 as usize] = 0;

    let mut buffer_c_no_modifiers = [0u16; 8];
    let result_c_no_modifiers = unsafe {
        ToUnicode(
            vkey.0 as u32,
            scan_code as u32,
            Some(&state_no_modifiers),
            &mut buffer_c_no_modifiers,
            0x4,
        )
    };

    let c_no_modifiers = &buffer_c_no_modifiers[..result_c_no_modifiers.unsigned_abs() as usize];
    (
        key_char,
        result_c != result_c_no_modifiers || c != c_no_modifiers,
    )
}

fn parse_ime_composition_string(ctx: HIMC, comp_type: IME_COMPOSITION_STRING) -> Option<Vec<u16>> {
    unsafe {
        let string_len = ImmGetCompositionStringW(ctx, comp_type, None, 0);
        if string_len >= 0 {
            let mut buffer = vec![0u8; string_len as usize + 2];
            ImmGetCompositionStringW(
                ctx,
                comp_type,
                Some(buffer.as_mut_ptr() as _),
                string_len as _,
            );
            let wstring = std::slice::from_raw_parts::<u16>(
                buffer.as_mut_ptr().cast::<u16>(),
                string_len as usize / 2,
            );
            Some(wstring.to_vec())
        } else {
            None
        }
    }
}

#[inline]
fn retrieve_composition_cursor_position(ctx: HIMC) -> usize {
    unsafe { ImmGetCompositionStringW(ctx, GCS_CURSORPOS, None, 0) as usize }
}

fn should_use_ime_cursor_position(ctx: HIMC, cursor_pos: usize) -> bool {
    let attrs_size = unsafe { ImmGetCompositionStringW(ctx, GCS_COMPATTR, None, 0) } as usize;
    if attrs_size == 0 {
        return false;
    }

    let mut attrs = vec![0u8; attrs_size];
    let result = unsafe {
        ImmGetCompositionStringW(
            ctx,
            GCS_COMPATTR,
            Some(attrs.as_mut_ptr() as *mut _),
            attrs_size as u32,
        )
    };
    if result <= 0 {
        return false;
    }

    // Keep the cursor adjacent to the inserted text by only using the suggested position
    // if it's adjacent to unconverted text.
    let at_cursor_is_input = cursor_pos < attrs.len() && attrs[cursor_pos] == (ATTR_INPUT as u8);
    let before_cursor_is_input = cursor_pos > 0
        && (cursor_pos - 1) < attrs.len()
        && attrs[cursor_pos - 1] == (ATTR_INPUT as u8);

    at_cursor_is_input || before_cursor_is_input
}

#[inline]
fn is_virtual_key_pressed(vkey: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vkey.0 as i32) < 0 }
}

#[inline]
pub(crate) fn current_modifiers() -> Modifiers {
    Modifiers {
        control: is_virtual_key_pressed(VK_CONTROL),
        alt: is_virtual_key_pressed(VK_MENU),
        shift: is_virtual_key_pressed(VK_SHIFT),
        platform: is_virtual_key_pressed(VK_LWIN) || is_virtual_key_pressed(VK_RWIN),
        function: false,
    }
}

#[inline]
pub(crate) fn current_capslock() -> Capslock {
    let on = unsafe { GetKeyState(VK_CAPITAL.0 as i32) & 1 } > 0;
    Capslock { on }
}

// there is some additional non-visible space when talking about window
// borders on Windows:
// - SM_CXSIZEFRAME: The resize handle.
// - SM_CXPADDEDBORDER: Additional border space that isn't part of the resize handle.
fn get_frame_thicknessx(dpi: u32) -> i32 {
    let resize_frame_thickness = unsafe { GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) };
    let padding_thickness = unsafe { GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) };
    resize_frame_thickness + padding_thickness
}

fn get_frame_thicknessy(dpi: u32) -> i32 {
    let resize_frame_thickness = unsafe { GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) };
    let padding_thickness = unsafe { GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) };
    resize_frame_thickness + padding_thickness
}

fn notify_frame_changed(handle: HWND) {
    unsafe {
        SetWindowPos(
            handle,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED
                | SWP_NOACTIVATE
                | SWP_NOCOPYBITS
                | SWP_NOMOVE
                | SWP_NOOWNERZORDER
                | SWP_NOREPOSITION
                | SWP_NOSENDCHANGING
                | SWP_NOSIZE
                | SWP_NOZORDER,
        )
        .log_err();
    }
}

// Shared with owned-HWND regressions so they exercise the production NCCALCSIZE boundary.
pub(crate) fn calculate_frame_client_size(
    handle: HWND,
    wparam: WPARAM,
    lparam: LPARAM,
    hide_title_bar: bool,
    fullscreen: bool,
) -> Option<isize> {
    if !hide_title_bar && !fullscreen {
        return None;
    }

    // For both NCCALCSIZE forms RECT is the first field. Normal custom frames and
    // fullscreen use the entire proposed window rect, without removing native styles.
    if fullscreen || !unsafe { IsZoomed(handle) }.as_bool() {
        return Some(0);
    }

    unsafe {
        let rect = lparam.0 as *mut RECT;
        let top = (*rect).top;
        let result = DefWindowProcW(handle, WM_NCCALCSIZE, wparam, lparam);
        // Keep the native maximized sizing frame on every side, not the caption.
        (*rect).top = top + get_frame_thicknessy(GetDpiForWindow(handle));
        Some(result.0)
    }
}

pub(crate) fn maximized_custom_frame_rect(work_area: RECT, dpi: u32) -> RECT {
    let x = get_frame_thicknessx(dpi);
    let y = get_frame_thicknessy(dpi);
    RECT {
        left: work_area.left - x,
        top: work_area.top - y,
        right: work_area.right + x,
        bottom: work_area.bottom + y,
    }
}

pub(crate) fn custom_frame_resize_hit_test(handle: HWND, lparam: LPARAM) -> Option<isize> {
    let mut cursor = POINT {
        x: lparam.signed_loword().into(),
        y: lparam.signed_hiword().into(),
    };
    let mut client = RECT::default();
    unsafe { ScreenToClient(handle, &mut cursor) }
        .ok()
        .log_err()?;
    unsafe { GetClientRect(handle, &mut client) }.log_err()?;
    if cursor.x < 0 || cursor.y < 0 || cursor.x >= client.right || cursor.y >= client.bottom {
        return None;
    }
    let dpi = unsafe { GetDpiForWindow(handle) };
    let x = get_frame_thicknessx(dpi);
    let y = get_frame_thicknessy(dpi);
    let left = cursor.x < x;
    let right = cursor.x >= client.right - x;
    let top = cursor.y < y;
    let bottom = cursor.y >= client.bottom - y;
    Some(match (left, right, top, bottom) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, _, _, _) => HTLEFT,
        (_, true, _, _) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (_, _, _, true) => HTBOTTOM,
        _ => return None,
    } as isize)
}

pub(crate) fn should_refresh_border_offset(lparam: LPARAM) -> bool {
    if lparam.0 == 0 {
        return true;
    }
    let pos = unsafe { &*(lparam.0 as *const WINDOWPOS) };
    (pos.flags.0 & SWP_NOSIZE.0) == 0 || (pos.flags.0 & SWP_FRAMECHANGED.0) != 0
}

pub(crate) fn ime_setcontext_lparam(lparam: LPARAM) -> LPARAM {
    LPARAM((lparam.0 as u32 & !ISC_SHOWUICOMPOSITIONWINDOW) as usize as isize)
}

pub(crate) fn ime_caret_rect(bounds: Bounds<Pixels>, scale_factor: f32) -> RECT {
    let left = (bounds.origin.x.as_f32() * scale_factor).round() as i32;
    let top = (bounds.origin.y.as_f32() * scale_factor).round() as i32;
    let width = (bounds.size.width.as_f32() * scale_factor).round().max(1.0) as i32;
    let height = (bounds.size.height.as_f32() * scale_factor)
        .round()
        .max(1.0) as i32;
    RECT {
        left,
        top,
        right: left.saturating_add(width),
        bottom: top.saturating_add(height),
    }
}

pub(crate) fn ime_composition_form(caret_rect: RECT) -> COMPOSITIONFORM {
    COMPOSITIONFORM {
        dwStyle: CFS_POINT,
        ptCurrentPos: POINT {
            x: caret_rect.left,
            y: caret_rect.top,
        },
        rcArea: caret_rect,
    }
}

pub(crate) fn ime_candidate_form(caret_rect: RECT) -> CANDIDATEFORM {
    CANDIDATEFORM {
        dwIndex: 0,
        dwStyle: CFS_EXCLUDE,
        ptCurrentPos: POINT {
            x: caret_rect.left,
            y: caret_rect.bottom,
        },
        rcArea: caret_rect,
    }
}

pub(crate) fn populate_ime_char_position(
    char_pos: &mut IMECHARPOSITION,
    caret_rect: RECT,
    client_origin_screen: POINT,
    client_rect: RECT,
) {
    char_pos.pt = POINT {
        x: client_origin_screen.x.saturating_add(caret_rect.left),
        y: client_origin_screen.y.saturating_add(caret_rect.top),
    };
    char_pos.cLineHeight = (caret_rect.bottom.saturating_sub(caret_rect.top)).max(1) as u32;
    char_pos.rcDocument = RECT {
        left: client_origin_screen.x.saturating_add(client_rect.left),
        top: client_origin_screen.y.saturating_add(client_rect.top),
        right: client_origin_screen.x.saturating_add(client_rect.right),
        bottom: client_origin_screen.y.saturating_add(client_rect.bottom),
    };
}

pub(crate) fn ime_composition_forward_lparam(lparam: LPARAM) -> Option<LPARAM> {
    let flags = lparam.0 as u32;
    if flags == 0 {
        return None;
    }
    let result_mask = GCS_RESULTSTR.0
        | GCS_RESULTCLAUSE.0
        | GCS_RESULTREADSTR.0
        | GCS_RESULTREADCLAUSE.0;
    let remaining = flags & !result_mask;
    (remaining != 0).then_some(LPARAM(remaining as usize as isize))
}

#[cfg(test)]
mod ime_tests {
    use super::{
        ime_candidate_form, ime_caret_rect, ime_composition_form, ime_composition_forward_lparam,
        ime_setcontext_lparam, populate_ime_char_position,
    };
    use gpui::{Bounds, point, px, size};
    use windows::Win32::{
        Foundation::{LPARAM, POINT, RECT},
        UI::Input::Ime::{
            CFS_EXCLUDE, CFS_POINT, GCS_COMPATTR, GCS_COMPSTR, GCS_CURSORPOS, GCS_RESULTCLAUSE,
            GCS_RESULTREADCLAUSE, GCS_RESULTREADSTR, GCS_RESULTSTR, IMECHARPOSITION, ISC_SHOWUIALL,
            ISC_SHOWUICANDIDATEWINDOW, ISC_SHOWUICOMPOSITIONWINDOW,
        },
    };

    #[test]
    fn ime_setcontext_clears_composition_window_and_preserves_candidates() {
        let all_ui = LPARAM((ISC_SHOWUIALL as usize) as isize);
        let filtered = ime_setcontext_lparam(all_ui).0 as u32;
        assert_eq!(filtered & ISC_SHOWUICOMPOSITIONWINDOW, 0);
        assert_eq!(
            filtered & ISC_SHOWUICANDIDATEWINDOW,
            ISC_SHOWUICANDIDATEWINDOW
        );
        assert_eq!(
            filtered & (ISC_SHOWUICANDIDATEWINDOW << 1),
            ISC_SHOWUICANDIDATEWINDOW << 1
        );
    }

    #[test]
    fn ime_candidate_form_uses_non_empty_exclude_rect_at_caret_bottom() {
        let bounds = Bounds::new(point(px(12.0), px(20.0)), size(px(0.0), px(18.0)));
        let rect = ime_caret_rect(bounds, 1.5);
        assert_eq!(rect.left, 18);
        assert_eq!(rect.top, 30);
        assert_eq!(rect.right, 19);
        assert_eq!(rect.bottom, 57);

        let candidate = ime_candidate_form(rect);
        assert_eq!(candidate.dwStyle, CFS_EXCLUDE);
        assert_eq!(candidate.ptCurrentPos.x, 18);
        assert_eq!(candidate.ptCurrentPos.y, 57);
        assert_eq!(candidate.rcArea, rect);

        let composition = ime_composition_form(rect);
        assert_eq!(composition.dwStyle, CFS_POINT);
        assert_eq!(composition.ptCurrentPos.x, 18);
        assert_eq!(composition.ptCurrentPos.y, 30);
        assert_eq!(composition.rcArea, rect);
    }

    #[test]
    fn ime_char_position_converts_caret_and_document_rect_to_screen_coordinates() {
        let mut char_pos = IMECHARPOSITION {
            dwSize: std::mem::size_of::<IMECHARPOSITION>() as u32,
            dwCharPos: 2,
            ..Default::default()
        };
        let caret_rect = RECT {
            left: 24,
            top: 40,
            right: 26,
            bottom: 64,
        };
        let client_origin = POINT { x: 400, y: 200 };
        let client_rect = RECT {
            left: 0,
            top: 0,
            right: 480,
            bottom: 640,
        };

        populate_ime_char_position(&mut char_pos, caret_rect, client_origin, client_rect);

        assert_eq!(char_pos.pt, POINT { x: 424, y: 240 });
        assert_eq!(char_pos.cLineHeight, 24);
        assert_eq!(
            char_pos.rcDocument,
            RECT {
                left: 400,
                top: 200,
                right: 880,
                bottom: 840,
            }
        );
    }

    #[test]
    fn ime_composition_forward_strips_result_flags_and_preserves_composition_flags() {
        assert_eq!(ime_composition_forward_lparam(LPARAM(0)), None);

        let result_only = LPARAM(
            (GCS_RESULTSTR.0 | GCS_RESULTCLAUSE.0 | GCS_RESULTREADSTR.0 | GCS_RESULTREADCLAUSE.0)
                as isize,
        );
        assert_eq!(ime_composition_forward_lparam(result_only), None);

        let comp_only = LPARAM((GCS_COMPSTR.0 | GCS_COMPATTR.0 | GCS_CURSORPOS.0) as isize);
        assert_eq!(ime_composition_forward_lparam(comp_only), Some(comp_only));

        let mixed = LPARAM((GCS_RESULTSTR.0 | GCS_COMPSTR.0 | GCS_CURSORPOS.0) as isize);
        assert_eq!(
            ime_composition_forward_lparam(mixed),
            Some(LPARAM((GCS_COMPSTR.0 | GCS_CURSORPOS.0) as isize))
        );
    }

    #[test]
    fn windowpos_pure_move_skips_border_offset_refresh() {
        use super::should_refresh_border_offset;
        use windows::Win32::UI::WindowsAndMessaging::{
            SET_WINDOW_POS_FLAGS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
            WINDOWPOS,
        };

        assert!(should_refresh_border_offset(LPARAM(0)));

        let pure_move = WINDOWPOS {
            flags: SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            ..Default::default()
        };
        assert!(!should_refresh_border_offset(LPARAM(
            &raw const pure_move as isize
        )));

        let resize = WINDOWPOS {
            flags: SWP_NOZORDER | SWP_NOACTIVATE,
            ..Default::default()
        };
        assert!(should_refresh_border_offset(LPARAM(
            &raw const resize as isize
        )));

        let frame_changed = WINDOWPOS {
            flags: SWP_NOSIZE | SWP_FRAMECHANGED,
            ..Default::default()
        };
        assert!(should_refresh_border_offset(LPARAM(
            &raw const frame_changed as isize
        )));

        let empty_flags = WINDOWPOS {
            flags: SET_WINDOW_POS_FLAGS(0),
            ..Default::default()
        };
        assert!(should_refresh_border_offset(LPARAM(
            &raw const empty_flags as isize
        )));
    }

    #[test]
    fn draw_coordinator_pure_move_gates_draws_until_resize_or_exit() {
        use super::DrawCoordinator;

        let coordinator = DrawCoordinator::new();
        assert!(!coordinator.is_in_pure_move());

        coordinator.enter_pure_move();
        assert!(coordinator.is_in_pure_move());

        coordinator.leave_pure_move();
        assert!(!coordinator.is_in_pure_move());

        // Saturating underflow safety if cleanup runs redundantly.
        coordinator.leave_pure_move();
        assert!(!coordinator.is_in_pure_move());
    }
}
