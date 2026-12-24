using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading.Channels;
using NxTools.PlatformHost.Diagnostics;

namespace NxTools.PlatformHost.Windows.SelectionDot;

internal enum PointerCursorClass
{
    UnknownOrCustom = 0,
    IBeam = 1,
    ArrowOrHand = 2,
    NonSelectableDrag = 3
}

internal readonly record struct SelectionGestureCandidate(
    Guid CorrelationId,
    int StartX,
    int StartY,
    int EndX,
    int EndY,
    bool IsDoubleClick,
    bool HasTextSelectionCursor = true,
    bool IsKeyboardSummon = false,
    bool WaitForModifierRelease = false);

/// <summary>
/// Pure deterministic gesture/dismiss state machine exercised inside both unit
/// fixtures and the zero-blocking WH_MOUSE_LL / on-demand WH_KEYBOARD_LL hook.
/// </summary>
internal sealed class SelectionDotTriggerStateMachine
{
    private const long MaxDragDurationMs = 15_000;
    private const int DefaultDragThresholdPx = 6;
    private const long CursorSampleIntervalMs = 16;

    private bool _pointerDown;
    private int _downX;
    private int _downY;
    private long _downTickMs;
    private bool _sawIBeam;
    private bool _sawForbiddenCursor;
    private bool _sawRequiredModifier;
    private long _lastCursorSampleTickMs;
    private long _lastClickTickMs;
    private int _lastClickX;
    private int _lastClickY;

    internal void Reset()
    {
        _pointerDown = false;
        _sawIBeam = false;
        _sawForbiddenCursor = false;
        _sawRequiredModifier = false;
        _lastCursorSampleTickMs = 0;
        _lastClickTickMs = 0;
    }

    private void ObserveCursor(PointerCursorClass cursor)
    {
        switch (cursor)
        {
            case PointerCursorClass.IBeam:
                _sawIBeam = true;
                break;
            case PointerCursorClass.NonSelectableDrag:
                _sawForbiddenCursor = true;
                break;
        }
    }

    internal (SelectionGestureCandidate? Candidate, string? DismissReason) OnLeftButtonDown(
        int x,
        int y,
        long tickMs,
        bool insideDotSurface,
        bool surfaceActive,
        PointerCursorClass cursor = PointerCursorClass.ArrowOrHand,
        bool requiredModifierHeld = true)
    {
        if (insideDotSurface)
        {
            _pointerDown = false;
            _sawIBeam = false;
            _sawForbiddenCursor = false;
            _sawRequiredModifier = false;
            return (null, null);
        }
        _pointerDown = true;
        _downX = x;
        _downY = y;
        _downTickMs = tickMs;
        _sawIBeam = false;
        _sawForbiddenCursor = false;
        _sawRequiredModifier = requiredModifierHeld;
        ObserveCursor(cursor);
        _lastCursorSampleTickMs = tickMs;
        return (null, surfaceActive ? "outside_pointer" : null);
    }

    internal void OnPointerMove(long tickMs, Func<PointerCursorClass> sampleCursor)
    {
        if (!_pointerDown || _sawIBeam) return;
        if (tickMs - _lastCursorSampleTickMs < CursorSampleIntervalMs) return;
        _lastCursorSampleTickMs = tickMs;
        ObserveCursor(sampleCursor());
    }

    internal SelectionGestureCandidate? OnLeftButtonUp(
        int x,
        int y,
        long tickMs,
        bool insideDotSurface,
        bool triggerOnDrag,
        bool triggerOnDoubleClick,
        int dragThresholdPx = DefaultDragThresholdPx,
        int doubleClickTimeMs = 500,
        int doubleClickRadiusPx = 8,
        PointerCursorClass cursor = PointerCursorClass.ArrowOrHand,
        bool requiredModifierHeld = true,
        bool hasTriggerModifier = false)
    {
        if (insideDotSurface || !_pointerDown)
        {
            _pointerDown = false;
            _sawIBeam = false;
            _sawForbiddenCursor = false;
            _sawRequiredModifier = false;
            return null;
        }
        _pointerDown = false;
        ObserveCursor(cursor);
        var modifierSatisfied = !hasTriggerModifier || _sawRequiredModifier || requiredModifierHeld;
        // Allow text selection when I-beam appeared at any point, OR when no explicit
        // non-selectable resize/pan cursor appeared.
        var allowTextFallback = _sawIBeam || !_sawForbiddenCursor;
        _sawIBeam = false;
        _sawForbiddenCursor = false;
        _sawRequiredModifier = false;

        var dx = x - _downX;
        var dy = y - _downY;
        var distanceSq = (long)dx * dx + (long)dy * dy;
        var threshold = Math.Max(4, dragThresholdPx);
        var duration = tickMs - _downTickMs;

        if (triggerOnDrag && distanceSq >= (long)threshold * threshold && duration is >= 0 and <= MaxDragDurationMs)
        {
            _lastClickTickMs = 0;
            if (!modifierSatisfied) return null;
            return new SelectionGestureCandidate(
                Guid.NewGuid(),
                _downX,
                _downY,
                x,
                y,
                IsDoubleClick: false,
                HasTextSelectionCursor: allowTextFallback,
                IsKeyboardSummon: false,
                WaitForModifierRelease: hasTriggerModifier);
        }

        if (triggerOnDoubleClick && distanceSq < (long)threshold * threshold)
        {
            var dt = tickMs - _lastClickTickMs;
            var cdx = Math.Abs(x - _lastClickX);
            var cdy = Math.Abs(y - _lastClickY);
            _lastClickTickMs = tickMs;
            _lastClickX = x;
            _lastClickY = y;
            if (dt > 0 && dt <= doubleClickTimeMs && cdx <= doubleClickRadiusPx && cdy <= doubleClickRadiusPx)
            {
                if (!modifierSatisfied) return null;
                return new SelectionGestureCandidate(
                    Guid.NewGuid(),
                    _downX,
                    _downY,
                    x,
                    y,
                    IsDoubleClick: true,
                    HasTextSelectionCursor: allowTextFallback,
                    IsKeyboardSummon: false,
                    WaitForModifierRelease: hasTriggerModifier);
            }
        }
        else
        {
            _lastClickTickMs = 0;
        }

        return null;
    }

    internal static bool IsModifierOnlyKey(uint vkCode) =>
        vkCode is 0x10 or 0x11 or 0x12 // Shift, Ctrl, Alt
            or 0x5B or 0x5C            // LWin, RWin
            or >= 0xA0 and <= 0xA5;    // LShift..RMenu

    internal string? OnOtherButtonOrWheel(bool insideDotSurface, bool surfaceActive, bool isWheel)
    {
        if (!surfaceActive || insideDotSurface) return null;
        return isWheel ? "wheel" : "outside_pointer";
    }
}

/// <summary>
/// Owns one dedicated WH_MOUSE_LL thread installed only while Selection Dot is enabled.
/// Installs an on-demand WH_KEYBOARD_LL hook only while the dot/toolbar surface is active.
/// Zero UIA/Shell/IPC work runs inside hook callbacks.
/// </summary>
internal sealed class SelectionDotHookMonitor : IDisposable
{
    private const int WhKeyboardLl = 13;
    private const int WhMouseLl = 14;
    private const int WmMouseMove = 0x0200;
    private const int WmLButtonDown = 0x0201;
    private const int WmLButtonUp = 0x0202;
    private const int WmRButtonDown = 0x0204;
    private const int WmMButtonDown = 0x0207;
    private const int WmMouseWheel = 0x020A;
    private const int WmKeyDown = 0x0100;
    private const int WmSysKeyDown = 0x0104;
    private const uint WmQuit = 0x0012;
    private const uint WmHotkey = 0x0312;
    private const uint WmAppSyncKeyboard = 0x8010;
    private const uint WmAppSyncHotkey = 0x8011;
    private const int SelectionDotHotkeyId = 0x4E58;
    private const uint ModNoRepeat = 0x4000;
    private const int VkShift = 0x10;
    private const int VkControl = 0x11;
    private const int VkMenu = 0x12;
    private const uint GaRoot = 2;
    private const uint WmNcHitTest = 0x0084;
    private const int HtCaption = 2;
    private const int HtHScroll = 6;
    private const int HtVScroll = 7;
    private const int HtMinButton = 8;
    private const int HtMaxButton = 9;
    private const int HtLeft = 10;
    private const int HtBottomRight = 17;
    private const int HtClose = 20;
    private const uint LlkhfInjected = 0x0000_0010;
    private const int IdcArrow = 32512;
    private const int IdcIBeam = 32513;
    private const int IdcWait = 32514;
    private const int IdcCross = 32515;
    private const int IdcSizeNwSe = 32642;
    private const int IdcSizeNeSw = 32643;
    private const int IdcSizeWe = 32644;
    private const int IdcSizeNs = 32645;
    private const int IdcSizeAll = 32646;
    private const int IdcNo = 32648;
    private const int IdcHand = 32649;
    private const int SmCxDoubleClk = 36;
    private const uint CursorShowing = 0x0000_0001;

    private static readonly IntPtr SystemArrowCursor = LoadCursorW(IntPtr.Zero, new IntPtr(IdcArrow));
    private static readonly IntPtr SystemIBeamCursor = LoadCursorW(IntPtr.Zero, new IntPtr(IdcIBeam));
    private static readonly IntPtr SystemHandCursor = LoadCursorW(IntPtr.Zero, new IntPtr(IdcHand));
    private static readonly HashSet<IntPtr> ForbiddenDragCursors =
    [
        LoadCursorW(IntPtr.Zero, new IntPtr(IdcWait)),
        LoadCursorW(IntPtr.Zero, new IntPtr(IdcCross)),
        LoadCursorW(IntPtr.Zero, new IntPtr(IdcSizeNwSe)),
        LoadCursorW(IntPtr.Zero, new IntPtr(IdcSizeNeSw)),
        LoadCursorW(IntPtr.Zero, new IntPtr(IdcSizeWe)),
        LoadCursorW(IntPtr.Zero, new IntPtr(IdcSizeNs)),
        LoadCursorW(IntPtr.Zero, new IntPtr(IdcSizeAll)),
        LoadCursorW(IntPtr.Zero, new IntPtr(IdcNo))
    ];

    private readonly uint _desktopProcessId;
    private readonly uint _selfProcessId = (uint)Environment.ProcessId;
    private readonly SelectionDotTextCapture _textCapture;
    private readonly Action<SelectionCapturedPayload> _onCaptured;
    private readonly Action<string> _onDismiss;
    private readonly Action<bool, string?, int?> _onHealth;
    private readonly IPlatformLog _log;
    private readonly SelectionDotTriggerStateMachine _stateMachine = new();
    private readonly object _lifecycle = new();
    private readonly LowLevelHookProc _mouseProc;
    private readonly LowLevelHookProc _keyboardProc;
    private readonly Channel<SelectionGestureCandidate> _captureQueue =
        Channel.CreateBounded<SelectionGestureCandidate>(new BoundedChannelOptions(1)
        {
            FullMode = BoundedChannelFullMode.DropOldest,
            SingleReader = true,
            SingleWriter = false
        });
    private readonly CancellationTokenSource _disposeCts = new();
    private readonly Task _captureWorker;

    private volatile SelectionDotConfigureRequest _config = SelectionDotConfigureRequest.Disabled;
    private volatile HashSet<string> _excludedSet = new(StringComparer.OrdinalIgnoreCase);
    private HookRun? _hookRun;
    private int _disposed;

    private delegate IntPtr LowLevelHookProc(int nCode, IntPtr wParam, IntPtr lParam);

    /// <summary>
    /// One hook thread and everything it installed. A thread that outlives its stop timeout
    /// releases only its own hooks, never those of the run that replaced it.
    /// </summary>
    private sealed class HookRun
    {
        // The hook thread can signal after the starter stopped waiting, so the event is left to
        // the GC: it owns no kernel handle.
        internal readonly ManualResetEventSlim Started = new(false);
        internal Thread Thread = null!;
        internal volatile uint ThreadId;
        internal volatile bool StopRequested;
        internal IntPtr MouseHook;
        internal IntPtr KeyboardHook;
        internal ClipboardHotKeyBinding? RegisteredHotkey;
    }

    public SelectionDotHookMonitor(
        uint desktopProcessId,
        SelectionDotTextCapture textCapture,
        Action<SelectionCapturedPayload> onCaptured,
        Action<string> onDismiss,
        Action<bool, string?, int?> onHealth,
        IPlatformLog log)
    {
        _desktopProcessId = desktopProcessId;
        _textCapture = textCapture;
        _onCaptured = onCaptured;
        _onDismiss = onDismiss;
        _onHealth = onHealth;
        _log = log;
        _mouseProc = MouseHookCallback;
        _keyboardProc = KeyboardHookCallback;
        _captureWorker = Task.Run(() => CaptureWorkerLoopAsync(_disposeCts.Token));
    }

    public void Configure(SelectionDotConfigureRequest request)
    {
        if (Volatile.Read(ref _disposed) != 0) return;

        var excluded = new HashSet<string>(request.ExcludedProcesses, StringComparer.OrdinalIgnoreCase);
        _excludedSet = excluded;
        var previous = _config;
        _config = request;

        lock (_lifecycle)
        {
            if (Volatile.Read(ref _disposed) != 0) return;
            if (!request.Enabled)
            {
                StopHookThreadLocked();
                _stateMachine.Reset();
                return;
            }
            if (_hookRun is not { } run)
            {
                StartHookThreadLocked();
            }
            else if (run.ThreadId != 0)
            {
                if (previous.SurfaceActive != request.SurfaceActive)
                {
                    _ = PostThreadMessageW(run.ThreadId, WmAppSyncKeyboard, UIntPtr.Zero, IntPtr.Zero);
                }
                if (!HotkeySpecEquals(previous, request))
                {
                    _ = PostThreadMessageW(run.ThreadId, WmAppSyncHotkey, UIntPtr.Zero, IntPtr.Zero);
                }
            }
        }
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
        _config = SelectionDotConfigureRequest.Disabled;
        _disposeCts.Cancel();
        _captureQueue.Writer.TryComplete();
        lock (_lifecycle)
        {
            StopHookThreadLocked();
        }
        try { _captureWorker.Wait(TimeSpan.FromSeconds(2)); } catch { }
        _disposeCts.Dispose();
    }

    private void StartHookThreadLocked()
    {
        var run = new HookRun();
        run.Thread = new Thread(() => HookThreadMain(run))
        {
            IsBackground = true,
            Name = "NxTools.SelectionDot.Hook"
        };
        _hookRun = run;
        run.Thread.Start();
        run.Started.Wait(TimeSpan.FromSeconds(2));
    }

    private void StopHookThreadLocked()
    {
        if (Interlocked.Exchange(ref _hookRun, null) is not { } run) return;
        run.StopRequested = true;
        if (run.ThreadId != 0)
        {
            _ = PostThreadMessageW(run.ThreadId, WmQuit, UIntPtr.Zero, IntPtr.Zero);
        }
        if (run.Thread.IsAlive)
        {
            run.Thread.Join(TimeSpan.FromSeconds(2));
        }
    }

    private void HookThreadMain(HookRun run)
    {
        try
        {
            // The message queue must exist before the thread id is published, otherwise a posted
            // WM_QUIT is lost.
            _ = PeekMessageW(out _, IntPtr.Zero, 0, 0, 0);
            run.ThreadId = GetCurrentThreadId();
            if (run.StopRequested) return;

            var module = GetModuleHandleW(null);
            run.MouseHook = SetWindowsHookExW(WhMouseLl, _mouseProc, module, 0);
            if (run.MouseHook == IntPtr.Zero)
            {
                var err = Marshal.GetLastWin32Error();
                if (!run.StopRequested) _onHealth(false, "mouse_hook_install_failed", err);
                return;
            }
            SyncKeyboardHookOnThread(run, module);
            SyncSummonHotkeyOnThread(run);
            run.Started.Set();
            _onHealth(true, null, null);

            while (GetMessageW(out var msg, IntPtr.Zero, 0, 0) > 0)
            {
                if (msg.message == WmAppSyncKeyboard)
                {
                    SyncKeyboardHookOnThread(run, module);
                    continue;
                }
                if (msg.message == WmAppSyncHotkey)
                {
                    SyncSummonHotkeyOnThread(run);
                    continue;
                }
                if (msg.message == WmHotkey && msg.wParam == new UIntPtr(SelectionDotHotkeyId))
                {
                    EnqueueKeyboardSummonCandidate();
                    continue;
                }
                _ = TranslateMessage(ref msg);
                _ = DispatchMessageW(ref msg);
            }
        }
        catch (Exception error)
        {
            _log.Write("error", "selection_dot.hook.failed", null, new Dictionary<string, object?>
            {
                ["exception_type"] = error.GetType().Name,
                ["hresult"] = $"0x{error.HResult:X8}"
            });
        }
        finally
        {
            UnregisterSummonHotkeyOnThread(run);
            if (run.KeyboardHook != IntPtr.Zero)
            {
                _ = UnhookWindowsHookEx(run.KeyboardHook);
                run.KeyboardHook = IntPtr.Zero;
            }
            if (run.MouseHook != IntPtr.Zero)
            {
                _ = UnhookWindowsHookEx(run.MouseHook);
                run.MouseHook = IntPtr.Zero;
            }
            // A run that ended without being stopped is retired here so the next Configure starts
            // a new one. The hook thread must not take _lifecycle: Stop holds it while joining.
            _ = Interlocked.CompareExchange(ref _hookRun, null, run);
            run.Started.Set();
        }
    }

    private void SyncKeyboardHookOnThread(HookRun run, IntPtr module)
    {
        var wantKeyboard = _config.Enabled && _config.SurfaceActive;
        if (wantKeyboard && run.KeyboardHook == IntPtr.Zero)
        {
            run.KeyboardHook = SetWindowsHookExW(WhKeyboardLl, _keyboardProc, module, 0);
        }
        else if (!wantKeyboard && run.KeyboardHook != IntPtr.Zero)
        {
            _ = UnhookWindowsHookEx(run.KeyboardHook);
            run.KeyboardHook = IntPtr.Zero;
        }
    }

    private void SyncSummonHotkeyOnThread(HookRun run)
    {
        var cfg = _config;
        ClipboardHotKeyBinding? desired = null;
        if (cfg.Enabled &&
            !string.IsNullOrWhiteSpace(cfg.SummonHotkeyKey) &&
            cfg.SummonHotkeyModifiers is { Length: > 0 } mods &&
            ClipboardHotKeyBinding.TryCreate(
                mods,
                cfg.SummonHotkeyKey,
                cfg.SummonHotkeyDisplay,
                "selection-dot",
                out var parsed,
                out _))
        {
            desired = parsed;
        }

        if (Equals(run.RegisteredHotkey, desired))
            return;

        UnregisterSummonHotkeyOnThread(run);
        if (desired is null)
            return;

        if (RegisterHotKey(IntPtr.Zero, SelectionDotHotkeyId, desired.Modifiers | ModNoRepeat, desired.VirtualKey))
        {
            run.RegisteredHotkey = desired;
        }
        else
        {
            var err = Marshal.GetLastWin32Error();
            _log.Write("warning", "selection_dot.hotkey.register_failed", null, new Dictionary<string, object?>
            {
                ["display"] = desired.Display,
                ["native_error_code"] = err
            });
        }
    }

    private static void UnregisterSummonHotkeyOnThread(HookRun run)
    {
        if (run.RegisteredHotkey is not null)
        {
            _ = UnregisterHotKey(IntPtr.Zero, SelectionDotHotkeyId);
            run.RegisteredHotkey = null;
        }
    }

    private void EnqueueKeyboardSummonCandidate()
    {
        var cfg = _config;
        if (!cfg.Enabled) return;
        _ = GetCursorPos(out var pt);
        var candidate = new SelectionGestureCandidate(
            Guid.NewGuid(),
            pt.X,
            pt.Y,
            pt.X,
            pt.Y,
            IsDoubleClick: false,
            HasTextSelectionCursor: true,
            IsKeyboardSummon: true,
            WaitForModifierRelease: true);
        _captureQueue.Writer.TryWrite(candidate);
    }

    private static bool HotkeySpecEquals(SelectionDotConfigureRequest a, SelectionDotConfigureRequest b) =>
        string.Equals(a.SummonHotkeyKey, b.SummonHotkeyKey, StringComparison.OrdinalIgnoreCase) &&
        string.Equals(a.SummonHotkeyDisplay, b.SummonHotkeyDisplay, StringComparison.Ordinal) &&
        (a.SummonHotkeyModifiers ?? []).SequenceEqual(b.SummonHotkeyModifiers ?? [], StringComparer.OrdinalIgnoreCase);

    internal static bool IsProcessAllowedByFilter(string processName, string filterMode, IReadOnlySet<string> processList)
    {
        if (string.Equals(filterMode, "whitelist", StringComparison.OrdinalIgnoreCase))
        {
            return !string.IsNullOrEmpty(processName) && processList.Contains(processName);
        }
        return string.IsNullOrEmpty(processName) || !processList.Contains(processName);
    }

    private static bool IsTriggerModifierHeld(string triggerModifier) =>
        triggerModifier switch
        {
            "alt" => (GetAsyncKeyState(VkMenu) & 0x8000) != 0,
            "ctrl" => (GetAsyncKeyState(VkControl) & 0x8000) != 0,
            "shift" => (GetAsyncKeyState(VkShift) & 0x8000) != 0,
            _ => true
        };

    private IntPtr MouseHookCallback(int nCode, IntPtr wParam, IntPtr lParam)
    {
        if (nCode >= 0 && lParam != IntPtr.Zero)
        {
            var cfg = _config;
            if (cfg.Enabled)
            {
                var info = Marshal.PtrToStructure<MsLlHookStruct>(lParam);
                // Do NOT filter LLMHF_INJECTED: remote desktop clients (GameViewer, RDP, Parsec, ToDesk)
                // and virtual HID/touchpad drivers deliver legitimate user drags with LLMHF_INJECTED set.
                // SelectionDot never injects mouse events itself.
                var msg = wParam.ToInt32();
                var insideDot = cfg.SurfaceActive && IsPointInsideWindow(cfg.DotWindowHandle, info.pt.X, info.pt.Y);
                var tick = Environment.TickCount64;
                var hasTriggerMod = !string.Equals(cfg.TriggerModifier, "none", StringComparison.OrdinalIgnoreCase);
                switch (msg)
                {
                    case WmMouseMove:
                    {
                        _stateMachine.OnPointerMove(tick, QueryCurrentCursorClass);
                        break;
                    }
                    case WmLButtonDown:
                    {
                        var cursor = insideDot ? PointerCursorClass.ArrowOrHand : QueryCurrentCursorClass();
                        var modHeld = !hasTriggerMod || IsTriggerModifierHeld(cfg.TriggerModifier);
                        var (_, dismiss) = _stateMachine.OnLeftButtonDown(
                            info.pt.X,
                            info.pt.Y,
                            tick,
                            insideDot,
                            cfg.SurfaceActive,
                            cursor,
                            modHeld);
                        if (dismiss is not null) _onDismiss(dismiss);
                        break;
                    }
                    case WmLButtonUp:
                    {
                        var dblTime = (int)Math.Clamp(GetDoubleClickTime(), 150u, 1200u);
                        var dblRadius = Math.Clamp(GetSystemMetrics(SmCxDoubleClk), 8, 20);
                        var cursor = insideDot ? PointerCursorClass.ArrowOrHand : QueryCurrentCursorClass();
                        var modHeld = !hasTriggerMod || IsTriggerModifierHeld(cfg.TriggerModifier);
                        var candidate = _stateMachine.OnLeftButtonUp(
                            info.pt.X,
                            info.pt.Y,
                            tick,
                            insideDot,
                            cfg.TriggerOnDrag,
                            cfg.TriggerOnDoubleClick,
                            doubleClickTimeMs: dblTime,
                            doubleClickRadiusPx: dblRadius,
                            cursor: cursor,
                            requiredModifierHeld: modHeld,
                            hasTriggerModifier: hasTriggerMod);
                        if (candidate is { } ready)
                        {
                            _captureQueue.Writer.TryWrite(ready);
                        }
                        break;
                    }
                    case WmRButtonDown:
                    case WmMButtonDown:
                    {
                        var dismiss = _stateMachine.OnOtherButtonOrWheel(insideDot, cfg.SurfaceActive, isWheel: false);
                        if (dismiss is not null) _onDismiss(dismiss);
                        break;
                    }
                    case WmMouseWheel:
                    {
                        var dismiss = _stateMachine.OnOtherButtonOrWheel(insideDot, cfg.SurfaceActive, isWheel: true);
                        if (dismiss is not null) _onDismiss(dismiss);
                        break;
                    }
                }
            }
        }
        return CallNextHookEx(IntPtr.Zero, nCode, wParam, lParam);
    }

    private IntPtr KeyboardHookCallback(int nCode, IntPtr wParam, IntPtr lParam)
    {
        if (nCode >= 0 && lParam != IntPtr.Zero)
        {
            var cfg = _config;
            if (cfg.Enabled && cfg.SurfaceActive)
            {
                var msg = wParam.ToInt32();
                if (msg is WmKeyDown or WmSysKeyDown)
                {
                    var info = Marshal.PtrToStructure<KbdLlHookStruct>(lParam);
                    if ((info.flags & LlkhfInjected) == 0 && !SelectionDotTriggerStateMachine.IsModifierOnlyKey(info.vkCode))
                    {
                        _onDismiss("key_press");
                    }
                }
            }
        }
        return CallNextHookEx(IntPtr.Zero, nCode, wParam, lParam);
    }

    private async Task CaptureWorkerLoopAsync(CancellationToken cancellation)
    {
        var reader = _captureQueue.Reader;
        try
        {
            while (await reader.WaitToReadAsync(cancellation).ConfigureAwait(false))
            {
                while (reader.TryRead(out var candidate))
                {
                    try
                    {
                        ProcessCandidate(candidate, cancellation);
                    }
                    catch (OperationCanceledException) when (cancellation.IsCancellationRequested)
                    {
                        throw;
                    }
                    catch (Exception ex)
                    {
                        _log.Write("warning", "selection_dot.capture.worker_error", candidate.CorrelationId, new Dictionary<string, object?>
                        {
                            ["error_type"] = ex.GetType().Name,
                            ["hresult"] = $"0x{ex.HResult:X8}"
                        });
                    }
                }
            }
        }
        catch (OperationCanceledException)
        {
        }
    }

    private void ProcessCandidate(SelectionGestureCandidate candidate, CancellationToken cancellation)
    {
        var cfg = _config;
        if (!cfg.Enabled || cancellation.IsCancellationRequested) return;

        // Small settle delay so target app finishes committing selection after WM_LBUTTONUP.
        Thread.Sleep(25);
        if (cancellation.IsCancellationRequested) return;

        var fg = GetForegroundWindow();
        if (fg == IntPtr.Zero) return;
        var root = GetAncestor(fg, GaRoot);
        if (root == IntPtr.Zero) root = fg;
        if (root.ToInt64() == cfg.DotWindowHandle) return;

        var fgThread = GetWindowThreadProcessId(root, out var pid);
        if (pid == 0 || pid == _desktopProcessId || pid == _selfProcessId) return;

        var processName = TryQueryProcessName(pid);
        if (!IsProcessAllowedByFilter(processName, cfg.ProcessFilterMode, _excludedSet))
        {
            var reason = string.Equals(cfg.ProcessFilterMode, "whitelist", StringComparison.OrdinalIgnoreCase)
                ? "not_in_whitelist"
                : "excluded_process";
            LogCaptureSkipped(candidate, reason, processName);
            return;
        }

        if (cfg.SuppressInFullscreen && IsFullscreenActive())
        {
            LogCaptureSkipped(candidate, "fullscreen", processName);
            return;
        }

        // Reject drags that began on window chrome (caption, scrollbars, resize borders, caption buttons).
        if (!candidate.IsDoubleClick && !candidate.IsKeyboardSummon && IsNonClientDragStart(candidate.StartX, candidate.StartY))
        {
            LogCaptureSkipped(candidate, "non_client_drag", processName);
            return;
        }

        var focusHwnd = QueryFocusWindow(fgThread, root);
        var windowClass = TryQueryWindowClass(root);
        var windowTitle = TryQueryWindowTitle(root);
        var context = new SelectionCaptureContext(
            root.ToInt64(),
            focusHwnd.ToInt64(),
            pid,
            processName,
            candidate.EndX,
            candidate.EndY,
            candidate.HasTextSelectionCursor,
            windowClass,
            windowTitle,
            candidate.WaitForModifierRelease);

        var result = _textCapture.Capture(
            context,
            cfg.ClipboardFallbackEnabled,
            candidate.CorrelationId,
            cancellation);
        if (!result.Succeeded || string.IsNullOrWhiteSpace(result.Text))
        {
            LogCaptureSkipped(candidate, result.Reason, processName, result.NativeErrorCode);
            return;
        }

        var monitor = WindowsPlatformAdapter.QueryMonitorAtPoint(result.AnchorX, result.AnchorY)
            ?? WindowsPlatformAdapter.QueryCurrentCursorMonitor();

        var payload = new SelectionCapturedPayload(
            SessionId: Guid.NewGuid(),
            CorrelationId: candidate.CorrelationId,
            CapturedAtUnixMs: DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(),
            Text: result.Text!,
            CaptureSource: result.CaptureSource,
            AnchorX: result.AnchorX,
            AnchorY: result.AnchorY,
            AnchorSource: result.AnchorSource,
            CursorMonitor: monitor,
            SourceWindowHandle: context.TargetWindowHandle,
            SourceFocusWindowHandle: context.FocusWindowHandle,
            SourceProcessId: context.TargetProcessId,
            SourceProcessName: processName);

        _log.Write("info", "selection_dot.capture.published", candidate.CorrelationId, new Dictionary<string, object?>
        {
            ["capture_source"] = result.CaptureSource,
            ["anchor_source"] = result.AnchorSource,
            ["text_length"] = result.Text!.Length,
            ["is_double_click"] = candidate.IsDoubleClick
        });
        _onCaptured(payload);
    }

    private void LogCaptureSkipped(
        SelectionGestureCandidate candidate,
        string reason,
        string processName,
        int? nativeErrorCode = null)
    {
        _log.Write("info", "selection_dot.capture.skipped", candidate.CorrelationId, new Dictionary<string, object?>
        {
            ["reason"] = reason,
            ["process_name"] = processName,
            ["has_text_cursor"] = candidate.HasTextSelectionCursor,
            ["is_double_click"] = candidate.IsDoubleClick,
            ["native_error_code"] = nativeErrorCode
        });
    }

    internal static bool IsNonClientHitTestCode(int hitTest) =>
        hitTest is HtCaption or HtHScroll or HtVScroll or HtMinButton or HtMaxButton or HtClose
            || (hitTest >= HtLeft && hitTest <= HtBottomRight);

    private static bool IsNonClientDragStart(int x, int y)
    {
        var hwnd = WindowFromPoint(new PointStruct { X = x, Y = y });
        if (hwnd == IntPtr.Zero) return false;
        var lParam = new IntPtr((y << 16) | (x & 0xFFFF));
        if (SendMessageTimeoutW(hwnd, WmNcHitTest, IntPtr.Zero, lParam, 0x0002 /* SMTO_ABORTIFHUNG */, 40, out var hit) == IntPtr.Zero)
            return false;
        return IsNonClientHitTestCode(hit.ToInt32());
    }

    private static bool IsFullscreenActive()
    {
        try
        {
            var observation = QuickLaunchSummonGate.QueryWindowsFullscreenState();
            return QuickLaunchSummonGate.Classify(observation).Kind != FullscreenSuppressionKind.None;
        }
        catch
        {
            return false;
        }
    }

    private static IntPtr QueryFocusWindow(uint threadId, IntPtr fallbackRoot)
    {
        if (threadId == 0) return fallbackRoot;
        var info = new GuiThreadInfo { cbSize = Marshal.SizeOf<GuiThreadInfo>() };
        return GetGUIThreadInfo(threadId, ref info) && info.hwndFocus != IntPtr.Zero
            ? info.hwndFocus
            : fallbackRoot;
    }

    private static bool IsPointInsideWindow(long hwndValue, int x, int y)
    {
        if (hwndValue == 0) return false;
        var hwnd = new IntPtr(hwndValue);
        if (!GetWindowRect(hwnd, out var rect)) return false;
        return x >= rect.Left && x < rect.Right && y >= rect.Top && y < rect.Bottom;
    }

    private static PointerCursorClass QueryCurrentCursorClass()
    {
        var info = new CursorInfo { cbSize = Marshal.SizeOf<CursorInfo>() };
        if (!GetCursorInfo(ref info) || (info.flags & CursorShowing) == 0 || info.hCursor == IntPtr.Zero)
            return PointerCursorClass.ArrowOrHand;
        if (info.hCursor == SystemIBeamCursor)
            return PointerCursorClass.IBeam;
        if (info.hCursor == SystemArrowCursor || info.hCursor == SystemHandCursor)
            return PointerCursorClass.ArrowOrHand;
        if (ForbiddenDragCursors.Contains(info.hCursor))
            return PointerCursorClass.NonSelectableDrag;
        return PointerCursorClass.UnknownOrCustom;
    }

    private static string TryQueryWindowClass(IntPtr hwnd)
    {
        var buffer = new char[128];
        var len = GetClassNameW(hwnd, buffer, buffer.Length);
        return len > 0 ? new string(buffer, 0, len) : string.Empty;
    }

    private static string TryQueryWindowTitle(IntPtr hwnd)
    {
        var buffer = new char[256];
        var len = GetWindowTextW(hwnd, buffer, buffer.Length);
        return len > 0 ? new string(buffer, 0, len) : string.Empty;
    }

    private static string TryQueryProcessName(uint pid)
    {
        try
        {
            using var proc = Process.GetProcessById((int)pid);
            return SelectionDotContract.NormalizeProcessName(proc.ProcessName);
        }
        catch
        {
            return string.Empty;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct PointStruct { public int X, Y; }

    [StructLayout(LayoutKind.Sequential)]
    private struct RectStruct { public int Left, Top, Right, Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    private struct MsLlHookStruct
    {
        public PointStruct pt;
        public uint mouseData;
        public uint flags;
        public uint time;
        public UIntPtr dwExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct KbdLlHookStruct
    {
        public uint vkCode;
        public uint scanCode;
        public uint flags;
        public uint time;
        public UIntPtr dwExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativeMsg
    {
        public IntPtr hwnd;
        public uint message;
        public UIntPtr wParam;
        public IntPtr lParam;
        public uint time;
        public PointStruct pt;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct CursorInfo
    {
        public int cbSize;
        public uint flags;
        public IntPtr hCursor;
        public PointStruct ptScreenPos;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct GuiThreadInfo
    {
        public int cbSize;
        public uint flags;
        public IntPtr hwndActive;
        public IntPtr hwndFocus;
        public IntPtr hwndCapture;
        public IntPtr hwndMenuOwner;
        public IntPtr hwndMoveSize;
        public IntPtr hwndCaret;
        public RectStruct rcCaret;
    }

    [DllImport("kernel32.dll")]
    private static extern uint GetCurrentThreadId();
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr GetModuleHandleW(string? lpModuleName);
    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr SetWindowsHookExW(int idHook, LowLevelHookProc lpfn, IntPtr hMod, uint dwThreadId);
    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool UnhookWindowsHookEx(IntPtr hhk);
    [DllImport("user32.dll")]
    private static extern IntPtr CallNextHookEx(IntPtr hhk, int nCode, IntPtr wParam, IntPtr lParam);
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
    private static extern bool PostThreadMessageW(uint idThread, uint msg, UIntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")]
    private static extern uint GetDoubleClickTime();
    [DllImport("user32.dll")]
    private static extern int GetSystemMetrics(int nIndex);
    [DllImport("user32.dll")]
    private static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")]
    private static extern IntPtr GetAncestor(IntPtr hwnd, uint gaFlags);
    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
    [DllImport("user32.dll")]
    private static extern IntPtr WindowFromPoint(PointStruct point);
    [DllImport("user32.dll")]
    private static extern IntPtr SendMessageTimeoutW(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam, uint fuFlags, uint uTimeout, out IntPtr lpdwResult);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetWindowRect(IntPtr hWnd, out RectStruct lpRect);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetGUIThreadInfo(uint idThread, ref GuiThreadInfo lpgui);
    [DllImport("user32.dll")]
    private static extern IntPtr LoadCursorW(IntPtr hInstance, IntPtr lpCursorName);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetCursorInfo(ref CursorInfo pci);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetClassNameW(IntPtr hWnd, [Out] char[] lpClassName, int nMaxCount);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetWindowTextW(IntPtr hWnd, [Out] char[] lpString, int nMaxCount);
    [DllImport("user32.dll")]
    private static extern short GetAsyncKeyState(int vKey);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetCursorPos(out PointStruct lpPoint);
    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool RegisterHotKey(IntPtr hWnd, int id, uint fsModifiers, uint vk);
    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool UnregisterHotKey(IntPtr hWnd, int id);
}
