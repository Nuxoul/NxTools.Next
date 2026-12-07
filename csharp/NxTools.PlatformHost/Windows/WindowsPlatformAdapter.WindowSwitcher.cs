using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows;

internal sealed record SwitchableWindowEntry(
    long WindowHandle,
    uint ProcessId,
    string Title,
    string ProcessName,
    string? ExecutablePath,
    bool IsMinimized,
    bool IsForeground);

internal sealed record SwitchableWindowList(IReadOnlyList<SwitchableWindowEntry> Items);

internal interface IWindowSwitcherBackend
{
    IntPtr GetForegroundWindow();
    IntPtr GetShellWindow();
    IReadOnlyList<IntPtr> EnumerateTopLevelWindows();
    bool IsWindow(IntPtr window);
    bool IsWindowVisible(IntPtr window);
    bool IsIconic(IntPtr window);
    bool IsWindowCloaked(IntPtr window);
    long GetWindowLongExStyle(IntPtr window);
    IntPtr GetWindowOwner(IntPtr window);
    string GetWindowTitle(IntPtr window);
    string GetWindowClassName(IntPtr window);
    uint GetWindowProcessId(IntPtr window, out uint threadId);
    (string ProcessName, string? ExecutablePath) ResolveProcessMetadata(uint processId);
    uint GetCurrentThreadId();
    bool AttachThreadInput(uint idAttach, uint idAttachTo, bool attach);
    bool ShowWindow(IntPtr window, int showCommand);
    bool BringWindowToTop(IntPtr window);
    bool SetForegroundWindow(IntPtr window);
    IntPtr GetRootAncestor(IntPtr window);
    int GetLastWin32Error();
}

internal sealed class NativeWindowSwitcherBackend : IWindowSwitcherBackend
{
    private const int GwlExStyle = -20;
    private const uint GwOwner = 4;
    private const uint GaRoot = 2;
    private const int DwmWaCloaked = 14;
    private const uint ProcessQueryLimitedInformation = 0x1000;

    private delegate bool EnumWindowsProc(IntPtr hwnd, IntPtr lParam);

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool EnumWindows(EnumWindowsProc callback, IntPtr lParam);

    [DllImport("user32.dll")]
    private static extern IntPtr GetForegroundWindow();

    [DllImport("user32.dll")]
    private static extern IntPtr GetShellWindow();

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsWindow(IntPtr window);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsWindowVisible(IntPtr window);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsIconic(IntPtr window);

    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")]
    private static extern IntPtr GetWindowLongPtr(IntPtr window, int index);

    [DllImport("user32.dll")]
    private static extern IntPtr GetWindow(IntPtr window, uint command);

    [DllImport("user32.dll")]
    private static extern IntPtr GetAncestor(IntPtr window, uint flags);

    [DllImport("user32.dll")]
    private static extern int GetWindowTextLengthW(IntPtr window);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetWindowTextW(IntPtr window, StringBuilder buffer, int maxCount);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetClassNameW(IntPtr window, StringBuilder buffer, int maxCount);

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, [MarshalAs(UnmanagedType.Bool)] bool attach);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool ShowWindow(IntPtr window, int showCommand);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool BringWindowToTop(IntPtr window);

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetForegroundWindow(IntPtr window);

    [DllImport("dwmapi.dll")]
    private static extern int DwmGetWindowAttribute(IntPtr window, int attribute, out int value, int size);

    [DllImport("kernel32.dll")]
    private static extern uint GetCurrentThreadId();

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr OpenProcess(uint desiredAccess, [MarshalAs(UnmanagedType.Bool)] bool inheritHandle, uint processId);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool QueryFullProcessImageNameW(IntPtr process, uint flags, StringBuilder exeName, ref int size);

    [DllImport("kernel32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseHandle(IntPtr handle);

    IntPtr IWindowSwitcherBackend.GetForegroundWindow() => GetForegroundWindow();
    IntPtr IWindowSwitcherBackend.GetShellWindow() => GetShellWindow();

    public IReadOnlyList<IntPtr> EnumerateTopLevelWindows()
    {
        var handles = new List<IntPtr>();
        _ = EnumWindows((hwnd, _) =>
        {
            handles.Add(hwnd);
            return true;
        }, IntPtr.Zero);
        return handles;
    }

    bool IWindowSwitcherBackend.IsWindow(IntPtr window) => IsWindow(window);
    bool IWindowSwitcherBackend.IsWindowVisible(IntPtr window) => IsWindowVisible(window);
    bool IWindowSwitcherBackend.IsIconic(IntPtr window) => IsIconic(window);

    public bool IsWindowCloaked(IntPtr window) =>
        DwmGetWindowAttribute(window, DwmWaCloaked, out var cloaked, sizeof(int)) == 0 && cloaked != 0;

    public long GetWindowLongExStyle(IntPtr window) => GetWindowLongPtr(window, GwlExStyle).ToInt64();
    public IntPtr GetWindowOwner(IntPtr window) => GetWindow(window, GwOwner);
    public IntPtr GetRootAncestor(IntPtr window) => GetAncestor(window, GaRoot);

    public string GetWindowTitle(IntPtr window)
    {
        var length = GetWindowTextLengthW(window);
        if (length <= 0)
        {
            return string.Empty;
        }
        var capacity = Math.Min(length + 1, 1024);
        var buffer = new StringBuilder(capacity);
        var copied = GetWindowTextW(window, buffer, capacity);
        return copied > 0 ? buffer.ToString() : string.Empty;
    }

    public string GetWindowClassName(IntPtr window)
    {
        var buffer = new StringBuilder(128);
        var copied = GetClassNameW(window, buffer, buffer.Capacity);
        return copied > 0 ? buffer.ToString() : string.Empty;
    }

    public uint GetWindowProcessId(IntPtr window, out uint threadId)
    {
        threadId = GetWindowThreadProcessId(window, out var processId);
        return processId;
    }

    public (string ProcessName, string? ExecutablePath) ResolveProcessMetadata(uint processId)
    {
        if (processId == 0)
        {
            return (string.Empty, null);
        }

        string? executablePath = null;
        var processHandle = OpenProcess(ProcessQueryLimitedInformation, false, processId);
        if (processHandle != IntPtr.Zero)
        {
            try
            {
                var buffer = new StringBuilder(1024);
                var size = buffer.Capacity;
                if (QueryFullProcessImageNameW(processHandle, 0, buffer, ref size) && size > 0)
                {
                    executablePath = buffer.ToString();
                }
            }
            finally
            {
                _ = CloseHandle(processHandle);
            }
        }

        var processName = !string.IsNullOrWhiteSpace(executablePath)
            ? Path.GetFileNameWithoutExtension(executablePath)
            : string.Empty;
        if (string.IsNullOrEmpty(processName))
        {
            try
            {
                using var process = Process.GetProcessById((int)processId);
                processName = process.ProcessName;
            }
            catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or Win32Exception)
            {
                processName = string.Empty;
            }
        }

        return (processName, executablePath);
    }

    uint IWindowSwitcherBackend.GetCurrentThreadId() => GetCurrentThreadId();
    bool IWindowSwitcherBackend.AttachThreadInput(uint idAttach, uint idAttachTo, bool attach) =>
        AttachThreadInput(idAttach, idAttachTo, attach);
    bool IWindowSwitcherBackend.ShowWindow(IntPtr window, int showCommand) => ShowWindow(window, showCommand);
    bool IWindowSwitcherBackend.BringWindowToTop(IntPtr window) => BringWindowToTop(window);
    bool IWindowSwitcherBackend.SetForegroundWindow(IntPtr window) => SetForegroundWindow(window);
    public int GetLastWin32Error() => Marshal.GetLastWin32Error();
}

internal sealed class WindowSwitcherService
{
    private const long WsExToolWindow = 0x00000080L;
    private const long WsExAppWindow = 0x00040000L;
    private const long WsExNoActivate = 0x08000000L;
    private const int SwRestore = 9;

    private static readonly HashSet<string> ShellHostClasses = new(StringComparer.OrdinalIgnoreCase)
    {
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "DV2ControlHost",
    };

    private readonly IWindowSwitcherBackend _backend;
    private readonly uint _hostProcessId;

    public WindowSwitcherService(IWindowSwitcherBackend? backend = null, uint? hostProcessId = null)
    {
        _backend = backend ?? new NativeWindowSwitcherBackend();
        _hostProcessId = hostProcessId ?? (uint)Environment.ProcessId;
    }

    public WindowsCommandResult QuerySwitchableWindows(
        Guid correlationId,
        IPlatformLog? log,
        CancellationToken cancellationToken)
    {
        var started = Stopwatch.GetTimestamp();
        WriteLog(log, "info", "quick_launch.window_switcher.enumerate.start", correlationId, new Dictionary<string, object?>
        {
            ["host_process_id"] = _hostProcessId
        });

        try
        {
            cancellationToken.ThrowIfCancellationRequested();
            var foreground = _backend.GetForegroundWindow();
            var shellWindow = _backend.GetShellWindow();
            var handles = _backend.EnumerateTopLevelWindows();
            var processCache = new Dictionary<uint, (string ProcessName, string? ExecutablePath)>();
            var items = new List<SwitchableWindowEntry>(handles.Count);

            foreach (var hwnd in handles)
            {
                cancellationToken.ThrowIfCancellationRequested();
                if (hwnd == IntPtr.Zero || hwnd == shellWindow || !_backend.IsWindow(hwnd) || !_backend.IsWindowVisible(hwnd))
                {
                    continue;
                }

                if (_backend.IsWindowCloaked(hwnd))
                {
                    continue;
                }

                var exStyle = _backend.GetWindowLongExStyle(hwnd);
                if ((exStyle & WsExNoActivate) != 0)
                {
                    continue;
                }
                var isAppWindow = (exStyle & WsExAppWindow) != 0;
                if ((exStyle & WsExToolWindow) != 0 && !isAppWindow)
                {
                    continue;
                }
                if (_backend.GetWindowOwner(hwnd) != IntPtr.Zero && !isAppWindow)
                {
                    continue;
                }

                var className = _backend.GetWindowClassName(hwnd);
                if (ShellHostClasses.Contains(className))
                {
                    continue;
                }

                var title = _backend.GetWindowTitle(hwnd).Trim();
                if (string.IsNullOrEmpty(title))
                {
                    continue;
                }

                var processId = _backend.GetWindowProcessId(hwnd, out _);
                if (processId == 0 || processId == _hostProcessId)
                {
                    continue;
                }

                if (!processCache.TryGetValue(processId, out var metadata))
                {
                    metadata = _backend.ResolveProcessMetadata(processId);
                    processCache[processId] = metadata;
                }

                var root = _backend.GetRootAncestor(hwnd);
                var isForeground = hwnd == foreground || (root != IntPtr.Zero && root == _backend.GetRootAncestor(foreground));
                items.Add(new SwitchableWindowEntry(
                    WindowHandle: hwnd.ToInt64(),
                    ProcessId: processId,
                    Title: title,
                    ProcessName: metadata.ProcessName,
                    ExecutablePath: metadata.ExecutablePath,
                    IsMinimized: _backend.IsIconic(hwnd),
                    IsForeground: isForeground));
            }

            var payload = JsonSerializer.Serialize(new SwitchableWindowList(items), JsonDefaults.Options);
            WriteLog(log, "info", "quick_launch.window_switcher.enumerate.terminal", correlationId, new Dictionary<string, object?>
            {
                ["success"] = true,
                ["window_count"] = items.Count,
                ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds
            });
            return new WindowsCommandResult(true, Data: payload);
        }
        catch (OperationCanceledException)
        {
            WriteLog(log, "info", "quick_launch.window_switcher.enumerate.terminal", correlationId, new Dictionary<string, object?>
            {
                ["success"] = false,
                ["error"] = "cancelled",
                ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds
            });
            return new WindowsCommandResult(false, "cancelled");
        }
        catch (Exception ex)
        {
            var nativeError = _backend.GetLastWin32Error();
            WriteLog(log, "warning", "quick_launch.window_switcher.enumerate.terminal", correlationId, new Dictionary<string, object?>
            {
                ["success"] = false,
                ["error"] = ex.Message,
                ["native_error_code"] = nativeError,
                ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds
            });
            return new WindowsCommandResult(false, "window_enumeration_failed", NativeErrorCode: nativeError == 0 ? null : nativeError);
        }
    }

    public WindowsCommandResult SwitchToWindow(
        SwitchToWindowCommand command,
        Guid correlationId,
        IPlatformLog? log,
        CancellationToken cancellationToken)
    {
        var started = Stopwatch.GetTimestamp();
        WriteLog(log, "info", "quick_launch.window_switcher.activate.start", correlationId, new Dictionary<string, object?>
        {
            ["window_handle"] = command.WindowHandle,
            ["restore_minimized"] = command.RestoreMinimized
        });

        if (command.WindowHandle <= 0)
        {
            WriteTerminalActivate(log, correlationId, command.WindowHandle, false, false, "invalid_window_handle", null, started);
            return new WindowsCommandResult(false, "invalid_window_handle");
        }

        if (cancellationToken.IsCancellationRequested)
        {
            WriteTerminalActivate(log, correlationId, command.WindowHandle, false, false, "cancelled", null, started);
            return new WindowsCommandResult(false, "cancelled");
        }

        var target = new IntPtr(command.WindowHandle);
        if (!_backend.IsWindow(target))
        {
            var err = _backend.GetLastWin32Error();
            WriteTerminalActivate(log, correlationId, command.WindowHandle, false, false, "window_not_found", err == 0 ? null : err, started);
            return new WindowsCommandResult(false, "window_not_found", NativeErrorCode: err == 0 ? null : err);
        }

        var restoredMinimized = false;
        if (command.RestoreMinimized && _backend.IsIconic(target))
        {
            _ = _backend.ShowWindow(target, SwRestore);
            restoredMinimized = true;
        }

        var currentThread = _backend.GetCurrentThreadId();
        var targetProcess = _backend.GetWindowProcessId(target, out var targetThread);
        var foreground = _backend.GetForegroundWindow();
        uint foregroundThread = foreground == IntPtr.Zero
            ? 0
            : GetThreadIdSafe(foreground);

        var attachedTarget = targetThread != 0 && targetThread != currentThread
            && _backend.AttachThreadInput(currentThread, targetThread, true);
        var attachedForeground = foregroundThread != 0
            && foregroundThread != currentThread
            && foregroundThread != targetThread
            && _backend.AttachThreadInput(currentThread, foregroundThread, true);

        bool setForegroundResult;
        int? nativeError = null;
        try
        {
            _ = _backend.BringWindowToTop(target);
            setForegroundResult = _backend.SetForegroundWindow(target);
            if (!setForegroundResult)
            {
                var err = _backend.GetLastWin32Error();
                if (err != 0)
                {
                    nativeError = err;
                }
            }
        }
        finally
        {
            if (attachedForeground)
            {
                _ = _backend.AttachThreadInput(currentThread, foregroundThread, false);
            }
            if (attachedTarget)
            {
                _ = _backend.AttachThreadInput(currentThread, targetThread, false);
            }
        }

        var isForegroundNow = IsTargetForeground(target);
        var succeeded = setForegroundResult || isForegroundNow;
        if (!succeeded && nativeError is null)
        {
            var err = _backend.GetLastWin32Error();
            if (err != 0)
            {
                nativeError = err;
            }
        }

        var errorText = succeeded ? null : "window_activation_failed";
        WriteLog(log, succeeded ? "info" : "warning", "quick_launch.window_switcher.activate.terminal", correlationId, new Dictionary<string, object?>
        {
            ["window_handle"] = command.WindowHandle,
            ["target_process_id"] = targetProcess,
            ["restored_minimized"] = restoredMinimized,
            ["attached_target_thread"] = attachedTarget,
            ["attached_foreground_thread"] = attachedForeground,
            ["is_foreground"] = isForegroundNow,
            ["success"] = succeeded,
            ["error"] = errorText,
            ["native_error_code"] = nativeError,
            ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds
        });

        return succeeded
            ? new WindowsCommandResult(true)
            : new WindowsCommandResult(false, errorText, NativeErrorCode: nativeError);
    }

    private uint GetThreadIdSafe(IntPtr window)
    {
        _ = _backend.GetWindowProcessId(window, out var threadId);
        return threadId;
    }

    private bool IsTargetForeground(IntPtr target)
    {
        var foreground = _backend.GetForegroundWindow();
        if (foreground == target)
        {
            return true;
        }
        if (foreground == IntPtr.Zero || target == IntPtr.Zero)
        {
            return false;
        }
        var targetRoot = _backend.GetRootAncestor(target);
        var foregroundRoot = _backend.GetRootAncestor(foreground);
        return targetRoot != IntPtr.Zero && targetRoot == foregroundRoot;
    }

    private static void WriteTerminalActivate(
        IPlatformLog? log,
        Guid correlationId,
        long windowHandle,
        bool restoredMinimized,
        bool success,
        string? error,
        int? nativeErrorCode,
        long startedTimestamp) =>
        WriteLog(log, success ? "info" : "warning", "quick_launch.window_switcher.activate.terminal", correlationId, new Dictionary<string, object?>
        {
            ["window_handle"] = windowHandle,
            ["restored_minimized"] = restoredMinimized,
            ["success"] = success,
            ["error"] = error,
            ["native_error_code"] = nativeErrorCode,
            ["elapsed_ms"] = Stopwatch.GetElapsedTime(startedTimestamp).TotalMilliseconds
        });

    private static void WriteLog(
        IPlatformLog? log,
        string level,
        string eventName,
        Guid correlationId,
        Dictionary<string, object?> fields)
    {
        if (log is null)
        {
            return;
        }
        try
        {
            log.Write(level, eventName, correlationId, fields);
        }
        catch
        {
            // Diagnostics must never fail window switching.
        }
    }
}

internal sealed partial class WindowsPlatformAdapter
{
    private readonly WindowSwitcherService _windowSwitcher = new();

    public WindowsCommandResult QuerySwitchableWindows(
        Guid correlationId,
        CancellationToken cancellationToken) =>
        _windowSwitcher.QuerySwitchableWindows(correlationId, _log, cancellationToken);

    public WindowsCommandResult SwitchToWindow(
        SwitchToWindowCommand command,
        Guid correlationId,
        CancellationToken cancellationToken) =>
        _windowSwitcher.SwitchToWindow(command, correlationId, _log, cancellationToken);
}
