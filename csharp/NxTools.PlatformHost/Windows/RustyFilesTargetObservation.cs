using System.Diagnostics;
using System.Runtime.InteropServices;

namespace NxTools.PlatformHost.Windows;

internal sealed record RustyFilesObservationHost(IntPtr Root, uint ProcessId, bool Visible);

internal interface IRustyFilesTargetPlatform
{
    IReadOnlyList<RustyFilesObservationHost> CaptureHosts();

    bool TryReadActiveState(
        RustyFilesObservationHost host,
        out RustyFilesActiveState state,
        out string? errorCode,
        out int? nativeErrorCode);

    bool TryInspectBrowserDirectory(
        RustyFilesObservationHost host,
        out string? directory,
        out int? nativeErrorCode);
}

// Read-only active-view observation over RustyFiles' per-PID `rustyfiles-nav-<PID>` control pipe.
// Reuses ExplorerShellActivation's shared target matcher: folder-only reads can only confirm
// explicit directory entry (`enterDirectory == true`), never file selection.
internal sealed class RustyFilesTargetObservation(
    bool enterDirectory,
    IRustyFilesTargetPlatform platform,
    Action<string>? stageChanged = null,
    Action<int>? nativeFailure = null) : IExplorerTargetObservationPlatform
{
    public IEnumerable<ExplorerTargetView> ReadActiveViews()
    {
        var views = new List<ExplorerTargetView>();
        try
        {
            var hosts = platform.CaptureHosts();
            if (hosts.Count == 0)
            {
                return views;
            }
            Report("observation_rustyfiles_hosts_present");
            foreach (var host in hosts)
            {
                if (host.Root == IntPtr.Zero || !host.Visible)
                {
                    continue;
                }
                if (platform.TryReadActiveState(host, out var state, out var errorCode, out var nativeCode))
                {
                    if (!Path.IsPathFullyQualified(state.Directory))
                    {
                        continue;
                    }
                    var selected = new List<string>(state.SelectedPaths.Count);
                    foreach (var item in state.SelectedPaths)
                    {
                        if (Path.IsPathFullyQualified(item))
                        {
                            selected.Add(item);
                        }
                    }
                    Report("observation_rustyfiles_active_state_ready");
                    views.Add(new ExplorerTargetView(host.Root, host.Root, true, state.Directory, selected));
                    continue;
                }

                // Older RustyFiles builds without GET_ACTIVE_STATE can still confirm explicit directory entry via INSPECT.
                if (enterDirectory &&
                    string.Equals(errorCode, "invalid_request", StringComparison.Ordinal) &&
                    platform.TryInspectBrowserDirectory(host, out var legacyDirectory, out var legacyNativeCode) &&
                    !string.IsNullOrEmpty(legacyDirectory) &&
                    Path.IsPathFullyQualified(legacyDirectory))
                {
                    Report("observation_rustyfiles_legacy_directory_ready");
                    views.Add(new ExplorerTargetView(host.Root, host.Root, true, legacyDirectory, []));
                    continue;
                }

                if (nativeCode is int code && code != 0)
                {
                    RecordFailure(code);
                }
            }
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or
            InvalidOperationException or ArgumentException or System.ComponentModel.Win32Exception)
        {
            Report("observation_rustyfiles_read_failed");
            RecordFailure(error.HResult);
        }
        return views;
    }

    private void Report(string stage)
    {
        try { stageChanged?.Invoke(stage); }
        catch { /* Diagnostics cannot alter observation. */ }
    }

    private void RecordFailure(int code)
    {
        try { nativeFailure?.Invoke(code); }
        catch { /* Diagnostics cannot alter observation. */ }
    }
}

internal sealed class NativeRustyFilesTargetPlatform(Action<string>? stageChanged = null) : IRustyFilesTargetPlatform
{
    private const int GwlExStyle = -20;
    private const long WsExToolWindow = 0x00000080L;
    private const int TotalBudgetMs = 800;
    private const int ConnectTimeoutMs = 100;
    private const int TotalTimeoutMs = 200;
    private readonly Stopwatch _budget = Stopwatch.StartNew();

    public IReadOnlyList<RustyFilesObservationHost> CaptureHosts()
    {
        var hosts = new List<RustyFilesObservationHost>();
        var currentSession = Process.GetCurrentProcess().SessionId;
        EnumWindows((window, _) =>
        {
            if (hosts.Count >= 64 || _budget.ElapsedMilliseconds >= TotalBudgetMs)
            {
                return false;
            }
            if (!IsWindowVisible(window))
            {
                return true;
            }
            var exStyle = GetWindowLongPtr(window, GwlExStyle).ToInt64();
            if ((exStyle & WsExToolWindow) != 0)
            {
                return true;
            }
            try
            {
                GetWindowThreadProcessId(window, out var processId);
                if (processId == 0)
                {
                    return true;
                }
                using var process = Process.GetProcessById(checked((int)processId));
                if (process.SessionId != currentSession ||
                    !RustyFilesFileManagerOperations.IsRustyFilesProcessName(process.ProcessName))
                {
                    return true;
                }
                hosts.Add(new RustyFilesObservationHost(window, processId, true));
            }
            catch (Exception error) when (error is System.ComponentModel.Win32Exception or InvalidOperationException or
                ArgumentException or UnauthorizedAccessException)
            {
                Report("observation_rustyfiles_host_identity_failed");
            }
            return true;
        }, IntPtr.Zero);
        return hosts;
    }

    public bool TryReadActiveState(
        RustyFilesObservationHost host,
        out RustyFilesActiveState state,
        out string? errorCode,
        out int? nativeErrorCode)
    {
        state = default;
        errorCode = null;
        nativeErrorCode = null;
        var remaining = TotalBudgetMs - (int)_budget.ElapsedMilliseconds;
        if (remaining <= 0)
        {
            return false;
        }
        return RustyFilesNavClient.TryGetActiveState(
            RustyFilesNavProtocol.PipeName(host.ProcessId),
            host.Root.ToInt64(),
            Math.Min(ConnectTimeoutMs, remaining),
            Math.Min(TotalTimeoutMs, remaining),
            out state,
            out errorCode,
            out _,
            out nativeErrorCode);
    }

    public bool TryInspectBrowserDirectory(
        RustyFilesObservationHost host,
        out string? directory,
        out int? nativeErrorCode)
    {
        directory = null;
        nativeErrorCode = null;
        var remaining = TotalBudgetMs - (int)_budget.ElapsedMilliseconds;
        if (remaining <= 0)
        {
            return false;
        }
        if (!RustyFilesNavClient.TryInspect(
                RustyFilesNavProtocol.PipeName(host.ProcessId),
                host.Root.ToInt64(),
                Math.Min(ConnectTimeoutMs, remaining),
                Math.Min(TotalTimeoutMs, remaining),
                out var inspection,
                out _,
                out nativeErrorCode))
        {
            return false;
        }
        if (inspection.Kind != RustyFilesWindowKind.Browser || string.IsNullOrEmpty(inspection.CurrentDirectory))
        {
            return false;
        }
        directory = inspection.CurrentDirectory;
        return true;
    }

    private void Report(string stage)
    {
        try { stageChanged?.Invoke(stage); }
        catch { /* Diagnostics cannot alter observation. */ }
    }

    private delegate bool EnumWindowsProc(IntPtr window, IntPtr lParam);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool EnumWindows(EnumWindowsProc callback, IntPtr lParam);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsWindowVisible(IntPtr window);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);

    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW", SetLastError = true)]
    private static extern IntPtr GetWindowLongPtr(IntPtr window, int index);
}
