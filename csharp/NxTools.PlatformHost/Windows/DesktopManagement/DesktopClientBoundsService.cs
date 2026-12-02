using System.Runtime.InteropServices;
using System.Text.Json;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows.DesktopManagement;

internal readonly record struct DesktopRect(int Left, int Top, int Right, int Bottom)
{
    internal bool IsValid => (long)Right - Left is > 0 and <= int.MaxValue &&
        (long)Bottom - Top is > 0 and <= int.MaxValue;
}

internal sealed record DesktopClientBoundsReply(ushort Version, Guid OperationId, Guid SessionId, ulong Generation,
    long SourceWindowHandle, DesktopRect ActualBounds, DesktopRect OuterBounds, uint Dpi, bool Visible);

internal static class DesktopClientBoundsService
{
    internal static WindowsCommandResult Apply(DesktopManagementCommand.ApplyClientBounds command, uint peerProcessId,
        Action? registerOwnedWindow = null, Action<string, string>? onDiagnostic = null)
    {
        var ownerError = new WindowMaterialNative().ValidateWindow(command.SourceWindowHandle, peerProcessId);
        if (peerProcessId == 0 || peerProcessId != command.SourceProcessId || ownerError != 0)
            return Failed("desktop_management_invalid_owner", ownerError != 0 ? ownerError : 5);
        // Registration precedes every possible native mutation, including failed/partial applies.
        // Only the connection's authenticated peer and a real owned HWND can reach this point.
        registerOwnedWindow?.Invoke();
        var previousDpi = SetThreadDpiAwarenessContext(new nint(-4));
        if (previousDpi == 0) return Failed("desktop_management_bounds_dpi_failed", Marshal.GetLastPInvokeError());
        try
        {
            var window = new nint(command.SourceWindowHandle);
            var target = command.Bounds;
            // A move onto another DPI can change the real frame during WM_DPICHANGED.
            // Recompute from observed client/outer geometry, with at most two corrections.
            for (var attempt = 0; attempt < 3; attempt++)
            {
                if (!TryRead(window, out var outer, out var client))
                    return Failed("desktop_management_bounds_read_failed", Marshal.GetLastPInvokeError());
                var x = (long)target.Left - (client.Left - (long)outer.Left);
                var y = (long)target.Top - (client.Top - (long)outer.Top);
                var width = (long)target.Right - target.Left + (outer.Right - (long)outer.Left) - (client.Right - (long)client.Left);
                var height = (long)target.Bottom - target.Top + (outer.Bottom - (long)outer.Top) - (client.Bottom - (long)client.Top);
                if (x is < int.MinValue or > int.MaxValue || y is < int.MinValue or > int.MaxValue ||
                    width is <= 0 or > int.MaxValue || height is <= 0 or > int.MaxValue)
                    return Failed("desktop_management_bounds_out_of_range", 87);
                // Expanded drawers promote to HWND_TOPMOST above normal apps; collapsed edge tabs
                // strip WS_EX_TOPMOST (GPUI PopUp starts topmost) and sink behind normal windows.
                // No SHOWWINDOW or activation mutation; hidden stays hidden until frame-qualified reveal.
                if (command.Topmost)
                {
                    if (!SetWindowPos(window, new nint(-1), (int)x, (int)y, (int)width, (int)height, 0x0010 | 0x0020))
                        return Failed("desktop_management_bounds_apply_failed", Marshal.GetLastPInvokeError());
                    if ((GetWindowLongPtrW(window, -20).ToInt64() & 0x00000008L) == 0)
                    {
                        // Windows 11 can ignore HWND_TOPMOST when combined with move/size/frame-changed
                        // from a non-activating cross-process call; retry pure Z-order promotion alone.
                        _ = SetWindowPos(window, new nint(0), 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010);
                        _ = SetWindowPos(window, new nint(-1), 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010);
                    }
                }
                else
                {
                    if ((GetWindowLongPtrW(window, -20).ToInt64() & 0x00000008L) != 0)
                        _ = SetWindowPos(window, new nint(-2), 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010);
                    if (!SetWindowPos(window, new nint(1), (int)x, (int)y, (int)width, (int)height, 0x0010 | 0x0020))
                        return Failed("desktop_management_bounds_apply_failed", Marshal.GetLastPInvokeError());
                }
                if (!TryRead(window, out outer, out client))
                    return Failed("desktop_management_bounds_read_failed", Marshal.GetLastPInvokeError());
                var id = command.Identity;
                var dpi = GetDpiForWindow(window);
                var actualTopmost = (GetWindowLongPtrW(window, -20).ToInt64() & 0x00000008L) != 0;
                var reply = new DesktopClientBoundsReply(id.Version, id.OperationId, id.SessionId, id.Generation,
                    command.SourceWindowHandle, client, outer, dpi, IsWindowVisible(window));
                var data = JsonSerializer.Serialize(reply, JsonDefaults.Options);
                var geometryOk = client == target && dpi is >= 48 and <= 960;
                if (geometryOk && actualTopmost == command.Topmost) return new(true, Data: data);
                if (attempt == 2)
                {
                    // If Windows blocked WS_EX_TOPMOST on an expanded drawer whose exact client bounds
                    // and DPI are confirmed, keep the window usable at HWND_TOP and log the deferral
                    // instead of hiding the basket with a hard bounds failure.
                    if (command.Topmost && geometryOk && !actualTopmost)
                    {
                        _ = SetWindowPos(window, new nint(0), 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010);
                        onDiagnostic?.Invoke("bounds.topmost_deferred", "desktop_management_topmost_deferred");
                        return new(true, Data: data);
                    }
                    return new(false, "desktop_management_bounds_mismatch", Data: data, NativeErrorCode: 13);
                }
                if (geometryOk && actualTopmost != command.Topmost) Thread.Sleep(10);
            }
            return Failed("desktop_management_bounds_mismatch", 13);
        }
        finally { _ = SetThreadDpiAwarenessContext(previousDpi); }
    }

    internal static bool IsOwned(long window, uint peerProcessId) =>
        new WindowMaterialNative().ValidateWindow(window, peerProcessId) == 0;

    internal static WindowsCommandResult HideOwned(long window, uint peerProcessId)
    {
        var ownerError = new WindowMaterialNative().ValidateWindow(window, peerProcessId);
        if (ownerError != 0) return Failed("desktop_management_hide_invalid_owner", ownerError);
        _ = ShowWindow(new nint(window), 0); // SW_HIDE neither activates nor changes another window's policy.
        return !IsWindowVisible(new nint(window)) ? new(true) : Failed("desktop_management_hide_failed", 13);
    }

    private static WindowsCommandResult Failed(string category, int nativeCode) => new(false, category, NativeErrorCode: nativeCode);
    private static bool TryRead(nint window, out DesktopRect outer, out DesktopRect client)
    {
        outer = client = default;
        if (!GetWindowRect(window, out var frame) || !GetClientRect(window, out var content)) return false;
        var origin = new NativePoint();
        if (!ClientToScreen(window, ref origin)) return false;
        outer = new(frame.Left, frame.Top, frame.Right, frame.Bottom);
        client = new(origin.X + content.Left, origin.Y + content.Top, origin.X + content.Right, origin.Y + content.Bottom);
        return true;
    }
    [StructLayout(LayoutKind.Sequential)] private struct NativeRect { internal int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] private struct NativePoint { internal int X, Y; }
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)] private static extern nint SetThreadDpiAwarenessContext(nint context);
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)] private static extern bool GetWindowRect(nint window, out NativeRect rect);
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)] private static extern bool GetClientRect(nint window, out NativeRect rect);
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)] private static extern bool ClientToScreen(nint window, ref NativePoint point);
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)] private static extern bool SetWindowPos(nint window, nint after, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern nint GetWindowLongPtrW(nint window, int index);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern uint GetDpiForWindow(nint window);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern bool IsWindowVisible(nint window);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern bool ShowWindow(nint window, int command);
}
