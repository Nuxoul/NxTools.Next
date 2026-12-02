using System.Runtime.InteropServices;
using System.Text.Json;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows.DesktopManagement;

internal static class DesktopEnvironmentService
{
    private static readonly Guid DesktopFolder = new("B4BFCC3A-DB2C-424C-B029-7FE99A87C641");
    private static readonly Guid PublicDesktopFolder = new("C4AA340D-F20F-4863-AFEF-F87EF2E6BA25");
    private static readonly Guid DocumentsFolder = new("FDD39AD0-238F-46AF-ADB4-6C85480369C7");
    private const uint VerifyWithoutCreating = 0;
    private const uint MonitorDefaultToNull = 0;
    private const uint MonitorPrimary = 1;
    private const int EffectiveDpi = 0;
    private const int InvalidData = 13;

    internal static IReadOnlyList<string> ResolveDesktopDirectories()
    {
        var results = new List<string>(2);
        var user = ReadKnownFolder(DesktopFolder, VerifyWithoutCreating);
        if (user.Code == 0 && DesktopManagementContract.IsDesktopPath(user.Path))
            results.Add(user.Path!);
        var pub = ReadKnownFolder(PublicDesktopFolder, VerifyWithoutCreating);
        if (pub.Code == 0 && DesktopManagementContract.IsDesktopPath(pub.Path)
            && !results.Contains(pub.Path!, StringComparer.OrdinalIgnoreCase))
            results.Add(pub.Path!);
        return results;
    }

    internal static WindowsCommandResult Query() => Query(ReadKnownFolder);

    internal static WindowsCommandResult Query(Func<Guid, uint, (int Code, string? Path)> resolveFolder)
    {
        var desktop = resolveFolder(DesktopFolder, VerifyWithoutCreating);
        if (desktop.Code < 0 || !DesktopManagementContract.IsDesktopPath(desktop.Path))
            return Failed("desktop_management_desktop_directory_unavailable", desktop.Code != 0 ? desktop.Code : InvalidData);
        var documents = resolveFolder(DocumentsFolder, VerifyWithoutCreating);
        var documentsPath = documents.Code == 0 && DesktopManagementContract.IsDesktopPath(documents.Path) ? documents.Path : null;
        var publicDesktop = resolveFolder(PublicDesktopFolder, VerifyWithoutCreating);
        var publicDesktopPath = publicDesktop.Code == 0 && DesktopManagementContract.IsDesktopPath(publicDesktop.Path) ? publicDesktop.Path : null;

        if (!GetCursorPos(out var cursor)) return Failed("desktop_management_cursor_unavailable", LastError());
        var cursorMonitor = MonitorFromPoint(cursor, MonitorDefaultToNull);
        if (cursorMonitor == IntPtr.Zero) return Failed("desktop_management_cursor_monitor_unavailable", InvalidData);

        var displays = new List<DesktopDisplay>();
        var devices = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        string? cursorDevice = null;
        WindowsCommandResult? failure = null;
        bool ReadDisplay(nint monitor, nint dc, nint rect, nint data)
        {
            var info = new MonitorInfoEx { Size = (uint)Marshal.SizeOf<MonitorInfoEx>() };
            if (!GetMonitorInfoW(monitor, ref info))
            {
                failure = Failed("desktop_management_monitor_info_failed", LastError());
                return false;
            }
            var code = GetDpiForMonitor(monitor, EffectiveDpi, out var dpi, out _);
            if (code != 0 || dpi is < 48 or > 960)
            {
                failure = Failed("desktop_management_monitor_dpi_failed", code != 0 ? code : InvalidData);
                return false;
            }
            var bounds = info.Bounds.ToDesktopRect();
            var workArea = info.WorkArea.ToDesktopRect();
            if (string.IsNullOrEmpty(info.DeviceName) || !devices.Add(info.DeviceName) || !workArea.IsWithin(bounds))
            {
                failure = Failed("desktop_management_invalid_display_facts", InvalidData);
                return false;
            }
            displays.Add(new(info.DeviceName, (info.Flags & MonitorPrimary) != 0, dpi, bounds, workArea));
            if (monitor == cursorMonitor) cursorDevice = info.DeviceName;
            return true;
        }

        // No HMONITOR escapes this snapshot; only the MONITORINFOEX device name is a wire identity.
        if (!EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero, ReadDisplay, IntPtr.Zero))
            return failure ?? Failed("desktop_management_monitor_enumeration_failed", LastError());
        if (cursorDevice is null || displays.Count(display => display.IsPrimary) != 1)
            return Failed("desktop_management_invalid_display_facts", InvalidData);
        var environment = new DesktopEnvironment(documentsPath, desktop.Path!, publicDesktopPath, cursorDevice, displays);
        return new WindowsCommandResult(true, Data: JsonSerializer.Serialize(environment, JsonDefaults.Options));
    }

    private static WindowsCommandResult Failed(string category, int nativeCode) => new(false, category, NativeErrorCode: nativeCode);
    private static int LastError() => Marshal.GetLastPInvokeError() is var error && error != 0 ? error : InvalidData;

    private static (int Code, string? Path) ReadKnownFolder(Guid id, uint flags)
    {
        var code = SHGetKnownFolderPath(in id, flags, IntPtr.Zero, out var path);
        try { return (code, code == 0 ? Marshal.PtrToStringUni(path) : null); }
        finally { Marshal.FreeCoTaskMem(path); }
    }

    private sealed record DesktopEnvironment(string? DocumentsDirectory, string DesktopDirectory,
        string? PublicDesktopDirectory, string CursorDeviceName, IReadOnlyList<DesktopDisplay> Displays);
    private sealed record DesktopDisplay(string DeviceName, bool IsPrimary, uint Dpi, DesktopRect Bounds, DesktopRect WorkArea);
    private sealed record DesktopRect(int Left, int Top, int Right, int Bottom)
    {
        internal bool IsWithin(DesktopRect bounds) => Right > Left && Bottom > Top &&
            Left >= bounds.Left && Top >= bounds.Top && Right <= bounds.Right && Bottom <= bounds.Bottom;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativePoint { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)]
    private struct NativeRect
    {
        public int Left, Top, Right, Bottom;
        internal readonly DesktopRect ToDesktopRect() => new(Left, Top, Right, Bottom);
    }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct MonitorInfoEx
    {
        public uint Size;
        public NativeRect Bounds, WorkArea;
        public uint Flags;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string DeviceName;
    }

    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private delegate bool MonitorEnumProc(nint monitor, nint dc, nint rect, nint data);

    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool EnumDisplayMonitors(nint dc, nint rect, MonitorEnumProc enumerate, nint data);
    [DllImport("user32.dll", ExactSpelling = true, CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetMonitorInfoW(nint monitor, ref MonitorInfoEx info);
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetCursorPos(out NativePoint point);
    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern nint MonitorFromPoint(NativePoint point, uint flags);
    [DllImport("shcore.dll", ExactSpelling = true)]
    private static extern int GetDpiForMonitor(nint monitor, int type, out uint dpiX, out uint dpiY);
    [DllImport("shell32.dll", ExactSpelling = true)]
    private static extern int SHGetKnownFolderPath(in Guid folder, uint flags, nint token, out nint path);
}
