using System.Diagnostics;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows.MouseGestures;

/// <summary>
/// Pipe-session owner for mouse gestures; guarantees hook uninstall on disconnect.
/// </summary>
internal sealed class MouseGestureSession : IAsyncDisposable
{
    private readonly MouseGestureHookMonitor _monitor;
    private readonly IPlatformLog _log;
    private int _stopped;

    public MouseGestureSession(
        uint desktopProcessId,
        Func<ProtocolEnvelope, bool> publishEnvelope,
        IPlatformLog log)
    {
        _log = log;
        _monitor = new MouseGestureHookMonitor(
            desktopProcessId,
            payload =>
            {
                if (Volatile.Read(ref _stopped) != 0) return;
                // Never log high-frequency trail events.
                if (payload.Phase is "committed" or "cancelled" or "hook_health")
                {
                    _log.Write(
                        payload.Phase == "hook_health" ? "warning" : "info",
                        $"mouse_gestures.gesture.{payload.Phase}",
                        payload.SessionId,
                        new Dictionary<string, object?>
                        {
                            ["pattern"] = payload.Pattern,
                            ["reason"] = payload.Reason,
                            ["native_error_code"] = payload.NativeErrorCode
                        });
                }
                _ = publishEnvelope(MouseGestureContract.CreateEventEnvelope(payload));
            },
            log);
    }

    public Task<WindowsCommandResult> DispatchAsync(ProtocolEnvelope request, CancellationToken cancellationToken)
    {
        object parsed;
        try
        {
            parsed = MouseGestureContract.ParseCommand(request);
        }
        catch (Exception error)
        {
            return Task.FromResult(new WindowsCommandResult(false, error.Message));
        }

        if (Volatile.Read(ref _stopped) != 0 || cancellationToken.IsCancellationRequested)
        {
            return Task.FromResult(new WindowsCommandResult(false, "mouse_gestures_stopped"));
        }

        return parsed switch
        {
            MouseGestureConfigureRequest configure => Task.Run(() =>
            {
                var started = Stopwatch.GetTimestamp();
                var result = _monitor.ApplyConfiguration(configure, request.Id);
                _log.Write(
                    result.Success ? "info" : "warning",
                    "mouse_gestures.configure.completed",
                    request.Id,
                    new Dictionary<string, object?>
                    {
                        ["enabled"] = configure.Enabled,
                        ["paused"] = configure.Paused,
                        ["trigger_button"] = configure.TriggerButton.ToString().ToLowerInvariant(),
                        ["track_trail"] = configure.TrackTrail,
                        ["excluded_count"] = configure.ExcludedProcesses.Count,
                        ["suppress_in_fullscreen"] = configure.SuppressInFullscreen,
                        ["success"] = result.Success,
                        ["native_error_code"] = result.NativeErrorCode ?? 0,
                        ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds
                    });
                return result;
            }, cancellationToken),
            MouseGestureExecuteRequest execute => Task.Run(
                () => MouseGestureActionExecutor.Execute(execute, request.Id, _log),
                cancellationToken),
            MouseGesturePrepareOverlayRequest overlay => Task.FromResult(
                WindowsPlatformAdapter.PrepareGestureOverlayWindow(
                    overlay.WindowHandle,
                    overlay.X,
                    overlay.Y,
                    overlay.Width,
                    overlay.Height,
                    overlay.Visible)),
            MouseGestureHideOverlayRequest hide => Task.FromResult(
                WindowsPlatformAdapter.HideGestureOverlayWindow(hide.WindowHandle)),
            _ => Task.FromResult(new WindowsCommandResult(false, "Unsupported mouse gesture request."))
        };
    }

    public void Stop()
    {
        if (Interlocked.Exchange(ref _stopped, 1) != 0)
        {
            return;
        }
        _monitor.Stop();
    }

    public ValueTask DisposeAsync()
    {
        Stop();
        _monitor.Dispose();
        return ValueTask.CompletedTask;
    }
}
