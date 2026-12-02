using System.Runtime.InteropServices;

namespace NxTools.PlatformHost.Windows.DesktopManagement;

internal static class DesktopTabMoveService
{
    internal static DesktopTabMoveResult Move(
        DesktopTabMoveCommand command,
        CancellationToken token,
        Func<bool>? leftButtonDown = null,
        Func<(int X, int Y)>? cursorPosition = null,
        Func<bool>? escapePressed = null)
    {
        var ownerError = new WindowMaterialNative().ValidateWindow(command.SourceWindowHandle, command.SourceProcessId);
        if (ownerError != 0) return new("failed", null, null, ownerError);
        var window = new IntPtr(command.SourceWindowHandle);
        var previousDpi = SetThreadDpiAwarenessContext(new IntPtr(-4));
        if (previousDpi == IntPtr.Zero) return new("failed", null, null, Marshal.GetLastPInvokeError());
        try
        {
            if (!TryReadClient(window, out var initial, out var nativeError)) return new("failed", null, null, nativeError);
            var pressed = leftButtonDown ?? (() => (GetAsyncKeyState(1) & 0x8000) != 0);
            if (token.IsCancellationRequested || !pressed()) return new("cancelled", initial, initial, null);
            if (!NativeFileDragService.TryReleaseSourcePointerCapture(window, out _)) return new("failed", initial, null, null);
            if (token.IsCancellationRequested || !pressed()) return new("cancelled", initial, initial, null);
            if (command.ResizeEdges != 0)
                return Resize(command, window, initial!, token, pressed, cursorPosition, escapePressed);
            using var cancellation = token.Register(() =>
            {
                // Never cancel a recycled HWND belonging to another process.
                if (new WindowMaterialNative().ValidateWindow(command.SourceWindowHandle, command.SourceProcessId) == 0)
                    _ = PostMessageW(window, 0x001f, IntPtr.Zero, IntPtr.Zero);
            });
            // This worker remains occupied until the owning HWND's actual modal handling returns.
            // A posted command is only admission and cannot certify final client geometry.
            _ = SendMessageW(window, 0x0112, new IntPtr(0xf012), IntPtr.Zero);
            if (!TryReadClient(window, out var final, out nativeError)) return new("failed", initial, null, nativeError);
            if (token.IsCancellationRequested || pressed()) return new("cancelled", initial, final, null);
            return new(initial == final ? "unchanged" : "changed", initial, final, null);
        }
        finally { _ = SetThreadDpiAwarenessContext(previousDpi); }
    }

    private static DesktopTabMoveResult Resize(
        DesktopTabMoveCommand command,
        nint window,
        DesktopTabRect initial,
        CancellationToken token,
        Func<bool> pressed,
        Func<(int X, int Y)>? cursorPosition,
        Func<bool>? escapePressed)
    {
        if (!GetWindowRect(window, out var outerRect))
            return new("failed", initial, null, Marshal.GetLastPInvokeError());
        var insetLeft = initial.Left - outerRect.Left;
        var insetTop = initial.Top - outerRect.Top;
        var insetRight = outerRect.Right - initial.Right;
        var insetBottom = outerRect.Bottom - initial.Bottom;
        var readCursor = cursorPosition ?? ReadSystemCursor;
        var readEscape = escapePressed ?? (() => (GetAsyncKeyState(0x1b) & 0x8000) != 0);
        var start = readCursor();
        var current = initial;
        var cancelled = false;
        var minWidth = command.MinWidth!.Value;
        var minHeight = command.MinHeight!.Value;
        var maxBounds = command.MaxBounds!;
        while (pressed())
        {
            if (token.IsCancellationRequested || readEscape())
            {
                cancelled = true;
                break;
            }
            var point = readCursor();
            var next = ComputeResizedRect(initial, point.X - start.X, point.Y - start.Y,
                command.ResizeEdges, minWidth, minHeight, maxBounds);
            if (next != current)
            {
                if (!ApplyResizeClientRect(window, next, insetLeft, insetTop, insetRight, insetBottom))
                    return new("failed", initial, current, Marshal.GetLastPInvokeError());
                current = next;
            }
            Thread.Sleep(8);
        }
        if (cancelled)
        {
            _ = ApplyResizeClientRect(window, initial, insetLeft, insetTop, insetRight, insetBottom);
            return new("cancelled", initial, initial, null);
        }
        if (!TryReadClient(window, out var final, out var nativeError))
            return new("failed", initial, null, nativeError);
        return new(initial == final ? "unchanged" : "changed", initial, final, null);
    }

    internal static DesktopTabRect ComputeResizedRect(
        DesktopTabRect initial, int dx, int dy, byte edges, int minWidth, int minHeight, DesktopTabRect maxBounds)
    {
        var left = initial.Left;
        var top = initial.Top;
        var right = initial.Right;
        var bottom = initial.Bottom;
        if ((edges & 1) != 0)
        {
            var maxLeft = Math.Max(maxBounds.Left, right - minWidth);
            left = Math.Clamp(initial.Left + dx, maxBounds.Left, maxLeft);
        }
        if ((edges & 2) != 0)
        {
            var minRight = Math.Min(maxBounds.Right, left + minWidth);
            right = Math.Clamp(initial.Right + dx, minRight, maxBounds.Right);
        }
        if ((edges & 4) != 0)
        {
            var maxTop = Math.Max(maxBounds.Top, bottom - minHeight);
            top = Math.Clamp(initial.Top + dy, maxBounds.Top, maxTop);
        }
        if ((edges & 8) != 0)
        {
            var minBottom = Math.Min(maxBounds.Bottom, top + minHeight);
            bottom = Math.Clamp(initial.Bottom + dy, minBottom, maxBounds.Bottom);
        }
        return new(left, top, right, bottom);
    }

    private static bool ApplyResizeClientRect(
        nint window, DesktopTabRect client, int insetLeft, int insetTop, int insetRight, int insetBottom)
    {
        var x = client.Left - insetLeft;
        var y = client.Top - insetTop;
        var width = client.Right - client.Left + insetLeft + insetRight;
        var height = client.Bottom - client.Top + insetTop + insetBottom;
        // Preserve the expanded drawer's existing topmost Z-order during live edge resize.
        return SetWindowPos(window, nint.Zero, x, y, width, height, 0x0004 | 0x0010);
    }

    private static (int X, int Y) ReadSystemCursor() =>
        GetCursorPos(out var point) ? (point.X, point.Y) : (0, 0);

    private static bool TryReadClient(nint window, out DesktopTabRect? bounds, out int? nativeError)
    {
        bounds = null;
        nativeError = null;
        if (!GetClientRect(window, out var rect)) { nativeError = Marshal.GetLastPInvokeError(); return false; }
        var origin = new NativePoint();
        if (!ClientToScreen(window, ref origin)) { nativeError = Marshal.GetLastPInvokeError(); return false; }
        bounds = new(origin.X + rect.Left, origin.Y + rect.Top, origin.X + rect.Right, origin.Y + rect.Bottom);
        return true;
    }

    [StructLayout(LayoutKind.Sequential)] private struct NativeRect { internal int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] private struct NativePoint { internal int X, Y; }
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)] private static extern nint SetThreadDpiAwarenessContext(nint context);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern short GetAsyncKeyState(int key);
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)] private static extern bool GetCursorPos(out NativePoint point);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern nint SendMessageW(nint window, uint message, nint wParam, nint lParam);
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)] private static extern bool PostMessageW(nint window, uint message, nint wParam, nint lParam);
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)] private static extern bool GetWindowRect(nint window, out NativeRect rect);
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)] private static extern bool GetClientRect(nint window, out NativeRect rect);
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)] private static extern bool ClientToScreen(nint window, ref NativePoint point);
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)] private static extern bool SetWindowPos(nint window, nint insertAfter, int x, int y, int width, int height, uint flags);
}
