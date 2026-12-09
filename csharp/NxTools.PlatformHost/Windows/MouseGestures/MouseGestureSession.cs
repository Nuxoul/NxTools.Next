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
    private readonly Func<long, int, int, int, int, bool, WindowsCommandResult> _prepareOverlay;
    private readonly Func<long, WindowsCommandResult> _hideOverlay;
    private readonly object _overlaySync = new();
    private ulong _lastOverlayGeneration;
    private long _visibleOverlayHandle;
    private Guid _activeGestureSessionId;
    private readonly Queue<Guid> _endedSessionOrder = new();
    private readonly HashSet<Guid> _endedSessions = [];
    private int _stopped;

    public MouseGestureSession(
        uint desktopProcessId,
        Func<ProtocolEnvelope, bool> publishEnvelope,
        IPlatformLog log)
        : this(
            desktopProcessId,
            publishEnvelope,
            log,
            WindowsPlatformAdapter.PrepareGestureOverlayWindow,
            WindowsPlatformAdapter.HideGestureOverlayWindow)
    {
    }

    internal MouseGestureSession(
        uint desktopProcessId,
        Func<ProtocolEnvelope, bool> publishEnvelope,
        IPlatformLog log,
        Func<long, int, int, int, int, bool, WindowsCommandResult> prepareOverlay,
        Func<long, WindowsCommandResult> hideOverlay)
    {
        _log = log;
        _prepareOverlay = prepareOverlay;
        _hideOverlay = hideOverlay;
        _monitor = new MouseGestureHookMonitor(
            desktopProcessId,
            payload =>
            {
                if (Volatile.Read(ref _stopped) != 0) return;
                ObserveGestureLifecycle(payload);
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

    internal void ObserveGestureLifecycle(MouseGestureEventPayload payload)
    {
        long handleToHide = 0;
        ulong generationSnapshot = 0;
        var correlationId = payload.SessionId;
        var reason = payload.Phase;
        lock (_overlaySync)
        {
            switch (payload.Phase)
            {
                case "started":
                case "trail":
                case "updated":
                    if (payload.SessionId != Guid.Empty && !_endedSessions.Contains(payload.SessionId))
                    {
                        _activeGestureSessionId = payload.SessionId;
                    }
                    break;
                case "committed":
                case "cancelled":
                case "hook_health":
                    if (payload.SessionId != Guid.Empty)
                    {
                        RecordEndedSessionLocked(payload.SessionId);
                        if (_activeGestureSessionId == payload.SessionId)
                        {
                            _activeGestureSessionId = Guid.Empty;
                        }
                    }
                    else
                    {
                        _activeGestureSessionId = Guid.Empty;
                    }
                    handleToHide = _visibleOverlayHandle;
                    generationSnapshot = _lastOverlayGeneration;
                    if (handleToHide != 0)
                    {
                        _visibleOverlayHandle = 0;
                    }
                    break;
            }
        }
        if (handleToHide != 0)
        {
            // Never invoke cross-process SetWindowPos synchronously on the WH_MOUSE_LL callback thread.
            _ = Task.Run(() => ForceHideOverlayHandle(handleToHide, generationSnapshot, correlationId, reason));
        }
    }

    private void RecordEndedSessionLocked(Guid sessionId)
    {
        if (!_endedSessions.Add(sessionId))
        {
            return;
        }
        _endedSessionOrder.Enqueue(sessionId);
        while (_endedSessionOrder.Count > 64)
        {
            _endedSessions.Remove(_endedSessionOrder.Dequeue());
        }
    }

    private WindowsCommandResult HandlePrepareOverlay(MouseGesturePrepareOverlayRequest overlay, Guid correlationId)
    {
        lock (_overlaySync)
        {
            if (Volatile.Read(ref _stopped) != 0)
            {
                return new WindowsCommandResult(false, "mouse_gestures_stopped");
            }
            if (overlay.Generation > 0 && overlay.Generation < _lastOverlayGeneration)
            {
                _log.Write(
                    "info",
                    "mouse_gestures.overlay.stale_ignored",
                    correlationId,
                    new Dictionary<string, object?>
                    {
                        ["generation"] = overlay.Generation,
                        ["latest_generation"] = _lastOverlayGeneration,
                        ["visible"] = overlay.Visible
                    });
                return new WindowsCommandResult(true);
            }
            if (overlay.Visible
                && overlay.SessionId is { } sessionId
                && sessionId != Guid.Empty
                && _endedSessions.Contains(sessionId))
            {
                if (overlay.Generation > _lastOverlayGeneration)
                {
                    _lastOverlayGeneration = overlay.Generation;
                }
                _log.Write(
                    "info",
                    "mouse_gestures.overlay.ended_session_ignored",
                    correlationId,
                    new Dictionary<string, object?>
                    {
                        ["generation"] = overlay.Generation,
                        ["session_id"] = sessionId
                    });
                return new WindowsCommandResult(true);
            }
            if (overlay.Generation > _lastOverlayGeneration)
            {
                _lastOverlayGeneration = overlay.Generation;
            }

            var result = _prepareOverlay(
                overlay.WindowHandle,
                overlay.X,
                overlay.Y,
                overlay.Width,
                overlay.Height,
                overlay.Visible);
            if (result.Success)
            {
                var wasVisible = _visibleOverlayHandle == overlay.WindowHandle;
                _visibleOverlayHandle = overlay.Visible ? overlay.WindowHandle : 0;
                if (overlay.Visible && !wasVisible)
                {
                    _log.Write(
                        "info",
                        "mouse_gestures.overlay.shown",
                        correlationId,
                        new Dictionary<string, object?>
                        {
                            ["generation"] = overlay.Generation,
                            ["width"] = overlay.Width,
                            ["height"] = overlay.Height
                        });
                }
            }
            else
            {
                _log.Write(
                    "warning",
                    "mouse_gestures.overlay.prepare_failed",
                    correlationId,
                    new Dictionary<string, object?>
                    {
                        ["generation"] = overlay.Generation,
                        ["visible"] = overlay.Visible,
                        ["native_error_code"] = result.NativeErrorCode ?? 0
                    });
            }
            return result;
        }
    }

    private WindowsCommandResult HandleHideOverlay(MouseGestureHideOverlayRequest hide, Guid correlationId)
    {
        lock (_overlaySync)
        {
            if (hide.Generation > 0 && hide.Generation < _lastOverlayGeneration)
            {
                return new WindowsCommandResult(true);
            }
            if (hide.Generation > _lastOverlayGeneration)
            {
                _lastOverlayGeneration = hide.Generation;
            }
            var wasVisible = _visibleOverlayHandle == hide.WindowHandle;
            var result = _hideOverlay(hide.WindowHandle);
            if (result.Success && _visibleOverlayHandle == hide.WindowHandle)
            {
                _visibleOverlayHandle = 0;
            }
            if (wasVisible || !result.Success)
            {
                _log.Write(
                    result.Success ? "info" : "warning",
                    "mouse_gestures.overlay.hidden",
                    correlationId,
                    new Dictionary<string, object?>
                    {
                        ["generation"] = hide.Generation,
                        ["success"] = result.Success,
                        ["native_error_code"] = result.NativeErrorCode ?? 0
                    });
            }
            return result;
        }
    }

    private void ForceHideTrackedOverlay(Guid correlationId, string reason)
    {
        long handleToHide;
        ulong generationSnapshot;
        lock (_overlaySync)
        {
            _activeGestureSessionId = Guid.Empty;
            handleToHide = _visibleOverlayHandle;
            generationSnapshot = _lastOverlayGeneration;
            _visibleOverlayHandle = 0;
        }
        if (handleToHide != 0)
        {
            ForceHideOverlayHandle(handleToHide, generationSnapshot, correlationId, reason);
        }
    }

    private void ForceHideOverlayHandle(long handle, ulong expectedGeneration, Guid correlationId, string reason)
    {
        lock (_overlaySync)
        {
            if (Volatile.Read(ref _stopped) == 0
                && (_activeGestureSessionId != Guid.Empty || _lastOverlayGeneration > expectedGeneration))
            {
                return;
            }
            if (_visibleOverlayHandle == handle)
            {
                _visibleOverlayHandle = 0;
            }
            var result = _hideOverlay(handle);
            _log.Write(
                result.Success ? "info" : "warning",
                "mouse_gestures.overlay.auto_hidden",
                correlationId,
                new Dictionary<string, object?>
                {
                    ["reason"] = reason,
                    ["success"] = result.Success,
                    ["native_error_code"] = result.NativeErrorCode ?? 0
                });
        }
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
                if (!configure.Enabled || configure.Paused)
                {
                    ForceHideTrackedOverlay(request.Id, configure.Paused ? "paused" : "disabled");
                }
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
                HandlePrepareOverlay(overlay, request.Id)),
            MouseGestureHideOverlayRequest hide => Task.FromResult(
                HandleHideOverlay(hide, request.Id)),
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
        ForceHideTrackedOverlay(Guid.Empty, "session_stopped");
    }

    public ValueTask DisposeAsync()
    {
        Stop();
        _monitor.Dispose();
        return ValueTask.CompletedTask;
    }
}
