use super::*;
use std::ffi::c_void;
use std::sync::Once;

const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
const WS_EX_TOPMOST: usize = 0x0000_0008;
const SW_HIDE: i32 = 0;
const SW_SHOWNOACTIVATE: i32 = 4;
const SW_SHOW: i32 = 5;
const SW_MINIMIZE: i32 = 6;
const SW_RESTORE: i32 = 9;
const GW_HWNDNEXT: u32 = 2;
const PM_REMOVE: u32 = 1;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOACTIVATE: u32 = 0x0010;

const HWND_TOP: *mut c_void = std::ptr::null_mut();
const HWND_BOTTOM: *mut c_void = 1isize as *mut c_void;
const HWND_TOPMOST: *mut c_void = (-1isize) as *mut c_void;
const HWND_NOTOPMOST: *mut c_void = (-2isize) as *mut c_void;

#[repr(C)]
struct TestWndClassExW {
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
#[derive(Default)]
struct TestMsg {
    hwnd: *mut c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt_x: i32,
    pt_y: i32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassExW(class: *const TestWndClassExW) -> u16;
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
    fn DestroyWindow(hwnd: *mut c_void) -> i32;
    fn ShowWindow(hwnd: *mut c_void, command: i32) -> i32;
    fn SetWindowPos(
        hwnd: *mut c_void,
        after: *mut c_void,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
    fn GetTopWindow(hwnd: *mut c_void) -> *mut c_void;
    fn GetWindow(hwnd: *mut c_void, cmd: u32) -> *mut c_void;
    fn IsWindow(hwnd: *mut c_void) -> i32;
    fn PeekMessageW(
        msg: *mut TestMsg,
        hwnd: *mut c_void,
        min: u32,
        max: u32,
        remove: u32,
    ) -> i32;
    fn TranslateMessage(msg: *const TestMsg) -> i32;
    fn DispatchMessageW(msg: *const TestMsg) -> isize;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
}

unsafe extern "system" fn test_wnd_proc(
    hwnd: *mut c_void,
    msg: u32,
    w: usize,
    l: isize,
) -> isize {
    // SAFETY: plain default window procedure for test host windows.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn test_class_name() -> Vec<u16> {
    "NxToolsWin10ShadowTestHost\0".encode_utf16().collect()
}

fn ensure_test_class() {
    static REGISTERED: Once = Once::new();
    REGISTERED.call_once(|| {
        let name = test_class_name();
        // SAFETY: registers a thread-local test window class once per process.
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let class = TestWndClassExW {
                size: std::mem::size_of::<TestWndClassExW>() as u32,
                style: 0,
                proc: test_wnd_proc,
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
        }
    });
}

fn create_test_window(ex_style: u32, x: i32, y: i32, w: i32, h: i32) -> *mut c_void {
    ensure_test_class();
    let name = test_class_name();
    // SAFETY: creates a hidden top-level host window owned by the test thread.
    let hwnd = unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        CreateWindowExW(
            ex_style,
            name.as_ptr(),
            name.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            x,
            y,
            w,
            h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null_mut(),
        )
    };
    assert!(!hwnd.is_null(), "test host window must be created");
    hwnd
}

struct WindowGuard(*mut c_void);
impl Drop for WindowGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: destroys the test-owned window on unwind or normal exit.
            unsafe {
                if IsWindow(self.0) != 0 {
                    DestroyWindow(self.0);
                }
            }
        }
    }
}

fn pump_messages() {
    let mut msg = TestMsg::default();
    // SAFETY: drains all queued messages for the current test thread.
    unsafe {
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn is_topmost(hwnd: *mut c_void) -> bool {
    // SAFETY: `hwnd` is a live window created by this test.
    (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as usize & WS_EX_TOPMOST) != 0
}

fn is_visible(hwnd: *mut c_void) -> bool {
    // SAFETY: `hwnd` is a live window created by this test.
    unsafe { IsWindowVisible(hwnd) != 0 }
}

fn z_order_of(targets: &[(*mut c_void, &'static str)]) -> Vec<&'static str> {
    let mut order = Vec::new();
    // SAFETY: walks the top-level window Z-order snapshot from top to bottom.
    unsafe {
        let mut current = GetTopWindow(std::ptr::null_mut());
        while !current.is_null() {
            if let Some((_, label)) = targets.iter().find(|(hwnd, _)| *hwnd == current) {
                order.push(*label);
            }
            current = GetWindow(current, GW_HWNDNEXT);
        }
    }
    order
}

fn shadow_for(body: *mut c_void) -> *mut c_void {
    let raw = with_shape(body, |shape| shape.shadow).expect("shaped body window");
    assert_ne!(raw, 0, "companion shadow window must exist");
    raw as *mut c_void
}

#[test]
fn companion_shadow_never_splits_topmost_or_stays_above_foreground_window() {
    let other = WindowGuard(create_test_window(0, 140, 140, 320, 220));
    let body = WindowGuard(create_test_window(
        WS_EX_NOREDIRECTIONBITMAP as u32,
        100,
        100,
        440,
        184,
    ));

    // SAFETY: real Win32 presentation sequence matching Download Completed / topmost framed windows.
    unsafe {
        ShowWindow(other.0, SW_SHOW);
        pump_messages();

        sync(
            body.0 as i64,
            Wanted {
                round: true,
                acrylic: None,
                dark: true,
            },
        );
        pump_messages();
        let shadow = shadow_for(body.0);

        ShowWindow(body.0, SW_SHOWNOACTIVATE);
        pump_messages();
        assert!(is_visible(shadow), "shadow should show with visible body");

        // Promote inactive body to topmost: Win32 must promote body itself, never split
        // shadow=TOPMOST while leaving body non-topmost.
        SetWindowPos(
            body.0,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        pump_messages();
        assert!(
            is_topmost(body.0),
            "companion shadow must not block WS_EX_TOPMOST on body"
        );
        assert!(
            is_topmost(shadow),
            "companion shadow must match topmost body"
        );
        assert_eq!(
            GetWindow(body.0, GW_HWNDNEXT),
            shadow,
            "shadow must sit immediately behind body"
        );
        assert_eq!(
            z_order_of(&[(body.0, "body"), (shadow, "shadow"), (other.0, "other")]),
            vec!["body", "shadow", "other"]
        );

        // Bringing another normal window to top must keep body+shadow paired above it.
        SetWindowPos(other.0, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        pump_messages();
        assert_eq!(
            z_order_of(&[(body.0, "body"), (shadow, "shadow"), (other.0, "other")]),
            vec!["body", "shadow", "other"]
        );

        // Demote body and send it to the background behind `other`: shadow must follow body
        // behind `other`, never remaining as a floating drop-shadow frame in front of `other`.
        SetWindowPos(
            body.0,
            HWND_NOTOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        pump_messages();
        assert!(!is_topmost(body.0));
        assert!(!is_topmost(shadow));
        SetWindowPos(other.0, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        pump_messages();
        assert_eq!(
            z_order_of(&[(body.0, "body"), (shadow, "shadow"), (other.0, "other")]),
            vec!["other", "body", "shadow"]
        );

        // External topmost nudge on the shadow alone must snap back behind the non-topmost body.
        SetWindowPos(
            shadow,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        pump_messages();
        assert!(!is_topmost(shadow));
        assert_eq!(
            z_order_of(&[(body.0, "body"), (shadow, "shadow"), (other.0, "other")]),
            vec!["other", "body", "shadow"]
        );

        // Raising body back to front brings shadow right behind it.
        SetWindowPos(body.0, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        pump_messages();
        assert_eq!(
            z_order_of(&[(body.0, "body"), (shadow, "shadow"), (other.0, "other")]),
            vec!["body", "shadow", "other"]
        );

        // Sinking body to HWND_BOTTOM (Desktop Management collapsed tab) sinks shadow behind it.
        SetWindowPos(
            body.0,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        pump_messages();
        assert_eq!(GetWindow(body.0, GW_HWNDNEXT), shadow);
        assert_eq!(
            z_order_of(&[(body.0, "body"), (shadow, "shadow"), (other.0, "other")]),
            vec!["other", "body", "shadow"]
        );

        // Minimize / restore and hide / show transitions must hide and restore shadow in place.
        ShowWindow(body.0, SW_MINIMIZE);
        pump_messages();
        assert!(!is_visible(shadow), "shadow must hide when body minimizes");
        ShowWindow(body.0, SW_RESTORE);
        pump_messages();
        if should_defer_restore_shadow(body.0) {
            assert!(
                !is_visible(shadow),
                "shadow must stay hidden while DWM minimize-to-restore zoom animation plays"
            );
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(450);
            while !is_visible(shadow) && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(20));
                pump_messages();
            }
        }
        assert!(is_visible(shadow), "shadow must restore with body");
        assert_eq!(GetWindow(body.0, GW_HWNDNEXT), shadow);

        ShowWindow(body.0, SW_HIDE);
        pump_messages();
        assert!(!is_visible(shadow), "shadow must hide when body hides");
        ShowWindow(body.0, SW_SHOWNOACTIVATE);
        pump_messages();
        assert!(is_visible(shadow), "shadow must reappear when body shows");
        assert_eq!(GetWindow(body.0, GW_HWNDNEXT), shadow);

        // Destroying body must destroy its unowned shadow window cleanly.
        DestroyWindow(body.0);
        pump_messages();
        assert_eq!(
            IsWindow(shadow),
            0,
            "shadow window must be destroyed when body is destroyed"
        );
    }
}

#[test]
fn multiple_shaped_windows_and_owned_popups_keep_shadows_paired_behind_their_bodies() {
    let other = WindowGuard(create_test_window(0, 180, 180, 320, 220));
    let first = WindowGuard(create_test_window(
        WS_EX_NOREDIRECTIONBITMAP as u32,
        100,
        100,
        360,
        200,
    ));
    let second = WindowGuard(create_test_window(
        WS_EX_NOREDIRECTIONBITMAP as u32,
        130,
        130,
        360,
        200,
    ));

    // SAFETY: real Win32 multi-window stacking sequence.
    unsafe {
        ShowWindow(other.0, SW_SHOW);
        for &body in &[first.0, second.0] {
            sync(
                body as i64,
                Wanted {
                    round: true,
                    acrylic: None,
                    dark: true,
                },
            );
        }
        pump_messages();
        let first_shadow = shadow_for(first.0);
        let second_shadow = shadow_for(second.0);

        ShowWindow(first.0, SW_SHOW);
        ShowWindow(second.0, SW_SHOW);
        pump_messages();
        let tracked = [
            (first.0, "first"),
            (first_shadow, "first_shadow"),
            (second.0, "second"),
            (second_shadow, "second_shadow"),
            (other.0, "other"),
        ];
        assert_eq!(
            z_order_of(&tracked),
            vec!["second", "second_shadow", "first", "first_shadow", "other"]
        );

        // Bringing first above second pulls first_shadow cleanly between first and second.
        SetWindowPos(first.0, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        pump_messages();
        assert_eq!(
            z_order_of(&tracked),
            vec!["first", "first_shadow", "second", "second_shadow", "other"]
        );

        // Promoting both to topmost keeps each shadow in the topmost band directly behind its body.
        SetWindowPos(
            first.0,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        SetWindowPos(
            second.0,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        pump_messages();
        assert!(is_topmost(first.0) && is_topmost(first_shadow));
        assert!(is_topmost(second.0) && is_topmost(second_shadow));
        assert_eq!(
            z_order_of(&tracked),
            vec!["second", "second_shadow", "first", "first_shadow", "other"]
        );

        // Bringing `other` to top cannot interleave between any body and its shadow.
        SetWindowPos(other.0, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        pump_messages();
        assert_eq!(
            z_order_of(&tracked),
            vec!["second", "second_shadow", "first", "first_shadow", "other"]
        );
    }
}

#[test]
fn restore_from_minimized_waits_for_dwm_animation_and_cancels_if_reminimized() {
    struct ForceRestoreAnimationGuard;
    impl Drop for ForceRestoreAnimationGuard {
        fn drop(&mut self) {
            TEST_FORCE_RESTORE_ANIMATION.with(|flag| flag.set(None));
        }
    }
    TEST_FORCE_RESTORE_ANIMATION.with(|flag| flag.set(Some(true)));
    let _guard = ForceRestoreAnimationGuard;

    let body = WindowGuard(create_test_window(
        WS_EX_NOREDIRECTIONBITMAP as u32,
        140,
        140,
        420,
        260,
    ));

    // SAFETY: real Win32 minimize/restore animation lifecycle on an owned test window.
    unsafe {
        sync(
            body.0 as i64,
            Wanted {
                round: true,
                acrylic: None,
                dark: true,
            },
        );
        pump_messages();
        let shadow = shadow_for(body.0);

        ShowWindow(body.0, SW_SHOW);
        pump_messages();
        assert!(is_visible(shadow), "initial show places shadow immediately");

        // Minimize hides shadow; restoring immediately keeps shadow hidden during DWM zoom.
        ShowWindow(body.0, SW_MINIMIZE);
        pump_messages();
        assert!(!is_visible(shadow));

        ShowWindow(body.0, SW_RESTORE);
        pump_messages();
        assert!(
            !is_visible(shadow),
            "shadow must not appear before restore zoom animation finishes"
        );

        // Re-minimizing during the restore window cancels the pending shadow reveal.
        ShowWindow(body.0, SW_MINIMIZE);
        pump_messages();
        std::thread::sleep(RESTORE_SHADOW_DELAY + std::time::Duration::from_millis(60));
        pump_messages();
        assert!(
            !is_visible(shadow),
            "stale restore timer must not reveal shadow after window re-minimized"
        );

        // Restoring again waits for the animation duration, then shows shadow aligned behind body.
        ShowWindow(body.0, SW_RESTORE);
        pump_messages();
        assert!(!is_visible(shadow));
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while !is_visible(shadow) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
            pump_messages();
        }
        assert!(
            is_visible(shadow),
            "shadow must appear once restore zoom animation completes"
        );
        assert_eq!(GetWindow(body.0, GW_HWNDNEXT), shadow);

        // Plain hide -> show (not minimized) still restores shadow immediately without delay.
        ShowWindow(body.0, SW_HIDE);
        pump_messages();
        assert!(!is_visible(shadow));
        ShowWindow(body.0, SW_SHOWNOACTIVATE);
        pump_messages();
        assert!(
            is_visible(shadow),
            "non-minimized hide -> show must not wait for minimize restore animation"
        );
    }
}
