using System.Runtime.InteropServices;

namespace NxTools.PlatformHost.Windows;

internal sealed partial class WindowsPlatformAdapter
{
    private const int SelectionDotGwlStyle = -16;
    private const int SelectionDotGwlExStyle = -20;
    private const long SelectionDotWsPopup = 0x8000_0000L;
    private const long SelectionDotWsDisallowedBaseStyles = 0x40CF_0000L; // WS_CHILD | WS_OVERLAPPEDWINDOW
    private const long SelectionDotWsExTopmost = 0x0000_0008L;
    private const long SelectionDotWsExToolWindow = 0x0000_0080L;
    private const long SelectionDotWsExAppWindow = 0x0004_0000L;
    private const long SelectionDotWsExNoActivate = 0x0800_0000L;
    private const long SelectionDotRequiredExStyle =
        SelectionDotWsExTopmost | SelectionDotWsExToolWindow | SelectionDotWsExNoActivate;
    private const uint SelectionDotSwpNoSize = 0x0001;
    private const uint SelectionDotSwpNoMove = 0x0002;
    private const uint SelectionDotSwpNoZOrder = 0x0004;
    private const uint SelectionDotSwpNoActivate = 0x0010;
    private const uint SelectionDotSwpFrameChanged = 0x0020;
    private const uint SelectionDotSwpShowWindow = 0x0040;
    private const uint SelectionDotSwpHideWindow = 0x0080;
    private const uint SelectionDotSwpNoOwnerZOrder = 0x0200;

    internal IDisposable SuppressClipboardCaptureForInternalProbe(Func<uint> getPostSequence)
    {
        var window = _window;
        if (window is null) return NoopDisposable.Instance;
        window.BeginInternalClipboardProbeSuppression();
        return new ClipboardProbeSuppressionGuard(window, getPostSequence);
    }

    private sealed class NoopDisposable : IDisposable
    {
        internal static readonly NoopDisposable Instance = new();
        public void Dispose() { }
    }

    private sealed class ClipboardProbeSuppressionGuard(
        EventWindow window,
        Func<uint> getPostSequence) : IDisposable
    {
        private int _disposed;
        public void Dispose()
        {
            if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
            uint? sequence = null;
            try { sequence = getPostSequence(); } catch { }
            window.EndInternalClipboardProbeSuppression(sequence);
        }
    }

    /// <summary>
    /// Applies passive non-activating topmost tool-window styles (interactive: NOT WS_EX_TRANSPARENT),
    /// client-inset-compensated device-pixel bounds, and optional SW_SHOWNA visibility.
    /// </summary>
    internal static WindowsCommandResult PrepareSelectionDotWindow(
        long windowHandle,
        int x,
        int y,
        int width,
        int height,
        bool visible)
    {
        var hwnd = new IntPtr(windowHandle);
        if (hwnd == IntPtr.Zero || !SelectionDotIsWindow(hwnd))
        {
            return new WindowsCommandResult(false, "Selection dot window does not exist.");
        }
        if (width <= 0 || height <= 0)
        {
            return new WindowsCommandResult(false, "Selection dot dimensions must be positive.");
        }

        var styleChanged = false;
        var baseStyle = SelectionDotGetWindowLongPtrW(hwnd, SelectionDotGwlStyle).ToInt64() & 0xFFFF_FFFFL;
        var nextBaseStyle = (baseStyle & ~SelectionDotWsDisallowedBaseStyles) | SelectionDotWsPopup;
        if (nextBaseStyle != baseStyle)
        {
            Marshal.SetLastPInvokeError(0);
            var prev = SelectionDotSetWindowLongPtrW(hwnd, SelectionDotGwlStyle, new IntPtr(nextBaseStyle));
            var err = Marshal.GetLastPInvokeError();
            if (prev == IntPtr.Zero && err != 0)
            {
                return new WindowsCommandResult(false, "Failed to apply popup style to selection dot.", NativeErrorCode: err);
            }
            styleChanged = true;
        }

        var exStyle = SelectionDotGetWindowLongPtrW(hwnd, SelectionDotGwlExStyle).ToInt64() & 0xFFFF_FFFFL;
        var nextExStyle = (exStyle | SelectionDotRequiredExStyle) & ~SelectionDotWsExAppWindow;
        if (nextExStyle != exStyle)
        {
            Marshal.SetLastPInvokeError(0);
            var prev = SelectionDotSetWindowLongPtrW(hwnd, SelectionDotGwlExStyle, new IntPtr(nextExStyle));
            var err = Marshal.GetLastPInvokeError();
            if (prev == IntPtr.Zero && err != 0)
            {
                return new WindowsCommandResult(false, "Failed to apply passive ex-style to selection dot.", NativeErrorCode: err);
            }
            styleChanged = true;
        }

        // Apply bounds using client-inset compensation so GPUI logical*scale client matches exactly.
        var outerWidth = width;
        var outerHeight = height;
        if (AnchoredWindowPlacement.TryGetWindowRectangle(hwnd, out var outer) &&
            NativeMethods.TryGetClientScreenRectangle(hwnd, out var client))
        {
            var insets = NativeWindowInsets.From(outer, client);
            outerWidth = width + insets.Left + insets.Right;
            outerHeight = height + insets.Top + insets.Bottom;
        }

        var flags = SelectionDotSwpNoActivate | SelectionDotSwpNoOwnerZOrder
            | (styleChanged ? SelectionDotSwpFrameChanged : 0u)
            | (visible ? SelectionDotSwpShowWindow : SelectionDotSwpHideWindow);
        if (!SelectionDotSetWindowPos(hwnd, new IntPtr(-1), x, y, outerWidth, outerHeight, flags))
        {
            return new WindowsCommandResult(
                false,
                "Failed to position selection dot window.",
                NativeErrorCode: Marshal.GetLastPInvokeError());
        }
        return SelectionDotIsWindowVisible(hwnd) == visible
            ? new WindowsCommandResult(true)
            : new WindowsCommandResult(false, "Selection dot visibility did not match request.");
    }

    internal static WindowsCommandResult HideSelectionDotWindow(long windowHandle)
    {
        var hwnd = new IntPtr(windowHandle);
        if (hwnd == IntPtr.Zero || !SelectionDotIsWindow(hwnd))
        {
            return new WindowsCommandResult(true);
        }
        var flags = SelectionDotSwpNoMove | SelectionDotSwpNoSize | SelectionDotSwpNoZOrder |
            SelectionDotSwpNoActivate | SelectionDotSwpNoOwnerZOrder | SelectionDotSwpHideWindow;
        if (!SelectionDotSetWindowPos(hwnd, IntPtr.Zero, 0, 0, 0, 0, flags))
        {
            return new WindowsCommandResult(
                false,
                "Failed to hide selection dot window.",
                NativeErrorCode: Marshal.GetLastPInvokeError());
        }
        return SelectionDotIsWindowVisible(hwnd)
            ? new WindowsCommandResult(false, "Selection dot remained visible after hide.")
            : new WindowsCommandResult(true);
    }

    [DllImport("user32.dll", EntryPoint = "IsWindow")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SelectionDotIsWindow(IntPtr hWnd);

    [DllImport("user32.dll", EntryPoint = "IsWindowVisible")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SelectionDotIsWindowVisible(IntPtr hWnd);

    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW", SetLastError = true)]
    private static extern IntPtr SelectionDotGetWindowLongPtrW(IntPtr hWnd, int index);

    [DllImport("user32.dll", EntryPoint = "SetWindowLongPtrW", SetLastError = true)]
    private static extern IntPtr SelectionDotSetWindowLongPtrW(IntPtr hWnd, int index, IntPtr value);

    [DllImport("user32.dll", EntryPoint = "SetWindowPos", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SelectionDotSetWindowPos(
        IntPtr hWnd,
        IntPtr hWndInsertAfter,
        int x,
        int y,
        int cx,
        int cy,
        uint uFlags);
}
