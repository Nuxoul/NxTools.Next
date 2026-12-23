using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading.Channels;
using NxTools.PlatformHost.Diagnostics;

namespace NxTools.PlatformHost.Windows.SelectionDot;

internal readonly record struct SelectionGestureCandidate(
    Guid CorrelationId,
    int StartX,
    int StartY,
    int EndX,
    int EndY,
    bool IsDoubleClick);

/// <summary>
/// Pure deterministic gesture/dismiss state machine exercised inside both unit
/// fixtures and the zero-blocking WH_MOUSE_LL / on-demand WH_KEYBOARD_LL hook.
/// </summary>
internal sealed class SelectionDotTriggerStateMachine
{
    private const long MaxDragDurationMs = 15_000;
    private const int DefaultDragThresholdPx = 8;

    private bool _pointerDown;
    private int _downX;
    private int _downY;
    private long _downTickMs;
    private long _lastClickTickMs;
    private int _lastClickX;
    private int _lastClickY;

    internal void Reset()
    {
        _pointerDown = false;
        _lastClickTickMs = 0;
    }

    internal (SelectionGestureCandidate? Candidate, string? DismissReason) OnLeftButtonDown(
        int x,
        int y,
        long tickMs,
        bool insideDotSurface,
        bool surfaceActive)
    {
        if (insideDotSurface)
        {
            _pointerDown = false;
            return (null, null);
        }
        _pointerDown = true;
        _downX = x;
        _downY = y;
        _downTickMs = tickMs;
        return (null, surfaceActive ? "outside_pointer" : null);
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
        int doubleClickRadiusPx = 6)
    {
        if (insideDotSurface || !_pointerDown)
        {
            _pointerDown = false;
            return null;
        }
        _pointerDown = false;

        var dx = x - _downX;
        var dy = y - _downY;
        var distanceSq = (long)dx * dx + (long)dy * dy;
        var threshold = Math.Max(4, dragThresholdPx);
        var duration = tickMs - _downTickMs;

        if (triggerOnDrag && distanceSq >= (long)threshold * threshold && duration is >= 0 and <= MaxDragDurationMs)
        {
            _lastClickTickMs = 0;
            return new SelectionGestureCandidate(Guid.NewGuid(), _downX, _downY, x, y, IsDoubleClick: false);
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
                return new SelectionGestureCandidate(Guid.NewGuid(), _downX, _downY, x, y, IsDoubleClick: true);
            }
        }
        else
        {
            _lastClickTickMs = 0;
        }

        return null;
    }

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
    private const int WmLButtonDown = 0x0201;
    private const int WmLButtonUp = 0x0202;
    private const int WmRButtonDown = 0x0204;
    private const int WmMButtonDown = 0x0207;
    private const int WmMouseWheel = 0x020A;
    private const int WmKeyDown = 0x0100;
    private const int WmSysKeyDown = 0x0104;
    private const uint WmQuit = 0x0012;
    private const uint WmAppSyncKeyboard = 0x8010;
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
    private const uint LlmhfInjected = 0x0000_0001;
    private const uint LlkhfInjected = 0x0000_0010;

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
    private Thread? _hookThread;
    private uint _hookThreadId;
    private IntPtr _mouseHook;
    private IntPtr _keyboardHook;
    private int _disposed;

    private delegate IntPtr LowLevelHookProc(int nCode, IntPtr wParam, IntPtr lParam);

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
            if (_hookThread is null)
            {
                StartHookThreadLocked();
            }
            else if (previous.SurfaceActive != request.SurfaceActive && _hookThreadId != 0)
            {
                _ = PostThreadMessageW(_hookThreadId, WmAppSyncKeyboard, UIntPtr.Zero, IntPtr.Zero);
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
        var started = new ManualResetEventSlim(false);
        var thread = new Thread(() => HookThreadMain(started))
        {
            IsBackground = true,
            Name = "NxTools.SelectionDot.Hook"
        };
        _hookThread = thread;
        thread.Start();
        started.Wait(TimeSpan.FromSeconds(2));
        started.Dispose();
    }

    private void StopHookThreadLocked()
    {
        var thread = _hookThread;
        var tid = _hookThreadId;
        _hookThread = null;
        _hookThreadId = 0;
        if (tid != 0)
        {
            _ = PostThreadMessageW(tid, WmQuit, UIntPtr.Zero, IntPtr.Zero);
        }
        if (thread is not null && thread.IsAlive)
        {
            thread.Join(TimeSpan.FromSeconds(2));
        }
    }

    private void HookThreadMain(ManualResetEventSlim started)
    {
        _hookThreadId = GetCurrentThreadId();
        var module = GetModuleHandleW(null);
        _mouseHook = SetWindowsHookExW(WhMouseLl, _mouseProc, module, 0);
        if (_mouseHook == IntPtr.Zero)
        {
            var err = Marshal.GetLastWin32Error();
            started.Set();
            _onHealth(false, "mouse_hook_install_failed", err);
            return;
        }
        SyncKeyboardHookOnThread(module);
        started.Set();
        _onHealth(true, null, null);

        try
        {
            while (GetMessageW(out var msg, IntPtr.Zero, 0, 0) > 0)
            {
                if (msg.message == WmAppSyncKeyboard)
                {
                    SyncKeyboardHookOnThread(module);
                    continue;
                }
                _ = TranslateMessage(ref msg);
                _ = DispatchMessageW(ref msg);
            }
        }
        finally
        {
            if (_keyboardHook != IntPtr.Zero)
            {
                _ = UnhookWindowsHookEx(_keyboardHook);
                _keyboardHook = IntPtr.Zero;
            }
            if (_mouseHook != IntPtr.Zero)
            {
                _ = UnhookWindowsHookEx(_mouseHook);
                _mouseHook = IntPtr.Zero;
            }
        }
    }

    private void SyncKeyboardHookOnThread(IntPtr module)
    {
        var wantKeyboard = _config.Enabled && _config.SurfaceActive;
        if (wantKeyboard && _keyboardHook == IntPtr.Zero)
        {
            _keyboardHook = SetWindowsHookExW(WhKeyboardLl, _keyboardProc, module, 0);
        }
        else if (!wantKeyboard && _keyboardHook != IntPtr.Zero)
        {
            _ = UnhookWindowsHookEx(_keyboardHook);
            _keyboardHook = IntPtr.Zero;
        }
    }

    private IntPtr MouseHookCallback(int nCode, IntPtr wParam, IntPtr lParam)
    {
        if (nCode >= 0 && lParam != IntPtr.Zero)
        {
            var cfg = _config;
            if (cfg.Enabled)
            {
                var info = Marshal.PtrToStructure<MsLlHookStruct>(lParam);
                if ((info.flags & LlmhfInjected) == 0)
                {
                    var msg = wParam.ToInt32();
                    var insideDot = IsPointInsideWindow(cfg.DotWindowHandle, info.pt.X, info.pt.Y);
                    var tick = Environment.TickCount64;
                    switch (msg)
                    {
                        case WmLButtonDown:
                        {
                            var (_, dismiss) = _stateMachine.OnLeftButtonDown(info.pt.X, info.pt.Y, tick, insideDot, cfg.SurfaceActive);
                            if (dismiss is not null) _onDismiss(dismiss);
                            break;
                        }
                        case WmLButtonUp:
                        {
                            var dblTime = (int)Math.Clamp(GetDoubleClickTime(), 150u, 1200u);
                            var candidate = _stateMachine.OnLeftButtonUp(
                                info.pt.X,
                                info.pt.Y,
                                tick,
                                insideDot,
                                cfg.TriggerOnDrag,
                                cfg.TriggerOnDoubleClick,
                                doubleClickTimeMs: dblTime);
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
        }
        return CallNextHookEx(_mouseHook, nCode, wParam, lParam);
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
                    if ((info.flags & LlkhfInjected) == 0)
                    {
                        _onDismiss("key_press");
                    }
                }
            }
        }
        return CallNextHookEx(_keyboardHook, nCode, wParam, lParam);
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
                    ProcessCandidate(candidate, cancellation);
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
        if (!string.IsNullOrEmpty(processName) && _excludedSet.Contains(processName))
            return;

        if (cfg.SuppressInFullscreen && IsFullscreenActive())
            return;

        // Reject drags that began on window chrome (caption, scrollbars, resize borders, caption buttons).
        if (!candidate.IsDoubleClick && IsNonClientDragStart(candidate.StartX, candidate.StartY))
            return;

        var focusHwnd = QueryFocusWindow(fgThread, root);
        var context = new SelectionCaptureContext(
            root.ToInt64(),
            focusHwnd.ToInt64(),
            pid,
            processName,
            candidate.EndX,
            candidate.EndY);

        var result = _textCapture.Capture(
            context,
            cfg.ClipboardFallbackEnabled,
            candidate.CorrelationId,
            cancellation);
        if (!result.Succeeded || string.IsNullOrWhiteSpace(result.Text))
            return;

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
    private static extern bool TranslateMessage(ref NativeMsg lpMsg);
    [DllImport("user32.dll")]
    private static extern IntPtr DispatchMessageW(ref NativeMsg lpMsg);
    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PostThreadMessageW(uint idThread, uint msg, UIntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")]
    private static extern uint GetDoubleClickTime();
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
}
