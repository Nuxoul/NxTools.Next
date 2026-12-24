using System.Collections.Concurrent;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Windows.Forms;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows.BlueLightFilter;

internal readonly record struct FullscreenProbeResult(bool IsFullscreen, string Reason)
{
    public static FullscreenProbeResult None => new(false, "none");
}

/// <summary>
/// Deterministic blue-light filter state machine owning backend selection, fallback,
/// smooth Kelvin interpolation, fullscreen auto-pause transitions, and display recovery.
/// Must be driven from a single thread.
/// </summary>
internal sealed class BlueLightFilterEngine
{
    private const int FullscreenTransitionMs = 300;

    private readonly IDisplayColorBackend _primary;
    private readonly IDisplayColorBackend _fallback;
    private readonly Func<FullscreenProbeResult> _probeFullscreen;
    private readonly Action<BlueLightFilterEventPayload, Guid> _publishEvent;
    private readonly IPlatformLog _log;

    private BlueLightFilterApplyRequest _desired = BlueLightFilterApplyRequest.Inactive;
    private IDisplayColorBackend? _activeBackend;
    private bool _usingFallback;
    private bool _fullscreenSuppressed;
    private int _currentKelvin = BlueLightFilterContract.MaxKelvin;
    private int _transitionStartKelvin = BlueLightFilterContract.MaxKelvin;
    private int _transitionTargetKelvin = BlueLightFilterContract.MaxKelvin;
    private long _transitionStartMs;
    private int _transitionDurationMs;
    private bool _transitioning;
    private bool _hasPublishedEvent;
    private BlueLightFilterEventPayload? _lastPublished;
    private Guid _lastCorrelationId = Guid.Empty;

    public BlueLightFilterEngine(
        IDisplayColorBackend primary,
        IDisplayColorBackend fallback,
        Func<FullscreenProbeResult> probeFullscreen,
        Action<BlueLightFilterEventPayload, Guid> publishEvent,
        IPlatformLog log)
    {
        _primary = primary;
        _fallback = fallback;
        _probeFullscreen = probeFullscreen;
        _publishEvent = publishEvent;
        _log = log;
    }

    public bool IsTransitioning => _transitioning;

    public bool NeedsFullscreenPolling => _desired.Active && _desired.SuppressInFullscreen;

    public bool IsEffectApplied => _activeBackend is not null && _desired.Active && !_fullscreenSuppressed;

    public WindowsCommandResult ApplyCommand(
        BlueLightFilterApplyRequest request,
        Guid correlationId,
        long nowMs)
    {
        var started = Stopwatch.GetTimestamp();
        _desired = request;
        _lastCorrelationId = correlationId;

        if (!request.Active)
        {
            var reset = ResetInternal("disabled", correlationId);
            EmitIfChanged(
                new BlueLightFilterEventPayload(
                    "inactive",
                    "none",
                    BlueLightFilterContract.MaxKelvin,
                    false),
                correlationId);
            return reset.Succeeded
                ? new WindowsCommandResult(true)
                : new WindowsCommandResult(
                    false,
                    "Failed to restore display color temperature.",
                    NativeErrorCode: reset.NativeErrorCode,
                    Data: reset.FailureReason);
        }

        if (request.SuppressInFullscreen)
        {
            var probe = SafeProbeFullscreen();
            if (probe.IsFullscreen)
            {
                if (!_fullscreenSuppressed)
                {
                    _fullscreenSuppressed = true;
                    _log.Write("info", "blue_light.fullscreen.changed", correlationId, new Dictionary<string, object?>
                    {
                        ["suppressed"] = true,
                        ["reason"] = probe.Reason
                    });
                }
                _transitioning = false;
                var reset = ResetBackendOnly();
                _currentKelvin = BlueLightFilterContract.MaxKelvin;
                EmitIfChanged(
                    new BlueLightFilterEventPayload(
                        "paused_fullscreen",
                        _activeBackend?.BackendKind ?? "none",
                        BlueLightFilterContract.MaxKelvin,
                        true,
                        probe.Reason),
                    correlationId);
                return reset.Succeeded
                    ? new WindowsCommandResult(true)
                    : new WindowsCommandResult(
                        false,
                        "Failed to suspend color filter in fullscreen.",
                        NativeErrorCode: reset.NativeErrorCode,
                        Data: reset.FailureReason);
            }
            if (_fullscreenSuppressed)
            {
                _fullscreenSuppressed = false;
                _log.Write("info", "blue_light.fullscreen.changed", correlationId, new Dictionary<string, object?>
                {
                    ["suppressed"] = false,
                    ["reason"] = "fullscreen_ended"
                });
            }
        }
        else if (_fullscreenSuppressed)
        {
            _fullscreenSuppressed = false;
        }

        var outcome = BeginOrApplyKelvin(request.Kelvin, request.TransitionMs, nowMs, correlationId);
        var elapsedMs = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
        _log.Write(
            outcome.Succeeded ? "info" : "warning",
            "blue_light.apply.completed",
            correlationId,
            new Dictionary<string, object?>
            {
                ["active"] = true,
                ["target_kelvin"] = request.Kelvin,
                ["transition_ms"] = request.TransitionMs,
                ["backend"] = _activeBackend?.BackendKind ?? "none",
                ["success"] = outcome.Succeeded,
                ["native_error_code"] = outcome.NativeErrorCode,
                ["elapsed_ms"] = elapsedMs
            });

        if (!outcome.Succeeded)
        {
            EmitIfChanged(
                new BlueLightFilterEventPayload(
                    "failed",
                    "none",
                    BlueLightFilterContract.MaxKelvin,
                    false,
                    outcome.FailureReason,
                    outcome.NativeErrorCode == 0 ? null : outcome.NativeErrorCode),
                correlationId);
            return new WindowsCommandResult(
                false,
                "Windows display color temperature adjustment failed.",
                NativeErrorCode: outcome.NativeErrorCode,
                Data: outcome.FailureReason);
        }

        EmitIfChanged(
            new BlueLightFilterEventPayload(
                "applied",
                _activeBackend?.BackendKind ?? _primary.BackendKind,
                request.Kelvin,
                false,
                _usingFallback ? "magnification_fallback_gdi" : null),
            correlationId);
        return new WindowsCommandResult(true);
    }

    public void TickTransition(long nowMs)
    {
        if (!_transitioning)
        {
            return;
        }

        var elapsed = nowMs - _transitionStartMs;
        if (elapsed >= _transitionDurationMs || _transitionDurationMs <= 0)
        {
            _transitioning = false;
            ApplyTargetOrFinish(_transitionTargetKelvin, _lastCorrelationId);
            return;
        }

        var progress = Math.Clamp((double)elapsed / _transitionDurationMs, 0.0, 1.0);
        var interpolated = (int)Math.Round(
            _transitionStartKelvin + (_transitionTargetKelvin - _transitionStartKelvin) * progress);
        if (interpolated != _currentKelvin)
        {
            _ = ApplyRawKelvin(interpolated, _lastCorrelationId);
        }
    }

    public void PollFullscreen(long nowMs)
    {
        if (!NeedsFullscreenPolling)
        {
            return;
        }

        var probe = SafeProbeFullscreen();
        if (probe.IsFullscreen == _fullscreenSuppressed)
        {
            return;
        }

        var correlationId = Guid.NewGuid();
        _lastCorrelationId = correlationId;
        _fullscreenSuppressed = probe.IsFullscreen;
        _log.Write("info", "blue_light.fullscreen.changed", correlationId, new Dictionary<string, object?>
        {
            ["suppressed"] = _fullscreenSuppressed,
            ["reason"] = probe.Reason
        });

        if (_fullscreenSuppressed)
        {
            _transitioning = false;
            _ = ResetBackendOnly();
            _currentKelvin = BlueLightFilterContract.MaxKelvin;
            EmitIfChanged(
                new BlueLightFilterEventPayload(
                    "paused_fullscreen",
                    _activeBackend?.BackendKind ?? "none",
                    BlueLightFilterContract.MaxKelvin,
                    true,
                    probe.Reason),
                correlationId);
        }
        else
        {
            var outcome = BeginOrApplyKelvin(_desired.Kelvin, FullscreenTransitionMs, nowMs, correlationId);
            if (outcome.Succeeded)
            {
                EmitIfChanged(
                    new BlueLightFilterEventPayload(
                        "applied",
                        _activeBackend?.BackendKind ?? _primary.BackendKind,
                        _desired.Kelvin,
                        false,
                        _usingFallback ? "magnification_fallback_gdi" : null),
                    correlationId);
            }
            else
            {
                EmitIfChanged(
                    new BlueLightFilterEventPayload(
                        "failed",
                        "none",
                        BlueLightFilterContract.MaxKelvin,
                        false,
                        outcome.FailureReason,
                        outcome.NativeErrorCode == 0 ? null : outcome.NativeErrorCode),
                    correlationId);
            }
        }
    }

    public void HandleSystemDisplayEvent(string trigger)
    {
        if (string.Equals(trigger, "power_resume", StringComparison.Ordinal))
        {
            var resumeCorrelationId = Guid.NewGuid();
            _transitioning = false;
            var state = _fullscreenSuppressed
                ? "paused_fullscreen"
                : (!_desired.Active
                    ? "inactive"
                    : (_activeBackend is not null ? "applied" : "failed"));
            var backend = _activeBackend?.BackendKind ?? "none";
            var appliedKelvin = _fullscreenSuppressed || !_desired.Active || _activeBackend is null
                ? BlueLightFilterContract.MaxKelvin
                : _currentKelvin;
            _hasPublishedEvent = false;
            _lastPublished = null;
            _log.Write(
                "info",
                "blue_light.power.resumed",
                resumeCorrelationId,
                new Dictionary<string, object?>
                {
                    ["trigger"] = trigger,
                    ["active"] = _desired.Active,
                    ["fullscreen_suppressed"] = _fullscreenSuppressed,
                    ["backend"] = backend,
                    ["kelvin"] = appliedKelvin,
                    ["state"] = state
                });
            _publishEvent(
                new BlueLightFilterEventPayload(
                    state,
                    backend,
                    appliedKelvin,
                    _fullscreenSuppressed,
                    "power_resume"),
                resumeCorrelationId);
            return;
        }

        if (!_desired.Active || _fullscreenSuppressed)
        {
            return;
        }

        var correlationId = Guid.NewGuid();
        var kelvinToApply = _transitioning ? _currentKelvin : _desired.Kelvin;
        var outcome = ApplyRawKelvin(kelvinToApply, correlationId);
        _log.Write(
            outcome.Succeeded ? "info" : "warning",
            "blue_light.display.reapplied",
            correlationId,
            new Dictionary<string, object?>
            {
                ["trigger"] = trigger,
                ["kelvin"] = kelvinToApply,
                ["backend"] = _activeBackend?.BackendKind ?? "none",
                ["success"] = outcome.Succeeded,
                ["native_error_code"] = outcome.NativeErrorCode
            });
    }

    public DisplayColorResult Reset(string reason, Guid correlationId) =>
        ResetInternal(reason, correlationId);

    private DisplayColorResult BeginOrApplyKelvin(int targetKelvin, int transitionMs, long nowMs, Guid correlationId)
    {
        if (transitionMs <= 0 || _currentKelvin == targetKelvin)
        {
            _transitioning = false;
            return ApplyRawKelvin(targetKelvin, correlationId);
        }

        _transitionStartKelvin = _currentKelvin;
        _transitionTargetKelvin = targetKelvin;
        _transitionStartMs = nowMs;
        _transitionDurationMs = transitionMs;
        _transitioning = true;

        // Apply the first non-noop step immediately so the backend is validated synchronously.
        var initialStep = _activeBackend is null
            ? _currentKelvin + Math.Sign(targetKelvin - _currentKelvin)
            : _currentKelvin;
        initialStep = Math.Clamp(initialStep, BlueLightFilterContract.MinKelvin, BlueLightFilterContract.MaxKelvin);
        return ApplyRawKelvin(initialStep, correlationId);
    }

    private void ApplyTargetOrFinish(int targetKelvin, Guid correlationId)
    {
        if (!_desired.Active || _fullscreenSuppressed)
        {
            _ = ResetBackendOnly();
            _currentKelvin = BlueLightFilterContract.MaxKelvin;
            return;
        }

        _ = ApplyRawKelvin(targetKelvin, correlationId);
    }

    private DisplayColorResult ApplyRawKelvin(int kelvin, Guid correlationId)
    {
        var clamped = Math.Clamp(kelvin, BlueLightFilterContract.MinKelvin, BlueLightFilterContract.MaxKelvin);
        if (_activeBackend is not null)
        {
            var result = _activeBackend.Apply(clamped);
            if (result.Succeeded)
            {
                _currentKelvin = clamped;
                return result;
            }

            if (!_usingFallback && ReferenceEquals(_activeBackend, _primary))
            {
                return FallbackToGdi(clamped, result, correlationId);
            }
            return result;
        }

        if (!_usingFallback)
        {
            var primaryResult = _primary.Apply(clamped);
            if (primaryResult.Succeeded)
            {
                _activeBackend = _primary;
                _currentKelvin = clamped;
                return primaryResult;
            }
            return FallbackToGdi(clamped, primaryResult, correlationId);
        }

        var fallbackResult = _fallback.Apply(clamped);
        if (fallbackResult.Succeeded)
        {
            _activeBackend = _fallback;
            _currentKelvin = clamped;
        }
        return fallbackResult;
    }

    private DisplayColorResult FallbackToGdi(int kelvin, DisplayColorResult primaryFailure, Guid correlationId)
    {
        _ = _primary.Reset();
        _usingFallback = true;
        _activeBackend = null;
        _log.Write("warning", "blue_light.backend.fallback", correlationId, new Dictionary<string, object?>
        {
            ["from"] = _primary.BackendKind,
            ["to"] = _fallback.BackendKind,
            ["reason"] = primaryFailure.FailureReason,
            ["native_error_code"] = primaryFailure.NativeErrorCode
        });

        var fallbackResult = _fallback.Apply(kelvin);
        if (fallbackResult.Succeeded)
        {
            _activeBackend = _fallback;
            _currentKelvin = kelvin;
            return fallbackResult;
        }

        _ = _fallback.Reset();
        return fallbackResult;
    }

    private DisplayColorResult ResetBackendOnly()
    {
        if (_activeBackend is null)
        {
            return DisplayColorResult.Ok();
        }
        var result = _activeBackend.Reset();
        _activeBackend = null;
        return result;
    }

    private DisplayColorResult ResetInternal(string reason, Guid correlationId)
    {
        _transitioning = false;
        _fullscreenSuppressed = false;
        _desired = BlueLightFilterApplyRequest.Inactive;
        var result = ResetBackendOnly();
        _usingFallback = false;
        _currentKelvin = BlueLightFilterContract.MaxKelvin;
        _log.Write(
            result.Succeeded ? "info" : "warning",
            "blue_light.restore.completed",
            correlationId,
            new Dictionary<string, object?>
            {
                ["reason"] = reason,
                ["success"] = result.Succeeded,
                ["native_error_code"] = result.NativeErrorCode
            });
        return result;
    }

    private FullscreenProbeResult SafeProbeFullscreen()
    {
        try
        {
            return _probeFullscreen();
        }
        catch
        {
            return FullscreenProbeResult.None;
        }
    }

    private void EmitIfChanged(BlueLightFilterEventPayload payload, Guid correlationId)
    {
        if (_hasPublishedEvent && EqualityComparer<BlueLightFilterEventPayload>.Default.Equals(_lastPublished, payload))
        {
            return;
        }
        _hasPublishedEvent = true;
        _lastPublished = payload;
        _publishEvent(payload, correlationId);
    }
}

/// <summary>
/// Hosts <see cref="BlueLightFilterEngine"/> on a single lazily created STA thread with a
/// hidden top-level Win32 message window for <c>WM_DISPLAYCHANGE</c>, <c>WM_POWERBROADCAST</c>,
/// and <c>WM_WTSSESSION_CHANGE</c>. Guarantees display restoration on stop, dispose, or process exit.
/// </summary>
internal sealed class BlueLightFilterCoordinator : IDisposable
{
    private const int WmUser = 0x0400;
    private const int WmProcessWork = WmUser + 0x41;
    private const int WmShutdownWorker = WmUser + 0x42;
    private const int WmTimer = 0x0113;
    private const int WmDisplayChange = 0x007E;
    private const int WmPowerBroadcast = 0x0218;
    private const int WmWtsSessionChange = 0x02B1;
    private const int PbtApmResumeSuspend = 0x0007;
    private const int PbtApmResumeAutomatic = 0x0012;
    private const int WtsSessionUnlock = 0x0008;
    private const uint NotifyForThisSession = 0;
    private static readonly IntPtr TransitionTimerId = new(1);
    private static readonly IntPtr FullscreenTimerId = new(2);
    private const uint TransitionIntervalMs = 33;
    private const uint FullscreenPollIntervalMs = 500;
    private const int StopJoinTimeoutMs = 2_000;

    private readonly Func<IDisplayColorBackend> _primaryFactory;
    private readonly Func<IDisplayColorBackend> _fallbackFactory;
    private readonly Func<FullscreenProbeResult> _fullscreenProbe;
    private readonly Action<BlueLightFilterEventPayload, Guid> _publishEvent;
    private readonly IPlatformLog _log;
    private readonly object _lifecycleGate = new();
    private readonly ConcurrentQueue<QueuedApply> _commands = new();

    private Thread? _workerThread;
    private IntPtr _workerHwnd;
    private ManualResetEventSlim? _workerReady;
    private int _stopped;
    private bool _disposed;

    private sealed record QueuedApply(
        BlueLightFilterApplyRequest Request,
        Guid CorrelationId,
        TaskCompletionSource<WindowsCommandResult> Completion);

    public BlueLightFilterCoordinator(
        Action<BlueLightFilterEventPayload, Guid> publishEvent,
        IPlatformLog log)
        : this(
            () => new MagnificationDisplayColorBackend(),
            () => new GdiGammaDisplayColorBackend(),
            ProbeWindowsFullscreen,
            publishEvent,
            log)
    {
        if (GdiGammaDisplayColorBackend.HasPersistedBaseline())
        {
            var recoveryCorrelationId = Guid.NewGuid();
            var recovery = new GdiGammaDisplayColorBackend().Reset();
            log.Write(
                recovery.Succeeded ? "info" : "warning",
                "blue_light.gdi.crash_baseline_recovered",
                recoveryCorrelationId,
                new Dictionary<string, object?>
                {
                    ["success"] = recovery.Succeeded,
                    ["reason"] = recovery.FailureReason,
                    ["native_error_code"] = recovery.NativeErrorCode
                });
        }
    }

    internal BlueLightFilterCoordinator(
        Func<IDisplayColorBackend> primaryFactory,
        Func<IDisplayColorBackend> fallbackFactory,
        Func<FullscreenProbeResult> fullscreenProbe,
        Action<BlueLightFilterEventPayload, Guid> publishEvent,
        IPlatformLog log)
    {
        _primaryFactory = primaryFactory;
        _fallbackFactory = fallbackFactory;
        _fullscreenProbe = fullscreenProbe;
        _publishEvent = publishEvent;
        _log = log;
        AppDomain.CurrentDomain.ProcessExit += OnProcessExit;
    }

    public Task<WindowsCommandResult> ApplyAsync(
        BlueLightFilterApplyRequest request,
        Guid correlationId,
        CancellationToken cancellationToken)
    {
        if (Volatile.Read(ref _stopped) != 0 || cancellationToken.IsCancellationRequested)
        {
            return Task.FromResult(new WindowsCommandResult(false, "blue_light_filter_stopped"));
        }

        // Fast no-op path: if never activated and caller asks for inactive, avoid spinning up a worker thread.
        lock (_lifecycleGate)
        {
            if (_workerThread is null && !request.Active)
            {
                return Task.FromResult(new WindowsCommandResult(true));
            }
        }

        var hwnd = EnsureWorkerStarted();
        if (hwnd == IntPtr.Zero)
        {
            return Task.FromResult(new WindowsCommandResult(false, "Failed to start display color worker."));
        }

        var tcs = new TaskCompletionSource<WindowsCommandResult>(TaskCreationOptions.RunContinuationsAsynchronously);
        _commands.Enqueue(new QueuedApply(request, correlationId, tcs));
        _ = PostMessageW(hwnd, WmProcessWork, IntPtr.Zero, IntPtr.Zero);
        return tcs.Task;
    }

    public void Stop(string reason = "disconnect")
    {
        if (Interlocked.Exchange(ref _stopped, 1) != 0)
        {
            return;
        }

        Thread? thread;
        IntPtr hwnd;
        lock (_lifecycleGate)
        {
            thread = _workerThread;
            hwnd = _workerHwnd;
            _workerThread = null;
            _workerHwnd = IntPtr.Zero;
        }

        while (_commands.TryDequeue(out var pending))
        {
            pending.Completion.TrySetResult(new WindowsCommandResult(false, "blue_light_filter_stopped"));
        }

        if (hwnd != IntPtr.Zero)
        {
            _ = PostMessageW(hwnd, WmShutdownWorker, IntPtr.Zero, IntPtr.Zero);
        }

        if (thread is not null && thread != Thread.CurrentThread)
        {
            if (!thread.Join(StopJoinTimeoutMs))
            {
                _log.Write("warning", "blue_light.worker.stop_timeout", fields: new Dictionary<string, object?>
                {
                    ["reason"] = reason,
                    ["timeout_ms"] = StopJoinTimeoutMs
                });
            }
        }
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }
        _disposed = true;
        AppDomain.CurrentDomain.ProcessExit -= OnProcessExit;
        Stop("dispose");
    }

    private void OnProcessExit(object? sender, EventArgs e) => Stop("process_exit");

    private IntPtr EnsureWorkerStarted()
    {
        lock (_lifecycleGate)
        {
            if (Volatile.Read(ref _stopped) != 0)
            {
                return IntPtr.Zero;
            }
            if (_workerHwnd != IntPtr.Zero)
            {
                return _workerHwnd;
            }

            // A worker still initializing after an earlier wait timed out stays the only one: a
            // second worker would replace its window handle, and Stop could no longer reach it to
            // restore the display.
            if (_workerThread is not { IsAlive: true })
            {
                // The worker can signal after the wait below gave up, so the event is left to the
                // GC: it owns no kernel handle.
                var ready = new ManualResetEventSlim(false);
                var thread = new Thread(() => RunWorkerThread(ready))
                {
                    IsBackground = true,
                    Name = "NxTools.BlueLightFilter"
                };
                thread.SetApartmentState(ApartmentState.STA);
                _workerReady = ready;
                _workerThread = thread;
                thread.Start();
            }
            _workerReady!.Wait(StopJoinTimeoutMs);
            return _workerHwnd;
        }
    }

    private void RunWorkerThread(ManualResetEventSlim ready)
    {
        var engine = new BlueLightFilterEngine(
            _primaryFactory(),
            _fallbackFactory(),
            _fullscreenProbe,
            _publishEvent,
            _log);
        using var window = new WorkerWindow(this, engine);
        var wtsRegistered = false;
        try
        {
            window.CreateHiddenTopLevel();
            _workerHwnd = window.Handle;
            wtsRegistered = WTSRegisterSessionNotification(window.Handle, NotifyForThisSession);
            ready.Set();
            // Stop may have found no window handle to post WmShutdownWorker to.
            if (Volatile.Read(ref _stopped) == 0) Application.Run();
        }
        catch (Exception error)
        {
            _log.Write("error", "blue_light.worker.failed", fields: new Dictionary<string, object?>
            {
                ["exception_type"] = error.GetType().Name,
                ["hresult"] = error.HResult
            });
            ready.Set();
        }
        finally
        {
            engine.Reset(Volatile.Read(ref _stopped) != 0 ? "disconnect" : "worker_exit", Guid.NewGuid());
            if (wtsRegistered && window.Handle != IntPtr.Zero)
            {
                _ = WTSUnRegisterSessionNotification(window.Handle);
            }
            window.StopTimers();
            lock (_lifecycleGate)
            {
                if (_workerHwnd == window.Handle)
                {
                    _workerHwnd = IntPtr.Zero;
                }
            }
            window.DestroyHandle();
        }
    }

    private static FullscreenProbeResult ProbeWindowsFullscreen()
    {
        var observation = QuickLaunchSummonGate.QueryWindowsFullscreenState();
        var (kind, reason) = QuickLaunchSummonGate.Classify(observation);
        return kind == FullscreenSuppressionKind.None
            ? FullscreenProbeResult.None
            : new FullscreenProbeResult(true, reason);
    }

    private sealed class WorkerWindow : NativeWindow, IDisposable
    {
        private readonly BlueLightFilterCoordinator _owner;
        private readonly BlueLightFilterEngine _engine;
        private bool _transitionTimerRunning;
        private bool _fullscreenTimerRunning;

        public WorkerWindow(BlueLightFilterCoordinator owner, BlueLightFilterEngine engine)
        {
            _owner = owner;
            _engine = engine;
        }

        public void CreateHiddenTopLevel()
        {
            // Top-level hidden WS_POPUP window (not HWND_MESSAGE) so Windows delivers
            // WM_DISPLAYCHANGE, WM_POWERBROADCAST, and WTS session unlock broadcasts.
            CreateHandle(new CreateParams
            {
                Caption = "NxTools.BlueLightFilter.Worker",
                Style = unchecked((int)0x8000_0000), // WS_POPUP (hidden, no WS_VISIBLE)
                ExStyle = 0x0000_0080 | 0x0800_0000, // WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE
                X = 0,
                Y = 0,
                Width = 0,
                Height = 0
            });
        }

        public void StopTimers()
        {
            if (Handle == IntPtr.Zero) return;
            if (_transitionTimerRunning)
            {
                _ = KillTimer(Handle, TransitionTimerId);
                _transitionTimerRunning = false;
            }
            if (_fullscreenTimerRunning)
            {
                _ = KillTimer(Handle, FullscreenTimerId);
                _fullscreenTimerRunning = false;
            }
        }

        protected override void WndProc(ref Message m)
        {
            switch (m.Msg)
            {
                case WmProcessWork:
                    DrainCommands();
                    return;
                case WmShutdownWorker:
                    StopTimers();
                    Application.ExitThread();
                    return;
                case WmTimer:
                    if (m.WParam == TransitionTimerId)
                    {
                        _engine.TickTransition(Environment.TickCount64);
                        SyncTimers();
                        return;
                    }
                    if (m.WParam == FullscreenTimerId)
                    {
                        _engine.PollFullscreen(Environment.TickCount64);
                        SyncTimers();
                        return;
                    }
                    break;
                case WmDisplayChange:
                    _engine.HandleSystemDisplayEvent("display_change");
                    break;
                case WmPowerBroadcast:
                    var powerEvent = m.WParam.ToInt32();
                    if (powerEvent is PbtApmResumeSuspend or PbtApmResumeAutomatic)
                    {
                        _engine.HandleSystemDisplayEvent("power_resume");
                        SyncTimers();
                    }
                    break;
                case WmWtsSessionChange:
                    if (m.WParam.ToInt32() == WtsSessionUnlock)
                    {
                        _engine.HandleSystemDisplayEvent("session_unlock");
                    }
                    break;
            }

            base.WndProc(ref m);
        }

        private void DrainCommands()
        {
            while (_owner._commands.TryDequeue(out var item))
            {
                try
                {
                    var result = _engine.ApplyCommand(item.Request, item.CorrelationId, Environment.TickCount64);
                    item.Completion.TrySetResult(result);
                }
                catch (Exception error)
                {
                    item.Completion.TrySetResult(new WindowsCommandResult(
                        false,
                        "Unexpected display color engine failure.",
                        NativeErrorCode: error.HResult));
                }
            }
            SyncTimers();
        }

        private void SyncTimers()
        {
            if (Handle == IntPtr.Zero) return;

            var wantTransition = _engine.IsTransitioning;
            if (wantTransition && !_transitionTimerRunning)
            {
                _transitionTimerRunning = SetTimer(Handle, TransitionTimerId, TransitionIntervalMs, IntPtr.Zero) != IntPtr.Zero;
            }
            else if (!wantTransition && _transitionTimerRunning)
            {
                _ = KillTimer(Handle, TransitionTimerId);
                _transitionTimerRunning = false;
            }

            var wantFullscreen = _engine.NeedsFullscreenPolling;
            if (wantFullscreen && !_fullscreenTimerRunning)
            {
                _fullscreenTimerRunning = SetTimer(Handle, FullscreenTimerId, FullscreenPollIntervalMs, IntPtr.Zero) != IntPtr.Zero;
            }
            else if (!wantFullscreen && _fullscreenTimerRunning)
            {
                _ = KillTimer(Handle, FullscreenTimerId);
                _fullscreenTimerRunning = false;
            }
        }

        public void Dispose()
        {
            StopTimers();
            if (Handle != IntPtr.Zero)
            {
                DestroyHandle();
            }
        }
    }

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PostMessageW(IntPtr hWnd, int msg, IntPtr wParam, IntPtr lParam);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr SetTimer(IntPtr hWnd, IntPtr nIDEvent, uint uElapse, IntPtr lpTimerFunc);

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool KillTimer(IntPtr hWnd, IntPtr uIDEvent);

    [DllImport("wtsapi32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool WTSRegisterSessionNotification(IntPtr hWnd, uint dwFlags);

    [DllImport("wtsapi32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool WTSUnRegisterSessionNotification(IntPtr hWnd);
}
