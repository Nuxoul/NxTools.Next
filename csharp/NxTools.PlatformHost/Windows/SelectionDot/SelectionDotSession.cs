using System.Diagnostics;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows.SelectionDot;

/// <summary>
/// Pipe-session owner for Selection Dot: guarantees hook uninstall and passive
/// surface hiding when the Desktop connection closes.
/// </summary>
internal sealed class SelectionDotSession : IAsyncDisposable
{
    private readonly SelectionDotHookMonitor _monitor;
    private readonly IPlatformLog _log;
    private readonly Func<long, int, int, int, int, bool, WindowsCommandResult> _prepareSurface;
    private readonly Func<long, WindowsCommandResult> _hideSurface;
    private readonly Func<string, WindowsCommandResult> _openRegistry;
    private readonly Func<string, string?, WindowsCommandResult> _openBrowser;
    private readonly object _surfaceGate = new();
    private ulong _lastGeneration;
    private long _visibleWindowHandle;
    private int _stopped;

    public SelectionDotSession(
        uint desktopProcessId,
        WindowsPlatformAdapter adapter,
        Func<ProtocolEnvelope, bool> publishEnvelope,
        IPlatformLog log)
        : this(
            desktopProcessId,
            new SelectionDotTextCapture(adapter, log),
            publishEnvelope,
            log,
            WindowsPlatformAdapter.PrepareSelectionDotWindow,
            WindowsPlatformAdapter.HideSelectionDotWindow,
            path => SelectionDotNativeActions.OpenRegistryPath(path),
            (url, browser) => SelectionDotNativeActions.OpenBrowserUrl(url, browser))
    {
    }

    internal SelectionDotSession(
        uint desktopProcessId,
        SelectionDotTextCapture textCapture,
        Func<ProtocolEnvelope, bool> publishEnvelope,
        IPlatformLog log,
        Func<long, int, int, int, int, bool, WindowsCommandResult> prepareSurface,
        Func<long, WindowsCommandResult> hideSurface,
        Func<string, WindowsCommandResult> openRegistry,
        Func<string, string?, WindowsCommandResult> openBrowser)
    {
        _log = log;
        _prepareSurface = prepareSurface;
        _hideSurface = hideSurface;
        _openRegistry = openRegistry;
        _openBrowser = openBrowser;
        _monitor = new SelectionDotHookMonitor(
            desktopProcessId,
            textCapture,
            payload =>
            {
                if (Volatile.Read(ref _stopped) != 0) return;
                _ = publishEnvelope(SelectionDotContract.CreateCapturedEnvelope(payload));
            },
            reason =>
            {
                if (Volatile.Read(ref _stopped) != 0) return;
                _ = publishEnvelope(SelectionDotContract.CreateDismissEnvelope(reason));
            },
            (active, error, code) =>
            {
                if (Volatile.Read(ref _stopped) != 0) return;
                _log.Write(active ? "info" : "warning", "selection_dot.hook.health", null, new Dictionary<string, object?>
                {
                    ["active"] = active,
                    ["error"] = error,
                    ["native_error_code"] = code
                });
                _ = publishEnvelope(SelectionDotContract.CreateHookHealthEnvelope(active, error, code));
            },
            log);
    }

    public Task<WindowsCommandResult> DispatchAsync(ProtocolEnvelope envelope, CancellationToken cancellationToken)
    {
        if (Volatile.Read(ref _stopped) != 0 || cancellationToken.IsCancellationRequested)
            return Task.FromResult(new WindowsCommandResult(false, "session_stopped"));

        var started = Stopwatch.GetTimestamp();
        if (!SelectionDotContract.TryParseCommand(
                envelope,
                out var action,
                out var configure,
                out var surface,
                out var hide,
                out var openRegistry,
                out var openBrowser,
                out var parseError))
        {
            return Task.FromResult(new WindowsCommandResult(false, parseError ?? "invalid_request"));
        }

        WindowsCommandResult result = action switch
        {
            "configure" when configure is not null => HandleConfigure(configure),
            "prepare_surface" when surface is not null => HandlePrepareSurface(surface),
            "hide_surface" when hide is not null => HandleHideSurface(hide),
            "open_registry_path" when openRegistry is not null => _openRegistry(openRegistry.Path),
            "open_browser_url" when openBrowser is not null => _openBrowser(openBrowser.Url, openBrowser.CustomBrowserPath),
            _ => new WindowsCommandResult(false, "invalid_request")
        };

        _log.Write(result.Success ? "info" : "warning", $"selection_dot.command.{action}", envelope.Id, new Dictionary<string, object?>
        {
            ["success"] = result.Success,
            ["error"] = result.Error,
            ["native_error_code"] = result.NativeErrorCode,
            ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds
        });
        return Task.FromResult(result);
    }

    private WindowsCommandResult HandleConfigure(SelectionDotConfigureRequest request)
    {
        lock (_surfaceGate)
        {
            if (Volatile.Read(ref _stopped) != 0)
                return new WindowsCommandResult(false, "session_stopped");
            _monitor.Configure(request);
            if (!request.Enabled)
            {
                HideVisibleSurfaceLocked();
            }
            return new WindowsCommandResult(true);
        }
    }

    private WindowsCommandResult HandlePrepareSurface(SelectionDotSurfaceRequest request)
    {
        lock (_surfaceGate)
        {
            if (Volatile.Read(ref _stopped) != 0)
                return new WindowsCommandResult(false, "session_stopped");
            if (request.Generation != 0 && request.Generation < _lastGeneration)
                return new WindowsCommandResult(true);
            if (request.Generation > _lastGeneration)
                _lastGeneration = request.Generation;

            var result = _prepareSurface(
                request.WindowHandle,
                request.X,
                request.Y,
                request.Width,
                request.Height,
                request.Visible);
            if (result.Success)
            {
                _visibleWindowHandle = request.Visible ? request.WindowHandle : 0;
            }
            return result;
        }
    }

    private WindowsCommandResult HandleHideSurface(SelectionDotHideRequest request)
    {
        lock (_surfaceGate)
        {
            if (request.Generation != 0 && request.Generation < _lastGeneration)
                return new WindowsCommandResult(true);
            if (request.Generation > _lastGeneration)
                _lastGeneration = request.Generation;
            var result = _hideSurface(request.WindowHandle);
            if (_visibleWindowHandle == request.WindowHandle)
                _visibleWindowHandle = 0;
            return result;
        }
    }

    private void HideVisibleSurfaceLocked()
    {
        var hwnd = _visibleWindowHandle;
        _visibleWindowHandle = 0;
        if (hwnd != 0)
        {
            _ = _hideSurface(hwnd);
        }
    }

    private void HideVisibleSurfaceIfAny()
    {
        long hwnd;
        lock (_surfaceGate)
        {
            hwnd = _visibleWindowHandle;
            _visibleWindowHandle = 0;
        }
        if (hwnd != 0)
        {
            _ = _hideSurface(hwnd);
        }
    }

    public void Stop()
    {
        if (Interlocked.Exchange(ref _stopped, 1) != 0) return;
        _monitor.Configure(SelectionDotConfigureRequest.Disabled);
        HideVisibleSurfaceIfAny();
    }

    public ValueTask DisposeAsync()
    {
        Stop();
        _monitor.Dispose();
        return ValueTask.CompletedTask;
    }
}
