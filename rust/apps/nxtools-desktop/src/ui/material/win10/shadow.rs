//! Click-through layered window that draws a soft shadow and an antialiased rim around a
//! shaped body. Kept unowned so Win32 never splits `WS_EX_TOPMOST` between an owned popup and
//! an inactive owner on `SetWindowPos(body, HWND_TOPMOST, ..., SWP_NOACTIVATE)`; instead, the
//! body's subclass keeps it synchronously aligned immediately behind the body in the same
//! topmost band.
use std::cell::Cell;
use std::ffi::c_void;

const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_TOPMOST: usize = 0x0000_0008;
const WS_EX_LAYERED: u32 = 0x0008_0000;
const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
const GWL_EXSTYLE: i32 = -20;
const GW_HWNDNEXT: u32 = 2;
const WM_WINDOWPOSCHANGED: u32 = 0x0047;
const SW_HIDE: i32 = 0;
const ULW_ALPHA: u32 = 2;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;
const SWP_SHOWWINDOW: u32 = 0x0040;
const HWND_TOPMOST: *mut c_void = (-1isize) as *mut c_void;
const HWND_NOTOPMOST: *mut c_void = (-2isize) as *mut c_void;
/// Room around the body for the key shadow (offset plus about three sigma), in DIP.
pub(super) const MARGIN_DIP: f32 = 28.0;

thread_local! {
    static SYNC_DEPTH: Cell<u32> = const { Cell::new(0) };
}

struct SyncGuard;

impl SyncGuard {
    fn enter() -> Self {
        SYNC_DEPTH.with(|depth| depth.set(depth.get().saturating_add(1)));
        Self
    }
}

impl Drop for SyncGuard {
    fn drop(&mut self) {
        SYNC_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

fn is_syncing() -> bool {
    SYNC_DEPTH.with(|depth| depth.get() != 0)
}

#[repr(C)]
struct WndClassExW {
    size: u32,
    style: u32,
    proc: unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize,
    class_extra: i32,
    window_extra: i32,
    instance: *mut c_void,
    icon: *mut c_void,
    cursor: *mut c_void,
    background: *mut c_void,
    menu_name: *const u16,
    class_name: *const u16,
    small_icon: *mut c_void,
}

#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_ppm: i32,
    y_ppm: i32,
    used: u32,
    important: u32,
}

#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct Size {
    cx: i32,
    cy: i32,
}

#[repr(C)]
struct BlendFunction {
    op: u8,
    flags: u8,
    alpha: u8,
    format: u8,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassExW(class: *const WndClassExW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: *mut c_void,
        menu: *mut c_void,
        instance: *mut c_void,
        param: *mut c_void,
    ) -> *mut c_void;
    fn DefWindowProcW(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
    fn ShowWindow(hwnd: *mut c_void, command: i32) -> i32;
    fn DestroyWindow(hwnd: *mut c_void) -> i32;
    fn GetWindowLongPtrW(hwnd: *mut c_void, index: i32) -> isize;
    fn GetWindow(hwnd: *mut c_void, cmd: u32) -> *mut c_void;
    fn IsWindowVisible(hwnd: *mut c_void) -> i32;
    fn SetWindowPos(
        hwnd: *mut c_void,
        after: *mut c_void,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
    fn UpdateLayeredWindow(
        hwnd: *mut c_void,
        screen: *mut c_void,
        position: *const Point,
        size: *const Size,
        source: *mut c_void,
        source_origin: *const Point,
        key: u32,
        blend: *const BlendFunction,
        flags: u32,
    ) -> i32;
    fn GetDC(hwnd: *mut c_void) -> *mut c_void;
    fn ReleaseDC(hwnd: *mut c_void, dc: *mut c_void) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(dc: *mut c_void) -> *mut c_void;
    fn CreateDIBSection(
        dc: *mut c_void,
        info: *const BitmapInfoHeader,
        usage: u32,
        bits: *mut *mut c_void,
        section: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    fn SelectObject(dc: *mut c_void, object: *mut c_void) -> *mut c_void;
    fn DeleteObject(object: *mut c_void) -> i32;
    fn DeleteDC(dc: *mut c_void) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
}

unsafe extern "system" fn shadow_proc(hwnd: *mut c_void, msg: u32, w: usize, l: isize) -> isize {
    // SAFETY: forwards all window messages to default processing first.
    let result = unsafe { DefWindowProcW(hwnd, msg, w, l) };
    if msg == WM_WINDOWPOSCHANGED && !is_syncing() {
        super::on_shadow_pos_changed(hwnd);
    }
    result
}

fn class_name() -> Vec<u16> {
    "NxToolsWindowShadow\0".encode_utf16().collect()
}

/// Creates a hidden unowned companion shadow window on the body window's thread.
pub(super) fn create() -> *mut c_void {
    let name = class_name();
    let _guard = SyncGuard::enter();
    // SAFETY: registers a class with a static procedure (repeat registration fails harmlessly)
    // and creates a hidden unowned popup on the body window's thread.
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let class = WndClassExW {
            size: std::mem::size_of::<WndClassExW>() as u32,
            style: 0,
            proc: shadow_proc,
            class_extra: 0,
            window_extra: 0,
            instance,
            icon: std::ptr::null_mut(),
            cursor: std::ptr::null_mut(),
            background: std::ptr::null_mut(),
            menu_name: std::ptr::null(),
            class_name: name.as_ptr(),
            small_icon: std::ptr::null_mut(),
        };
        RegisterClassExW(&class);
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            name.as_ptr(),
            name.as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null_mut(),
        )
    }
}

/// Destroys the shadow window; called while its body is being destroyed.
pub(super) fn destroy(shadow: *mut c_void) {
    let _guard = SyncGuard::enter();
    // SAFETY: shadow is a live window of this thread created by create.
    unsafe { DestroyWindow(shadow) };
}

pub(super) fn hide(shadow: *mut c_void) {
    let _guard = SyncGuard::enter();
    // SAFETY: `shadow` is a live window of this thread.
    unsafe { ShowWindow(shadow, SW_HIDE) };
}

pub(super) fn is_visible(shadow: *mut c_void) -> bool {
    // SAFETY: `shadow` is a live window of this thread.
    unsafe { IsWindowVisible(shadow) != 0 }
}

fn is_topmost(hwnd: *mut c_void) -> bool {
    // SAFETY: `hwnd` is a live window of this thread.
    (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as usize & WS_EX_TOPMOST) != 0
}

/// True when `shadow` is visible, in the same topmost band as `body`, and immediately behind it.
pub(super) fn z_order_aligned(shadow: *mut c_void, body: *mut c_void) -> bool {
    is_visible(shadow)
        && is_topmost(shadow) == is_topmost(body)
        && unsafe { GetWindow(body, GW_HWNDNEXT) } == shadow
}

/// Moves `shadow` into `body`'s topmost band before inserting it directly behind `body`.
/// `SetWindowPos(shadow, body, ...)` alone does not cross the topmost / non-topmost boundary.
fn match_topmost_band(shadow: *mut c_void, body: *mut c_void) {
    let body_topmost = is_topmost(body);
    if is_topmost(shadow) == body_topmost {
        return;
    }
    let band = if body_topmost {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    // SAFETY: both windows live on this thread.
    unsafe {
        SetWindowPos(
            shadow,
            band,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Places `shadow` directly behind `body` in `body`'s topmost band, moving its origin only when
/// `moved` is true and preserving `SWP_NOZORDER` on pure drags where Z-order is already aligned.
pub(super) fn sync_placement(
    shadow: *mut c_void,
    body: *mut c_void,
    x: i32,
    y: i32,
    margin: i32,
    moved: bool,
) {
    let visible = is_visible(shadow);
    let aligned = visible
        && is_topmost(shadow) == is_topmost(body)
        && unsafe { GetWindow(body, GW_HWNDNEXT) } == shadow;
    if !moved && aligned {
        return;
    }
    let _guard = SyncGuard::enter();
    if !aligned {
        match_topmost_band(shadow, body);
    }
    let mut flags = SWP_NOSIZE | SWP_NOACTIVATE;
    if !moved {
        flags |= SWP_NOMOVE;
    }
    if aligned {
        flags |= SWP_NOZORDER;
    }
    if !visible {
        flags |= SWP_SHOWWINDOW;
    }
    let after = if aligned { std::ptr::null_mut() } else { body };
    // SAFETY: both windows live on this thread.
    unsafe {
        SetWindowPos(shadow, after, x - margin, y - margin, 0, 0, flags);
    }
}

/// Signed distance from (`px`, `py`) to a rounded rectangle given by its center, half extents
/// and corner radius.
fn rounded_distance(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, radius: f32) -> f32 {
    let qx = (px - cx).abs() - (hx - radius);
    let qy = (py - cy).abs() - (hy - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - radius
}

/// Logistic approximation of the complementary normal CDF: the coverage a gaussian blur of
/// `sigma` gives at signed distance `distance` outside an edge.
fn blurred(distance: f32, sigma: f32) -> f32 {
    1.0 / (1.0 + (1.702 * distance / sigma).exp())
}

#[allow(clippy::too_many_arguments)]
fn render_pixels(
    width: i32,
    height: i32,
    margin: i32,
    radius: i32,
    scale: f32,
    dark: bool,
    draw_rim: bool,
) -> Option<(i32, i32, Vec<u32>)> {
    let (total_w, total_h) = (width + 2 * margin, height + 2 * margin);
    if total_w <= 0 || total_h <= 0 {
        return None;
    }
    let (cx, cy) = (total_w as f32 / 2.0, total_h as f32 / 2.0);
    let (hx, hy) = (width as f32 / 2.0, height as f32 / 2.0);
    let radius_f = radius as f32;
    // Key light below the window and a tight ambient contact shadow.
    let (key_alpha, ambient_alpha) = if dark { (0.55, 0.35) } else { (0.30, 0.14) };
    let key_offset = 6.0 * scale;
    let key_sigma = 9.0 * scale;
    let ambient_sigma = 1.5 * scale;
    // The rim covers a GDI region's 1-bit staircase when DirectComposition clipping is unavailable.
    let (rim_rgb, rim_alpha) = if !draw_rim {
        (0.0, 0.0)
    } else if dark {
        (255.0, 0.14)
    } else {
        (0.0, 0.16)
    };
    let mut pixels = vec![0u32; (total_w * total_h) as usize];
    // Pixels inside the rounded body core have body_dist <= -1.5 - radius, where both
    // outside shadow coverage and rim alpha are identically zero.
    let inner_x = (margin >= 0 && radius >= 0)
        .then(|| {
            let left = margin + radius + 1;
            let right = total_w - margin - radius - 1;
            (left < right).then_some(left..right)
        })
        .flatten();
    let inner_y = (margin >= 0 && radius >= 0)
        .then(|| {
            let top = margin + radius + 1;
            let bottom = total_h - margin - radius - 1;
            (top < bottom).then_some(top..bottom)
        })
        .flatten();
    let shade = |pixels: &mut [u32], row: i32, column: i32| {
        let py = row as f32 + 0.5;
        let px = column as f32 + 0.5;
        let body_dist = rounded_distance(px, py, cx, cy, hx, hy, radius_f);
        let key = rounded_distance(px, py, cx, cy + key_offset, hx, hy, radius_f);
        let shadow_alpha = (key_alpha * blurred(key, key_sigma)
            + ambient_alpha * blurred(body_dist, ambient_sigma))
        .min(1.0);
        // Transparent over the body: only what lies outside the rounded shape shows.
        let outside = (body_dist + 0.5).clamp(0.0, 1.0);
        let shadow_alpha = shadow_alpha * outside;
        let rim = rim_alpha * (1.0 - (body_dist - 0.25).abs()).clamp(0.0, 1.0);
        let alpha = rim + shadow_alpha * (1.0 - rim);
        if alpha <= 0.0 {
            return;
        }
        let color = (rim * rim_rgb).round().clamp(0.0, 255.0) as u32;
        let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u32;
        pixels[(row * total_w + column) as usize] =
            (a << 24) | (color << 16) | (color << 8) | color;
    };
    for row in 0..total_h {
        if let Some(skip_x) = inner_x
            .as_ref()
            .filter(|_| inner_y.as_ref().is_some_and(|rows| rows.contains(&row)))
        {
            for column in (0..skip_x.start).chain(skip_x.end..total_w) {
                shade(&mut pixels, row, column);
            }
        } else {
            for column in 0..total_w {
                shade(&mut pixels, row, column);
            }
        }
    }
    Some((total_w, total_h, pixels))
}

#[allow(clippy::too_many_arguments)]
/// Renders and shows the shadow directly behind `body` for a body of `width` x `height` device
/// pixels at (`x`, `y`). When `draw_rim` is true (GDI `SetWindowRgn` fallback), paints an
/// antialiased rim over the 1-bit region staircase; when DirectComposition GPU rounded clipping
/// is active, GPUI paints its own antialiased contour directly and `draw_rim` is false.
pub(super) fn render(
    shadow: *mut c_void,
    body: *mut c_void,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    margin: i32,
    radius: i32,
    scale: f32,
    dark: bool,
    draw_rim: bool,
) -> bool {
    let Some((total_w, total_h, pixels)) =
        render_pixels(width, height, margin, radius, scale, dark, draw_rim)
    else {
        return false;
    };
    let _guard = SyncGuard::enter();
    // SAFETY: a top-down 32-bit DIB of the exact size receives the premultiplied pixels and is
    // handed to UpdateLayeredWindow; every GDI object created here is released before return.
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let memory = CreateCompatibleDC(screen);
        let info = BitmapInfoHeader {
            size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            width: total_w,
            height: -total_h,
            planes: 1,
            bit_count: 32,
            compression: 0,
            size_image: 0,
            x_ppm: 0,
            y_ppm: 0,
            used: 0,
            important: 0,
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(memory, &info, 0, &mut bits, std::ptr::null_mut(), 0);
        let mut updated = 0;
        if !bitmap.is_null() && !bits.is_null() {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());
            let previous = SelectObject(memory, bitmap);
            let position = Point {
                x: x - margin,
                y: y - margin,
            };
            let size = Size {
                cx: total_w,
                cy: total_h,
            };
            let origin = Point { x: 0, y: 0 };
            let blend = BlendFunction {
                op: 0,
                flags: 0,
                alpha: 255,
                format: 1,
            };
            updated = UpdateLayeredWindow(
                shadow, screen, &position, &size, memory, &origin, 0, &blend, ULW_ALPHA,
            );
            SelectObject(memory, previous);
            DeleteObject(bitmap);
        }
        DeleteDC(memory);
        ReleaseDC(std::ptr::null_mut(), screen);
        if updated != 0 {
            match_topmost_band(shadow, body);
            SetWindowPos(
                shadow,
                body,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_render_pixels(
        width: i32,
        height: i32,
        margin: i32,
        radius: i32,
        scale: f32,
        dark: bool,
        draw_rim: bool,
    ) -> Vec<u32> {
        let (total_w, total_h) = (width + 2 * margin, height + 2 * margin);
        let (cx, cy) = (total_w as f32 / 2.0, total_h as f32 / 2.0);
        let (hx, hy) = (width as f32 / 2.0, height as f32 / 2.0);
        let radius = radius as f32;
        let (key_alpha, ambient_alpha) = if dark { (0.55, 0.35) } else { (0.30, 0.14) };
        let key_offset = 6.0 * scale;
        let key_sigma = 9.0 * scale;
        let ambient_sigma = 1.5 * scale;
        let (rim_rgb, rim_alpha) = if !draw_rim {
            (0.0, 0.0)
        } else if dark {
            (255.0, 0.14)
        } else {
            (0.0, 0.16)
        };
        let mut pixels = vec![0u32; (total_w * total_h) as usize];
        for row in 0..total_h {
            let py = row as f32 + 0.5;
            for column in 0..total_w {
                let px = column as f32 + 0.5;
                let body_dist = rounded_distance(px, py, cx, cy, hx, hy, radius);
                let key = rounded_distance(px, py, cx, cy + key_offset, hx, hy, radius);
                let shadow_alpha = (key_alpha * blurred(key, key_sigma)
                    + ambient_alpha * blurred(body_dist, ambient_sigma))
                .min(1.0);
                let outside = (body_dist + 0.5).clamp(0.0, 1.0);
                let shadow_alpha = shadow_alpha * outside;
                let rim = rim_alpha * (1.0 - (body_dist - 0.25).abs()).clamp(0.0, 1.0);
                let alpha = rim + shadow_alpha * (1.0 - rim);
                if alpha <= 0.0 {
                    continue;
                }
                let color = (rim * rim_rgb).round().clamp(0.0, 255.0) as u32;
                let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u32;
                pixels[(row * total_w + column) as usize] =
                    (a << 24) | (color << 16) | (color << 8) | color;
            }
        }
        pixels
    }

    #[test]
    fn inner_skip_is_bit_identical_to_full_scan_across_sizes_radii_and_scales() {
        let cases = [
            (12, 12, 6, 0, 1.0),
            (19, 17, 10, 4, 1.0),
            (101, 79, 28, 8, 1.25),
            (240, 160, 28, 12, 1.5),
            (420, 300, 42, 24, 2.0),
        ];
        for (width, height, margin, radius, scale) in cases {
            for dark in [false, true] {
                for draw_rim in [false, true] {
                    let (_, _, actual) =
                        render_pixels(width, height, margin, radius, scale, dark, draw_rim)
                            .expect("non-empty shadow bitmap");
                    let expected = reference_render_pixels(
                        width, height, margin, radius, scale, dark, draw_rim,
                    );
                    assert_eq!(
                        actual, expected,
                        "mismatch for size=({width}x{height}), margin={margin}, radius={radius}, scale={scale}, dark={dark}, draw_rim={draw_rim}"
                    );
                }
            }
        }
    }
}
