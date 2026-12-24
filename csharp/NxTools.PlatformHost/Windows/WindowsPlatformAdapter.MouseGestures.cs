using System.Runtime.InteropServices;

namespace NxTools.PlatformHost.Windows;

internal sealed partial class WindowsPlatformAdapter
{
    private const int GestureGwlStyle = -16;
    private const int GestureGwlExStyle = -20;
    private const long GestureWsPopup = 0x8000_0000L;
    private const long GestureWsDisallowedBaseStyles = 0x40CF_0000L; // WS_CHILD | WS_OVERLAPPEDWINDOW
    private const long GestureWsExTopmost = 0x0000_0008L;
    private const long GestureWsExTransparent = 0x0000_0020L;
    private const long GestureWsExToolWindow = 0x0000_0080L;
    private const long GestureWsExAppWindow = 0x0004_0000L;
    private const long GestureWsExLayered = 0x0008_0000L;
    private const long GestureWsExNoActivate = 0x0800_0000L;
    private const long GestureOverlayRequiredExStyle =
        GestureWsExTopmost | GestureWsExLayered | GestureWsExTransparent | GestureWsExToolWindow | GestureWsExNoActivate;
    private const uint GestureLwaAlpha = 0x0000_0002;
    private const int GestureSwHide = 0;
    private const uint GestureSwpNoSize = 0x0001;
    private const uint GestureSwpNoMove = 0x0002;
    private const uint GestureSwpNoZOrder = 0x0004;
    private const uint GestureSwpNoActivate = 0x0010;
    private const uint GestureSwpFrameChanged = 0x0020;
    private const uint GestureSwpShowWindow = 0x0040;
    private const uint GestureSwpHideWindow = 0x0080;
    private const uint GestureSwpNoOwnerZOrder = 0x0200;

    internal static CursorMonitorSnapshot? QueryCurrentCursorMonitor() =>
        NativeMethods.GetCursorLocation().Monitor;

    internal static CursorMonitorSnapshot? QueryMonitorAtPoint(int x, int y) =>
        NativeMethods.GetMonitorAtPoint(x, y);

    internal static bool TryActivateTargetWindow(IntPtr target, IntPtr focus) =>
        NativeMethods.ActivateWindow(target, focus);

    internal static WindowsCommandResult ToggleTargetWindowMaximized(IntPtr target) =>
        NativeMethods.ToggleWindowMaximized(target);

    internal static WindowsCommandResult ToggleTargetWindowTopmost(IntPtr target)
    {
        var state = NativeMethods.CaptureWindowPresentation(target);
        if (!state.Exists)
        {
            return new WindowsCommandResult(false, "Target window does not exist.");
        }
        return NativeMethods.SetWindowTopmost(target, !state.Topmost);
    }

    internal static WindowsCommandResult PrepareGestureOverlayWindow(
        long windowHandle,
        int x,
        int y,
        int width,
        int height,
        bool visible)
    {
        var hwnd = new IntPtr(windowHandle);
        if (hwnd == IntPtr.Zero || !GestureIsWindow(hwnd))
        {
            return new WindowsCommandResult(false, "Gesture overlay window does not exist.");
        }

        var styleChanged = false;
        var baseStyle = GestureGetWindowLongPtrW(hwnd, GestureGwlStyle).ToInt64() & 0xFFFF_FFFFL;
        var nextBaseStyle = (baseStyle & ~GestureWsDisallowedBaseStyles) | GestureWsPopup;
        if (nextBaseStyle != baseStyle)
        {
            Marshal.SetLastPInvokeError(0);
            var previousBase = GestureSetWindowLongPtrW(hwnd, GestureGwlStyle, new IntPtr(nextBaseStyle));
            var err = Marshal.GetLastPInvokeError();
            if (previousBase == IntPtr.Zero && err != 0)
            {
                return new WindowsCommandResult(false, "Failed to apply popup style to gesture overlay.", NativeErrorCode: err);
            }
            styleChanged = true;
        }

        var style = GestureGetWindowLongPtrW(hwnd, GestureGwlExStyle).ToInt64() & 0xFFFF_FFFFL;
        var nextStyle = (style | GestureOverlayRequiredExStyle) & ~GestureWsExAppWindow;
        var addedLayered = (style & GestureWsExLayered) == 0;
        if (nextStyle != style)
        {
            Marshal.SetLastPInvokeError(0);
            var previous = GestureSetWindowLongPtrW(hwnd, GestureGwlExStyle, new IntPtr(nextStyle));
            var err = Marshal.GetLastPInvokeError();
            if (previous == IntPtr.Zero && err != 0)
            {
                return new WindowsCommandResult(false, "Failed to style gesture overlay.", NativeErrorCode: err);
            }
            styleChanged = true;
        }
        // WS_EX_TRANSPARENT only passes cross-process pointer hit-testing through on layered windows.
        if (addedLayered && !GestureSetLayeredWindowAttributes(hwnd, 0, 255, GestureLwaAlpha))
        {
            return new WindowsCommandResult(
                false,
                "Failed to initialize layered gesture overlay.",
                NativeErrorCode: Marshal.GetLastPInvokeError());
        }

        var flags = GestureSwpNoActivate | GestureSwpNoOwnerZOrder
            | (styleChanged ? GestureSwpFrameChanged : 0u)
            | (visible ? GestureSwpShowWindow : GestureSwpHideWindow);
        if (!GestureSetWindowPos(hwnd, new IntPtr(-1), x, y, width, height, flags))
        {
            return new WindowsCommandResult(false, "Failed to position gesture overlay.", NativeErrorCode: Marshal.GetLastPInvokeError());
        }
        return GestureIsWindowVisible(hwnd) == visible
            ? new WindowsCommandResult(true)
            : new WindowsCommandResult(false, "Gesture overlay visibility did not match the request.");
    }

    internal static bool HasClickThroughOverlayStyles(long windowHandle)
    {
        var hwnd = new IntPtr(windowHandle);
        if (hwnd == IntPtr.Zero || !GestureIsWindow(hwnd))
        {
            return false;
        }
        var baseStyle = GestureGetWindowLongPtrW(hwnd, GestureGwlStyle).ToInt64() & 0xFFFF_FFFFL;
        var exStyle = GestureGetWindowLongPtrW(hwnd, GestureGwlExStyle).ToInt64() & 0xFFFF_FFFFL;
        return (baseStyle & GestureWsPopup) == GestureWsPopup
            && (baseStyle & GestureWsDisallowedBaseStyles) == 0
            && (exStyle & GestureOverlayRequiredExStyle) == GestureOverlayRequiredExStyle
            && (exStyle & GestureWsExAppWindow) == 0;
    }

    internal static WindowsCommandResult HideGestureOverlayWindow(long windowHandle)
    {
        var hwnd = new IntPtr(windowHandle);
        if (hwnd == IntPtr.Zero || !GestureIsWindow(hwnd))
        {
            return new WindowsCommandResult(true);
        }
        var flags = GestureSwpNoMove | GestureSwpNoSize | GestureSwpNoZOrder | GestureSwpNoActivate | GestureSwpNoOwnerZOrder | GestureSwpHideWindow;
        if (!GestureSetWindowPos(hwnd, IntPtr.Zero, 0, 0, 0, 0, flags))
        {
            return new WindowsCommandResult(false, "Failed to hide gesture overlay.", NativeErrorCode: Marshal.GetLastPInvokeError());
        }
        if (GestureIsWindowVisible(hwnd))
        {
            _ = GestureShowWindow(hwnd, GestureSwHide);
        }
        return GestureIsWindowVisible(hwnd)
            ? new WindowsCommandResult(false, "Gesture overlay remained visible after hide.")
            : new WindowsCommandResult(true);
    }

    [DllImport("user32.dll", EntryPoint = "IsWindow")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GestureIsWindow(IntPtr hWnd);

    [DllImport("user32.dll", EntryPoint = "IsWindowVisible")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GestureIsWindowVisible(IntPtr hWnd);

    [DllImport("user32.dll", EntryPoint = "ShowWindow")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GestureShowWindow(IntPtr hWnd, int nCmdShow);

    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW", SetLastError = true)]
    private static extern IntPtr GestureGetWindowLongPtrW(IntPtr hWnd, int nIndex);

    [DllImport("user32.dll", EntryPoint = "SetWindowLongPtrW", SetLastError = true)]
    private static extern IntPtr GestureSetWindowLongPtrW(IntPtr hWnd, int nIndex, IntPtr dwNewLong);

    [DllImport("user32.dll", EntryPoint = "SetLayeredWindowAttributes", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GestureSetLayeredWindowAttributes(IntPtr hWnd, uint crKey, byte bAlpha, uint dwFlags);

    [DllImport("user32.dll", EntryPoint = "SetWindowPos", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GestureSetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int x, int y, int cx, int cy, uint uFlags);
}
