using System.Collections.Concurrent;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading.Channels;
using NxTools.PlatformHost.Diagnostics;

namespace NxTools.PlatformHost.Windows.MouseGestures;

/// <summary>
/// Owns one dedicated blocking WH_MOUSE_LL thread installed only while mouse gestures
/// are enabled and unpaused. WH_KEYBOARD_LL is installed strictly on-demand while a
/// gesture is Pending/Tracking and uninstalled immediately on return to Idle.
/// Zero Shell RPC, process queries, or IPC waits occur inside hook callbacks.
/// </summary>
internal sealed class MouseGestureHookMonitor : IDisposable
{
    private const int WhKeyboardLl = 13;
    private const int WhMouseLl = 14;
    private const int WmMouseMove = 0x0200;
    private const int WmLButtonDown = 0x0201;
    private const int WmRButtonDown = 0x0204;
    private const int WmRButtonUp = 0x0205;
    private const int WmMButtonDown = 0x0207;
    private const int WmMButtonUp = 0x0208;
    private const int WmXButtonDown = 0x020B;
    private const int WmXButtonUp = 0x020C;
    private const int WmKeyDown = 0x0100;
    private const int WmSysKeyDown = 0x0104;
    private const int VkEscape = 0x1B;
    private const uint WmQuit = 0x0012;
    private const uint WmAppConfigure = 0x8001;
    private const uint WmAppSyncKeyboardHook = 0x8002;
    private const uint GaRoot = 2;
    private const uint ProcessQueryLimitedInformation = 0x1000;
    private const int SmXVirtualScreen = 76;
    private const int SmYVirtualScreen = 77;
    private const int SmCxVirtualScreen = 78;
    private const int SmCyVirtualScreen = 79;
    private const uint MouseEventfMove = 0x0001;
    private const uint MouseEventfVirtualDesk = 0x4000;
    private const uint MouseEventfAbsolute = 0x8000;
    private static readonly TimeSpan DefaultThreadWaitBudget = TimeSpan.FromSeconds(2);
    private static readonly TimeSpan DefaultRefreshWaitBudget = TimeSpan.FromMilliseconds(500);
    private static readonly TimeSpan ContextRefreshInterval = TimeSpan.FromMilliseconds(250);
    private const int MaxWarmPidsPerRefresh = 64;
    private const double SlowHookCallbackThresholdMs = 50.0;
    private const long SlowHookLogCooldownMs = 5000;

    private readonly MouseGestureStateMachine _stateMachine;
    private readonly Action<MouseGestureEventPayload> _publish;
    private readonly IPlatformLog _log;
    private readonly object _lifecycle = new();
    private readonly LowLevelHookProc _mouseProc;
    private readonly LowLevelHookProc _keyboardProc;
    private readonly Func<int, int, MouseGesturePointerTarget> _resolvePointerTarget;
    private readonly Func<bool> _isAnyModifierKeyHeld;
    private readonly Func<IntPtr> _installMouseHook;
    private readonly Action<IntPtr> _uninstallMouseHook;
    private readonly Func<uint, uint, bool> _postThreadMessage;
    private readonly TimeSpan _threadWaitBudget;
    private readonly TimeSpan _refreshWaitBudget;
    private readonly Channel<(MouseGestureTriggerButton Button, int X, int Y)> _replayQueue =
        Channel.CreateBounded<(MouseGestureTriggerButton, int, int)>(
            new BoundedChannelOptions(4)
            {
                FullMode = BoundedChannelFullMode.DropOldest,
                SingleReader = true,
                SingleWriter = false
            });
    private readonly Task _replayTask;
    private readonly MouseGesturePointerContextCache _contextCache;
    private readonly OnDemandKeyboardHookController _keyboardHookController;

    private MouseGestureConfigureRequest _desiredConfig = MouseGestureConfigureRequest.Disabled;
    private Run? _run;
    private IntPtr _moduleHandle;
    private IntPtr _mouseHook;
    private uint _hookThreadId;
    private long _lastSlowHookLogTickMs;
    private int _disposed;

    private delegate IntPtr LowLevelHookProc(int nCode, IntPtr wParam, IntPtr lParam);
    private delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
    private static readonly EnumWindowsProc WarmEnumProc = CollectVisibleWindowPid;
    [ThreadStatic]
    private static List<uint>? t_warmPids;
    [ThreadStatic]
    private static HashSet<uint>? t_warmPidSeen;

    private sealed class Run(Guid correlationId)
    {
        public readonly Guid CorrelationId = correlationId;
        public readonly TaskCompletionSource<bool> Started = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public readonly CancellationTokenSource ContextRefreshCts = new();
        private readonly object _ctsLock = new();
        private bool _ctsDisposed;
        public Thread Thread = null!;
        public Task? ContextRefreshTask;
        public uint ThreadId;
        public int StopRequested;

        public void CancelRefresh()
        {
            lock (_ctsLock)
            {
                if (_ctsDisposed)
                {
                    return;
                }
                try
                {
                    ContextRefreshCts.Cancel();
                }
                catch (ObjectDisposedException)
                {
                }
            }
        }

        public void DisposeRefresh()
        {
            lock (_ctsLock)
            {
                if (_ctsDisposed)
                {
                    return;
                }
                _ctsDisposed = true;
                ContextRefreshCts.Dispose();
            }
        }
    }

    public MouseGestureHookMonitor(
        uint desktopProcessId,
        Action<MouseGestureEventPayload> publish,
        IPlatformLog log)
        : this(
            desktopProcessId,
            publish,
            log,
            resolvePointerTarget: null)
    {
    }

    internal MouseGestureHookMonitor(
        uint desktopProcessId,
        Action<MouseGestureEventPayload> publish,
        IPlatformLog log,
        Func<int, int, MouseGesturePointerTarget>? resolvePointerTarget = null,
        Func<bool>? isAnyModifierKeyHeld = null,
        Func<IntPtr>? installMouseHook = null,
        Action<IntPtr>? uninstallMouseHook = null,
        Func<IntPtr>? installKeyboardHook = null,
        Action<IntPtr>? uninstallKeyboardHook = null,
        Func<uint, uint, bool>? postThreadMessage = null,
        Func<bool>? queryFullscreen = null,
        Func<uint, string>? queryProcessName = null,
        Func<uint>? queryForegroundPid = null,
        Func<IReadOnlyList<uint>>? queryWarmPids = null,
        TimeSpan? threadWaitBudget = null,
        TimeSpan? contextRefreshInterval = null,
        TimeSpan? refreshWaitBudget = null)
    {
        _stateMachine = new MouseGestureStateMachine(desktopProcessId);
        _publish = publish;
        _log = log;
        _mouseProc = MouseHookCallback;
        _keyboardProc = KeyboardHookCallback;
        _resolvePointerTarget = resolvePointerTarget ?? ResolvePointerTarget;
        _isAnyModifierKeyHeld = isAnyModifierKeyHeld ?? IsAnyModifierKeyHeld;
        _installMouseHook = installMouseHook ?? (() => SetWindowsHookExW(WhMouseLl, _mouseProc, _moduleHandle, 0));
        _uninstallMouseHook = uninstallMouseHook ?? (handle => _ = UnhookWindowsHookEx(handle));
        _postThreadMessage = postThreadMessage ?? ((threadId, msg) => PostThreadMessageW(threadId, msg, IntPtr.Zero, IntPtr.Zero));
        _threadWaitBudget = threadWaitBudget ?? DefaultThreadWaitBudget;
        _refreshWaitBudget = refreshWaitBudget ?? DefaultRefreshWaitBudget;
        _contextCache = new MouseGesturePointerContextCache(
            queryFullscreen ?? QueryFullscreenState,
            queryProcessName ?? QueryProcessName,
            queryForegroundPid ?? QueryForegroundProcessId,
            contextRefreshInterval ?? ContextRefreshInterval,
            queryWarmPids ?? QueryCursorAndVisibleWindowPids);
        _keyboardHookController = new OnDemandKeyboardHookController(
            install: installKeyboardHook ?? (() => SetWindowsHookExW(WhKeyboardLl, _keyboardProc, _moduleHandle, 0)),
            uninstall: uninstallKeyboardHook ?? (handle => _ = UnhookWindowsHookEx(handle)));
        _replayTask = Task.Run(RunReplayLoopAsync);
    }

    internal void ConfigureStateMachineForTest(MouseGestureConfigureRequest config) =>
        _stateMachine.Configure(config);

    internal void SetHookThreadIdForTest(uint threadId) => Volatile.Write(ref _hookThreadId, threadId);

    internal MouseGestureHookDecision ProcessMouseHookForTest(int msg, MsLlHookStruct hookStruct) =>
        ProcessMouseHook(msg, hookStruct);

    internal bool IsKeyboardHookInstalledForTest => _keyboardHookController.IsInstalled;

    internal bool IsGesturePendingOrActiveForTest => _stateMachine.IsPending || _stateMachine.IsActive;
    internal string CurrentPatternForTest => _stateMachine.CurrentPattern;

    public WindowsCommandResult ApplyConfiguration(MouseGestureConfigureRequest config, Guid correlationId)
    {
        lock (_lifecycle)
        {
            if (Volatile.Read(ref _disposed) != 0)
            {
                return new WindowsCommandResult(false, "mouse_gestures_disposed");
            }

            Volatile.Write(ref _desiredConfig, config);
            var shouldRun = config.Enabled && !config.Paused;
            if (!shouldRun)
            {
                StopRunLocked();
                return new WindowsCommandResult(true);
            }

            if (_run is { } active && active.Thread.IsAlive && Volatile.Read(ref active.StopRequested) == 0)
            {
                var threadId = Volatile.Read(ref active.ThreadId);
                if (threadId != 0)
                {
                    _ = PostThreadMessageW(threadId, WmAppConfigure, IntPtr.Zero, IntPtr.Zero);
                }
                return new WindowsCommandResult(true);
            }

            return StartRunLocked(correlationId);
        }
    }

    public void Stop()
    {
        lock (_lifecycle)
        {
            Volatile.Write(ref _desiredConfig, MouseGestureConfigureRequest.Disabled);
            StopRunLocked();
        }
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
        {
            return;
        }
        Stop();
        _replayQueue.Writer.TryComplete();
        try
        {
            _replayTask.Wait(TimeSpan.FromMilliseconds(500));
        }
        catch
        {
            // Teardown must not throw.
        }
    }

    private WindowsCommandResult StartRunLocked(Guid correlationId)
    {
        if (_run is { } previous)
        {
            RetireRunLocked(previous);
            _run = null;
        }

        var run = new Run(correlationId);
        var refreshToken = run.ContextRefreshCts.Token;
        run.ContextRefreshTask = Task.Run(() =>
            _contextCache.RunRefreshLoopAsync(
                () => Volatile.Read(ref _desiredConfig).SuppressInFullscreen,
                refreshToken));
        run.Thread = new Thread(() => RunHookLoop(run))
        {
            IsBackground = true,
            Name = "NxTools.MouseGestureHook"
        };
        _run = run;
        run.Thread.Start();

        if (run.Started.Task.Wait(_threadWaitBudget) && run.Started.Task.Result)
        {
            return new WindowsCommandResult(true);
        }

        RetireRunLocked(run);
        _run = null;
        return new WindowsCommandResult(false, "Failed to install mouse gesture hook.", NativeErrorCode: 1460);
    }

    private void StopRunLocked()
    {
        var run = _run;
        if (run is null) return;
        RetireRunLocked(run);
        _run = null;
    }

    private void RetireRunLocked(Run run)
    {
        Volatile.Write(ref run.StopRequested, 1);
        run.CancelRefresh();
        var tid = Volatile.Read(ref run.ThreadId);
        if (tid != 0)
        {
            _ = PostThreadMessageW(tid, WmQuit, IntPtr.Zero, IntPtr.Zero);
        }
        if (run.Thread.IsAlive)
        {
            run.Thread.Join(_threadWaitBudget);
        }
        var refreshTask = run.ContextRefreshTask;
        if (refreshTask is not null && !refreshTask.IsCompleted)
        {
            try { refreshTask.Wait(_refreshWaitBudget); } catch { }
        }
        if (!run.Thread.IsAlive && (refreshTask is null || refreshTask.IsCompleted))
        {
            run.DisposeRefresh();
            return;
        }
        if (refreshTask is not null && !refreshTask.IsCompleted)
        {
            _ = refreshTask.ContinueWith(
                static (_, state) =>
                {
                    var retired = (Run)state!;
                    if (!retired.Thread.IsAlive)
                    {
                        retired.DisposeRefresh();
                    }
                },
                run,
                CancellationToken.None,
                TaskContinuationOptions.ExecuteSynchronously,
                TaskScheduler.Default);
        }
    }

    private void RunHookLoop(Run run)
    {
        var mouseInstalled = false;
        var nativeError = 0;
        try
        {
            _ = PeekMessageW(out _, IntPtr.Zero, 0, 0, 0);
            var hookThreadId = GetCurrentThreadId();
            Volatile.Write(ref _hookThreadId, hookThreadId);
            Volatile.Write(ref run.ThreadId, hookThreadId);
            if (Volatile.Read(ref run.StopRequested) != 0) return;

            _moduleHandle = GetModuleHandleW(null);
            _mouseHook = _installMouseHook();
            if (_mouseHook == IntPtr.Zero)
            {
                nativeError = Marshal.GetLastPInvokeError();
                throw new Win32Exception(nativeError);
            }
            mouseInstalled = true;

            _stateMachine.Configure(Volatile.Read(ref _desiredConfig));
            _keyboardHookController.Sync(_stateMachine.IsPending || _stateMachine.IsActive);
            _log.Write("info", "mouse_gestures.hook.installed", run.CorrelationId);
            run.Started.TrySetResult(true);

            while (GetMessageW(out var msg, IntPtr.Zero, 0, 0) > 0)
            {
                if (msg.Message == WmAppConfigure)
                {
                    var cancelled = _stateMachine.Configure(Volatile.Read(ref _desiredConfig));
                    if (cancelled is not null) _publish(cancelled);
                    _keyboardHookController.Sync(_stateMachine.IsPending || _stateMachine.IsActive);
                    continue;
                }
                if (msg.Message == WmAppSyncKeyboardHook)
                {
                    _keyboardHookController.Sync(_stateMachine.IsPending || _stateMachine.IsActive);
                    continue;
                }
                _ = TranslateMessage(ref msg);
                _ = DispatchMessageW(ref msg);
            }
        }
        catch (Exception error)
        {
            nativeError = error is Win32Exception native ? native.NativeErrorCode : nativeError;
            _log.Write("warning", "mouse_gestures.hook.failed", run.CorrelationId,
                new Dictionary<string, object?> { ["native_error_code"] = nativeError, ["error"] = error.Message });
        }
        finally
        {
            _keyboardHookController.ForceUninstall();
            if (mouseInstalled && _mouseHook != IntPtr.Zero)
            {
                _uninstallMouseHook(_mouseHook);
                _mouseHook = IntPtr.Zero;
            }
            Volatile.Write(ref _hookThreadId, 0);
            run.CancelRefresh();
            var cancelled = _stateMachine.Cancel("hook_stopped", triggerButtonStillHeld: false);
            if (cancelled is not null) _publish(cancelled);
            _contextCache.Reset();

            if (Volatile.Read(ref run.StopRequested) == 0 && Volatile.Read(ref _disposed) == 0)
            {
                _publish(new MouseGestureEventPayload(
                    Phase: "hook_health",
                    SessionId: run.CorrelationId,
                    Pattern: string.Empty,
                    TargetWindowHandle: 0,
                    TargetFocusWindowHandle: 0,
                    TargetProcessId: 0,
                    TargetProcessName: string.Empty,
                    CursorX: 0,
                    CursorY: 0,
                    CursorMonitorDpi: 96,
                    CursorMonitor: null,
                    Points: null,
                    Reason: mouseInstalled ? "hook_thread_exited" : "hook_install_failed",
                    NativeErrorCode: nativeError));
            }
            run.Started.TrySetResult(false);
        }
    }

    private IntPtr MouseHookCallback(int nCode, IntPtr wParam, IntPtr lParam)
    {
        if (nCode >= 0 && lParam != IntPtr.Zero)
        {
            var msg = (int)wParam;
            var hookStruct = Marshal.PtrToStructure<MsLlHookStruct>(lParam);
            var decision = ProcessMouseHook(msg, hookStruct);
            if (decision.Swallow)
            {
                return (IntPtr)1;
            }
        }
        return CallNextHookEx(_mouseHook, nCode, wParam, lParam);
    }

    private MouseGestureHookDecision ProcessMouseHook(int msg, MsLlHookStruct hookStruct)
    {
        var started = Stopwatch.GetTimestamp();
        var decision = HandleMouseMessage(msg, hookStruct);
        ScheduleKeyboardHookSync();

        if (decision.Event is not null)
        {
            _publish(decision.Event);
        }
        if (decision.ReplayTriggerClick)
        {
            _replayQueue.Writer.TryWrite((decision.ReplayButton, decision.ReplayX, decision.ReplayY));
        }

        var elapsedMs = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
        if (elapsedMs >= SlowHookCallbackThresholdMs)
        {
            var now = Environment.TickCount64;
            var previous = Interlocked.Read(ref _lastSlowHookLogTickMs);
            if (now - previous >= SlowHookLogCooldownMs
                && Interlocked.CompareExchange(ref _lastSlowHookLogTickMs, now, previous) == previous)
            {
                LogSlowCallback(msg, decision, elapsedMs);
            }
        }
        return decision;
    }

    // Log serialization stays off the hook thread. The capture lives here so an ordinary mouse
    // move allocates no closure.
    private void LogSlowCallback(int msg, MouseGestureHookDecision decision, double elapsedMs) =>
        _ = Task.Run(() => _log.Write(
            "warning",
            "mouse_gestures.hook.callback_slow",
            decision.Event?.SessionId,
            new Dictionary<string, object?>
            {
                ["message"] = msg,
                ["phase"] = decision.Event?.Phase,
                ["swallowed"] = decision.Swallow,
                ["elapsed_ms"] = elapsedMs
            }));

    private void ScheduleKeyboardHookSync()
    {
        var wantKeyboardHook = _stateMachine.IsPending || _stateMachine.IsActive;
        if (wantKeyboardHook == _keyboardHookController.IsInstalled)
        {
            return;
        }
        // Never call SetWindowsHookExW / UnhookWindowsHookEx synchronously inside WH_MOUSE_LL;
        // defer onto the hook thread message loop so input dispatch stays non-blocking.
        var threadId = Volatile.Read(ref _hookThreadId);
        if (threadId != 0)
        {
            _ = _postThreadMessage(threadId, WmAppSyncKeyboardHook);
        }
        else
        {
            _keyboardHookController.Sync(wantKeyboardHook);
        }
    }

    internal MouseGestureHookDecision HandleMouseMessage(int msg, MsLlHookStruct hookStruct)
    {
        if (hookStruct.DwExtraInfo == MouseGestureStateMachine.SyntheticClickMarker)
        {
            return MouseGestureHookDecision.PassThrough;
        }

        switch (msg)
        {
            case WmMouseMove:
                // Never poll GetAsyncKeyState for the trigger button here: WH_MOUSE_LL swallows
                // the trigger down event before win32k updates GetAsyncKeyState, so its bit stays 0.
                return _stateMachine.OnMouseMove(hookStruct.Pt.X, hookStruct.Pt.Y);
            case WmLButtonDown:
                return _stateMachine.OnCancelKeyOrButton("left_button");
            case WmRButtonDown:
                return _stateMachine.OnButtonDown(
                    MouseGestureTriggerButton.Right,
                    hookStruct.Pt.X,
                    hookStruct.Pt.Y,
                    hookStruct.DwExtraInfo,
                    () => _resolvePointerTarget(hookStruct.Pt.X, hookStruct.Pt.Y),
                    hasModifierHeld: _isAnyModifierKeyHeld());
            case WmRButtonUp:
                return _stateMachine.OnButtonUp(
                    MouseGestureTriggerButton.Right,
                    hookStruct.Pt.X,
                    hookStruct.Pt.Y,
                    hookStruct.DwExtraInfo);
            case WmMButtonDown:
                return _stateMachine.OnButtonDown(
                    MouseGestureTriggerButton.Middle,
                    hookStruct.Pt.X,
                    hookStruct.Pt.Y,
                    hookStruct.DwExtraInfo,
                    () => _resolvePointerTarget(hookStruct.Pt.X, hookStruct.Pt.Y),
                    hasModifierHeld: _isAnyModifierKeyHeld());
            case WmMButtonUp:
                return _stateMachine.OnButtonUp(
                    MouseGestureTriggerButton.Middle,
                    hookStruct.Pt.X,
                    hookStruct.Pt.Y,
                    hookStruct.DwExtraInfo);
            case WmXButtonDown:
            {
                var xButton = (hookStruct.MouseData >> 16) & 0xFFFF;
                if (xButton is 1 or 2)
                {
                    var trigger = xButton == 1 ? MouseGestureTriggerButton.X1 : MouseGestureTriggerButton.X2;
                    return _stateMachine.OnButtonDown(
                        trigger,
                        hookStruct.Pt.X,
                        hookStruct.Pt.Y,
                        hookStruct.DwExtraInfo,
                        () => _resolvePointerTarget(hookStruct.Pt.X, hookStruct.Pt.Y),
                        hasModifierHeld: _isAnyModifierKeyHeld());
                }
                return MouseGestureHookDecision.PassThrough;
            }
            case WmXButtonUp:
            {
                var xButton = (hookStruct.MouseData >> 16) & 0xFFFF;
                if (xButton is 1 or 2)
                {
                    var trigger = xButton == 1 ? MouseGestureTriggerButton.X1 : MouseGestureTriggerButton.X2;
                    return _stateMachine.OnButtonUp(
                        trigger,
                        hookStruct.Pt.X,
                        hookStruct.Pt.Y,
                        hookStruct.DwExtraInfo);
                }
                return MouseGestureHookDecision.PassThrough;
            }
            default:
                return MouseGestureHookDecision.PassThrough;
        }
    }

    private IntPtr KeyboardHookCallback(int nCode, IntPtr wParam, IntPtr lParam)
    {
        var currentHook = _keyboardHookController.CurrentHandle;
        if (nCode >= 0 && lParam != IntPtr.Zero && (_stateMachine.IsActive || _stateMachine.IsPending))
        {
            var msg = (int)wParam;
            if (msg is WmKeyDown or WmSysKeyDown)
            {
                var vkCode = Marshal.ReadInt32(lParam);
                if (vkCode == VkEscape)
                {
                    var decision = _stateMachine.OnCancelKeyOrButton("escape");
                    var threadId = Volatile.Read(ref _hookThreadId);
                    if (threadId != 0)
                    {
                        _ = _postThreadMessage(threadId, WmAppSyncKeyboardHook);
                    }
                    if (decision.Event is not null)
                    {
                        _publish(decision.Event);
                    }
                    if (decision.Swallow)
                    {
                        return (IntPtr)1;
                    }
                }
            }
        }
        return CallNextHookEx(currentHook, nCode, wParam, lParam);
    }

    private static bool IsAnyModifierKeyHeld() =>
        (GetAsyncKeyState(0x10) & 0x8000) != 0  // VK_SHIFT
        || (GetAsyncKeyState(0x11) & 0x8000) != 0 // VK_CONTROL
        || (GetAsyncKeyState(0x12) & 0x8000) != 0 // VK_MENU (Alt)
        || (GetAsyncKeyState(0x5B) & 0x8000) != 0 // VK_LWIN
        || (GetAsyncKeyState(0x5C) & 0x8000) != 0; // VK_RWIN

    private MouseGesturePointerTarget ResolvePointerTarget(int x, int y)
    {
        var hit = WindowFromPoint(new NativePoint { X = x, Y = y });
        var root = hit != IntPtr.Zero ? GetAncestor(hit, GaRoot) : IntPtr.Zero;
        if (root == IntPtr.Zero) root = hit;
        uint pid = 0;
        if (root != IntPtr.Zero)
        {
            _ = GetWindowThreadProcessId(root, out pid);
        }
        var processName = pid != 0 ? _contextCache.GetCachedProcessNameOrSchedule(pid) : string.Empty;
        var cursorMonitor = WindowsPlatformAdapter.QueryMonitorAtPoint(x, y);
        var dpi = cursorMonitor?.Dpi ?? 96u;
        var isFullscreen = Volatile.Read(ref _desiredConfig).SuppressInFullscreen
            && _contextCache.IsFullscreenCached;
        return new MouseGesturePointerTarget(
            WindowHandle: root.ToInt64(),
            FocusWindowHandle: hit.ToInt64(),
            ProcessId: pid,
            ProcessName: processName,
            MonitorDpi: dpi,
            Monitor: cursorMonitor,
            IsFullscreen: isFullscreen);
    }

    private static bool QueryFullscreenState()
    {
        try
        {
            var observation = QuickLaunchSummonGate.QueryWindowsFullscreenState();
            var classification = QuickLaunchSummonGate.Classify(observation);
            return classification.Kind != FullscreenSuppressionKind.None;
        }
        catch
        {
            return false;
        }
    }

    private static uint QueryForegroundProcessId()
    {
        var foreground = GetForegroundWindow();
        if (foreground == IntPtr.Zero) return 0;
        _ = GetWindowThreadProcessId(foreground, out var pid);
        return pid;
    }

    private static IReadOnlyList<uint> QueryCursorAndVisibleWindowPids()
    {
        var pids = t_warmPids ??= new List<uint>(MaxWarmPidsPerRefresh);
        var seen = t_warmPidSeen ??= new HashSet<uint>();
        pids.Clear();
        seen.Clear();
        try
        {
            if (GetCursorPos(out var pt))
            {
                var hit = WindowFromPoint(pt);
                var root = hit != IntPtr.Zero ? GetAncestor(hit, GaRoot) : IntPtr.Zero;
                if (root == IntPtr.Zero) root = hit;
                if (root != IntPtr.Zero)
                {
                    _ = GetWindowThreadProcessId(root, out var cursorPid);
                    if (cursorPid != 0 && seen.Add(cursorPid))
                    {
                        pids.Add(cursorPid);
                    }
                }
            }

            _ = EnumWindows(WarmEnumProc, IntPtr.Zero);
            return pids.Count == 0 ? Array.Empty<uint>() : pids.ToArray();
        }
        finally
        {
            pids.Clear();
            seen.Clear();
        }
    }

    private static bool CollectVisibleWindowPid(IntPtr hwnd, IntPtr lParam)
    {
        var pids = t_warmPids;
        var seen = t_warmPidSeen;
        if (pids is null || seen is null || pids.Count >= MaxWarmPidsPerRefresh)
        {
            return false;
        }
        if (!IsWindowVisible(hwnd))
        {
            return true;
        }
        _ = GetWindowThreadProcessId(hwnd, out var pid);
        if (pid != 0 && seen.Add(pid))
        {
            pids.Add(pid);
            if (pids.Count >= MaxWarmPidsPerRefresh)
            {
                return false;
            }
        }
        return true;
    }

    private static string QueryProcessName(uint pid)
    {
        var handle = OpenProcess(ProcessQueryLimitedInformation, false, pid);
        if (handle == IntPtr.Zero) return string.Empty;
        try
        {
            var buffer = new char[512];
            var length = (uint)buffer.Length;
            if (!QueryFullProcessImageNameW(handle, 0, buffer, ref length) || length == 0)
            {
                return string.Empty;
            }
            return MouseGestureContract.NormalizeProcessName(new string(buffer, 0, (int)length));
        }
        finally
        {
            _ = CloseHandle(handle);
        }
    }

    private async Task RunReplayLoopAsync()
    {
        await foreach (var item in _replayQueue.Reader.ReadAllAsync())
        {
            SendSyntheticButtonClick(item.Button, item.X, item.Y);
        }
    }

    internal static (int Dx, int Dy, bool Valid) MapToVirtualDesktopAbsolute(
        int x,
        int y,
        int virtualLeft,
        int virtualTop,
        int virtualWidth,
        int virtualHeight)
    {
        if (virtualWidth <= 0 || virtualHeight <= 0)
        {
            return (0, 0, false);
        }
        var clampedX = Math.Clamp(x, virtualLeft, virtualLeft + virtualWidth - 1);
        var clampedY = Math.Clamp(y, virtualTop, virtualTop + virtualHeight - 1);
        var dx = virtualWidth == 1
            ? 0
            : (int)Math.Round((clampedX - virtualLeft) * 65535.0 / (virtualWidth - 1));
        var dy = virtualHeight == 1
            ? 0
            : (int)Math.Round((clampedY - virtualTop) * 65535.0 / (virtualHeight - 1));
        return (Math.Clamp(dx, 0, 65535), Math.Clamp(dy, 0, 65535), true);
    }

    private static void SendSyntheticButtonClick(MouseGestureTriggerButton button, int x, int y)
    {
        var (downFlag, upFlag, mouseData) = button switch
        {
            MouseGestureTriggerButton.Right => (0x0008u, 0x0010u, 0u),
            MouseGestureTriggerButton.Middle => (0x0020u, 0x0040u, 0u),
            MouseGestureTriggerButton.X1 => (0x0080u, 0x0100u, 1u),
            MouseGestureTriggerButton.X2 => (0x0080u, 0x0100u, 2u),
            _ => (0x0008u, 0x0010u, 0u)
        };
        var (dx, dy, hasCoords) = MapToVirtualDesktopAbsolute(
            x,
            y,
            GetSystemMetrics(SmXVirtualScreen),
            GetSystemMetrics(SmYVirtualScreen),
            GetSystemMetrics(SmCxVirtualScreen),
            GetSystemMetrics(SmCyVirtualScreen));
        NativeInput[] inputs;
        if (hasCoords)
        {
            const uint absFlags = MouseEventfAbsolute | MouseEventfVirtualDesk;
            inputs =
            [
                new NativeInput
                {
                    Type = 0,
                    Union = new InputUnion
                    {
                        Mouse = new MouseInput
                        {
                            Dx = dx,
                            Dy = dy,
                            Flags = MouseEventfMove | absFlags,
                            ExtraInfo = MouseGestureStateMachine.SyntheticClickMarker
                        }
                    }
                },
                new NativeInput
                {
                    Type = 0,
                    Union = new InputUnion
                    {
                        Mouse = new MouseInput
                        {
                            Dx = dx,
                            Dy = dy,
                            MouseData = mouseData,
                            Flags = downFlag | absFlags,
                            ExtraInfo = MouseGestureStateMachine.SyntheticClickMarker
                        }
                    }
                },
                new NativeInput
                {
                    Type = 0,
                    Union = new InputUnion
                    {
                        Mouse = new MouseInput
                        {
                            Dx = dx,
                            Dy = dy,
                            MouseData = mouseData,
                            Flags = upFlag | absFlags,
                            ExtraInfo = MouseGestureStateMachine.SyntheticClickMarker
                        }
                    }
                }
            ];
        }
        else
        {
            inputs =
            [
                new NativeInput
                {
                    Type = 0,
                    Union = new InputUnion
                    {
                        Mouse = new MouseInput
                        {
                            MouseData = mouseData,
                            Flags = downFlag,
                            ExtraInfo = MouseGestureStateMachine.SyntheticClickMarker
                        }
                    }
                },
                new NativeInput
                {
                    Type = 0,
                    Union = new InputUnion
                    {
                        Mouse = new MouseInput
                        {
                            MouseData = mouseData,
                            Flags = upFlag,
                            ExtraInfo = MouseGestureStateMachine.SyntheticClickMarker
                        }
                    }
                }
            ];
        }
        _ = SendInput((uint)inputs.Length, inputs, Marshal.SizeOf<NativeInput>());
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct NativePoint { public int X; public int Y; }

    [StructLayout(LayoutKind.Sequential)]
    internal struct MsLlHookStruct
    {
        public NativePoint Pt;
        public uint MouseData;
        public uint Flags;
        public uint Time;
        public nuint DwExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativeMsg
    {
        public IntPtr Hwnd;
        public uint Message;
        public IntPtr WParam;
        public IntPtr LParam;
        public uint Time;
        public NativePoint Pt;
        public uint LPrivate;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativeInput
    {
        public uint Type;
        public InputUnion Union;
    }

    [StructLayout(LayoutKind.Explicit)]
    private struct InputUnion
    {
        [FieldOffset(0)] public MouseInput Mouse;
        [FieldOffset(0)] public KeybdInput Keyboard;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MouseInput
    {
        public int Dx;
        public int Dy;
        public uint MouseData;
        public uint Flags;
        public uint Time;
        public nuint ExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct KeybdInput
    {
        public ushort VirtualKey;
        public ushort ScanCode;
        public uint Flags;
        public uint Time;
        public nuint ExtraInfo;
    }

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr SetWindowsHookExW(int idHook, LowLevelHookProc lpfn, IntPtr hMod, uint dwThreadId);

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool UnhookWindowsHookEx(IntPtr hhk);

    [DllImport("user32.dll")]
    private static extern IntPtr CallNextHookEx(IntPtr hhk, int nCode, IntPtr wParam, IntPtr lParam);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr GetModuleHandleW(string? lpModuleName);

    [DllImport("kernel32.dll")]
    private static extern uint GetCurrentThreadId();

    [DllImport("user32.dll")]
    private static extern int GetMessageW(out NativeMsg lpMsg, IntPtr hWnd, uint wMsgFilterMin, uint wMsgFilterMax);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PeekMessageW(out NativeMsg lpMsg, IntPtr hWnd, uint wMsgFilterMin, uint wMsgFilterMax, uint wRemoveMsg);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool TranslateMessage(ref NativeMsg lpMsg);

    [DllImport("user32.dll")]
    private static extern IntPtr DispatchMessageW(ref NativeMsg lpMsg);

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PostThreadMessageW(uint idThread, uint msg, IntPtr wParam, IntPtr lParam);

    [DllImport("user32.dll")]
    private static extern IntPtr WindowFromPoint(NativePoint point);

    [DllImport("user32.dll")]
    private static extern IntPtr GetAncestor(IntPtr hwnd, uint gaFlags);

    [DllImport("user32.dll")]
    private static extern IntPtr GetForegroundWindow();

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);

    [DllImport("user32.dll")]
    private static extern int GetSystemMetrics(int nIndex);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr OpenProcess(uint dwDesiredAccess, [MarshalAs(UnmanagedType.Bool)] bool bInheritHandle, uint dwProcessId);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool QueryFullProcessImageNameW(IntPtr hProcess, uint dwFlags, [Out] char[] lpExeName, ref uint lpdwSize);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseHandle(IntPtr hObject);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint SendInput(uint nInputs, NativeInput[] pInputs, int cbSize);

    [DllImport("user32.dll")]
    private static extern short GetAsyncKeyState(int vKey);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetCursorPos(out NativePoint lpPoint);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsWindowVisible(IntPtr hWnd);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);
}

internal sealed class MouseGesturePointerContextCache
{
    private const int MaxProcessEntries = 128;
    internal static readonly TimeSpan DefaultProcessEntryTtl = TimeSpan.FromSeconds(5);

    private readonly record struct CachedProcessEntry(string Name, long ExpiresAtMs);

    private readonly Func<bool> _queryFullscreen;
    private readonly Func<uint, string> _queryProcessName;
    private readonly Func<uint> _queryForegroundPid;
    private readonly Func<IReadOnlyList<uint>>? _queryWarmPids;
    private readonly TimeSpan _refreshInterval;
    private readonly long _processEntryTtlMs;
    private readonly long _processEntryRenewMarginMs;
    private readonly Func<long> _nowMs;
    private readonly ConcurrentDictionary<uint, CachedProcessEntry> _processNames = new();
    private readonly Channel<uint> _pendingPids = Channel.CreateBounded<uint>(
        new BoundedChannelOptions(32)
        {
            FullMode = BoundedChannelFullMode.DropOldest,
            SingleReader = false,
            SingleWriter = false
        });
    private int _isFullscreen;
    private int _resetGeneration;

    public MouseGesturePointerContextCache(
        Func<bool> queryFullscreen,
        Func<uint, string> queryProcessName,
        Func<uint> queryForegroundPid,
        TimeSpan refreshInterval,
        Func<IReadOnlyList<uint>>? queryWarmPids = null,
        TimeSpan? processEntryTtl = null,
        Func<long>? nowMs = null)
    {
        _queryFullscreen = queryFullscreen;
        _queryProcessName = queryProcessName;
        _queryForegroundPid = queryForegroundPid;
        _queryWarmPids = queryWarmPids;
        _refreshInterval = refreshInterval;
        _processEntryTtlMs = Math.Max(1L, (long)(processEntryTtl ?? DefaultProcessEntryTtl).TotalMilliseconds);
        var desiredMarginMs = Math.Max(1L, (long)_refreshInterval.TotalMilliseconds * 2);
        _processEntryRenewMarginMs = Math.Min(_processEntryTtlMs / 2, desiredMarginMs);
        _nowMs = nowMs ?? (() => Environment.TickCount64);
    }

    public bool IsFullscreenCached => Volatile.Read(ref _isFullscreen) != 0;

    public string GetCachedProcessNameOrSchedule(uint pid)
    {
        if (pid == 0) return string.Empty;
        var now = _nowMs();
        if (_processNames.TryGetValue(pid, out var cached) && now < cached.ExpiresAtMs)
        {
            return cached.Name;
        }
        _pendingPids.Writer.TryWrite(pid);
        return string.Empty;
    }

    public void Reset()
    {
        Interlocked.Increment(ref _resetGeneration);
        Volatile.Write(ref _isFullscreen, 0);
        _processNames.Clear();
        while (_pendingPids.Reader.TryRead(out _)) { }
    }

    public void RefreshOnce(bool checkFullscreen)
    {
        var generation = Volatile.Read(ref _resetGeneration);
        var fullscreen = false;
        if (checkFullscreen)
        {
            try { fullscreen = _queryFullscreen(); } catch { fullscreen = false; }
        }
        if (Volatile.Read(ref _resetGeneration) == generation)
        {
            Volatile.Write(ref _isFullscreen, fullscreen ? 1 : 0);
        }

        var now = _nowMs();
        var fgPid = 0u;
        try { fgPid = _queryForegroundPid(); } catch { fgPid = 0; }
        if (fgPid != 0 && NeedsRefresh(fgPid, now))
        {
            CacheProcessName(fgPid, now, generation);
        }

        if (_queryWarmPids is not null)
        {
            IReadOnlyList<uint>? warmPids = null;
            try { warmPids = _queryWarmPids(); } catch { warmPids = null; }
            if (warmPids is not null)
            {
                for (var i = 0; i < warmPids.Count; i++)
                {
                    var pid = warmPids[i];
                    if (pid != 0 && NeedsRefresh(pid, now))
                    {
                        CacheProcessName(pid, now, generation);
                    }
                }
            }
        }

        while (_pendingPids.Reader.TryRead(out var pid))
        {
            if (pid != 0 && NeedsRefresh(pid, now))
            {
                CacheProcessName(pid, now, generation);
            }
        }
    }

    public async Task RunRefreshLoopAsync(Func<bool> shouldCheckFullscreen, CancellationToken ct)
    {
        // One pending read spans idle refreshes; canceling it every interval would throw each time.
        Task<bool>? waitRead = null;
        while (!ct.IsCancellationRequested)
        {
            RefreshOnce(shouldCheckFullscreen());
            if (ct.IsCancellationRequested)
            {
                break;
            }
            try
            {
                using var delayCts = CancellationTokenSource.CreateLinkedTokenSource(ct);
                waitRead ??= _pendingPids.Reader.WaitToReadAsync(ct).AsTask();
                var delay = Task.Delay(_refreshInterval, delayCts.Token);
                _ = await Task.WhenAny(waitRead, delay).ConfigureAwait(false);
                delayCts.Cancel();
                if (waitRead.IsCompleted)
                {
                    _ = await waitRead.ConfigureAwait(false);
                    waitRead = null;
                }
            }
            catch (OperationCanceledException)
            {
                break;
            }
            catch (ObjectDisposedException)
            {
                break;
            }
        }
    }

    private bool NeedsRefresh(uint pid, long now) =>
        !_processNames.TryGetValue(pid, out var entry) || now + _processEntryRenewMarginMs >= entry.ExpiresAtMs;

    private void CacheProcessName(uint pid, long now, int generation)
    {
        string name;
        try { name = _queryProcessName(pid); } catch { name = string.Empty; }
        if (Volatile.Read(ref _resetGeneration) != generation)
        {
            return;
        }
        if (string.IsNullOrEmpty(name))
        {
            _processNames.TryRemove(pid, out _);
            return;
        }
        if (_processNames.Count >= MaxProcessEntries)
        {
            foreach (var kv in _processNames)
            {
                if (now >= kv.Value.ExpiresAtMs)
                {
                    _processNames.TryRemove(kv.Key, out _);
                }
            }
            if (_processNames.Count >= MaxProcessEntries)
            {
                _processNames.Clear();
            }
        }
        _processNames[pid] = new CachedProcessEntry(name, now + _processEntryTtlMs);
    }
}

internal sealed class OnDemandKeyboardHookController
{
    private readonly Func<IntPtr> _install;
    private readonly Action<IntPtr> _uninstall;
    private IntPtr _handle;

    public OnDemandKeyboardHookController(Func<IntPtr> install, Action<IntPtr> uninstall)
    {
        _install = install;
        _uninstall = uninstall;
    }

    public IntPtr CurrentHandle => _handle;
    public bool IsInstalled => _handle != IntPtr.Zero;

    public void Sync(bool gestureActiveOrPending)
    {
        if (gestureActiveOrPending)
        {
            if (_handle == IntPtr.Zero)
            {
                _handle = _install();
            }
        }
        else if (_handle != IntPtr.Zero)
        {
            var handle = _handle;
            _handle = IntPtr.Zero;
            _uninstall(handle);
        }
    }

    public void ForceUninstall() => Sync(false);
}
