using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Threading.Channels;
using NxTools.PlatformHost.Diagnostics;

namespace NxTools.PlatformHost.Windows.MouseGestures;

/// <summary>
/// Owns one dedicated blocking WH_MOUSE_LL + WH_KEYBOARD_LL thread installed only while
/// mouse gestures are enabled and unpaused. Zero IPC wait occurs inside the hook callback.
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
    private const uint GaRoot = 2;
    private const uint ProcessQueryLimitedInformation = 0x1000;
    private static readonly TimeSpan ThreadWaitBudget = TimeSpan.FromSeconds(2);

    private readonly MouseGestureStateMachine _stateMachine;
    private readonly Action<MouseGestureEventPayload> _publish;
    private readonly IPlatformLog _log;
    private readonly object _lifecycle = new();
    private readonly LowLevelHookProc _mouseProc;
    private readonly LowLevelHookProc _keyboardProc;
    private readonly Channel<(MouseGestureTriggerButton Button, int X, int Y)> _replayQueue =
        Channel.CreateBounded<(MouseGestureTriggerButton, int, int)>(
            new BoundedChannelOptions(4)
            {
                FullMode = BoundedChannelFullMode.DropOldest,
                SingleReader = true,
                SingleWriter = false
            });
    private readonly Task _replayTask;
    private readonly Dictionary<uint, string> _processNameCache = new();

    private MouseGestureConfigureRequest _desiredConfig = MouseGestureConfigureRequest.Disabled;
    private Run? _run;
    private IntPtr _mouseHook;
    private IntPtr _keyboardHook;
    private int _disposed;

    private delegate IntPtr LowLevelHookProc(int nCode, IntPtr wParam, IntPtr lParam);

    private sealed class Run(Guid correlationId)
    {
        public readonly Guid CorrelationId = correlationId;
        public readonly TaskCompletionSource<bool> Started = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public Thread Thread = null!;
        public uint ThreadId;
        public int StopRequested;
    }

    public MouseGestureHookMonitor(
        uint desktopProcessId,
        Action<MouseGestureEventPayload> publish,
        IPlatformLog log)
    {
        _stateMachine = new MouseGestureStateMachine(desktopProcessId);
        _publish = publish;
        _log = log;
        _mouseProc = MouseHookCallback;
        _keyboardProc = KeyboardHookCallback;
        _replayTask = Task.Run(RunReplayLoopAsync);
    }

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
            previous.Thread.Join(ThreadWaitBudget);
            _run = null;
        }

        var run = new Run(correlationId);
        run.Thread = new Thread(() => RunHookLoop(run))
        {
            IsBackground = true,
            Name = "NxTools.MouseGestureHook"
        };
        _run = run;
        run.Thread.Start();

        if (run.Started.Task.Wait(ThreadWaitBudget) && run.Started.Task.Result)
        {
            return new WindowsCommandResult(true);
        }

        Volatile.Write(ref run.StopRequested, 1);
        var tid = Volatile.Read(ref run.ThreadId);
        if (tid != 0) _ = PostThreadMessageW(tid, WmQuit, IntPtr.Zero, IntPtr.Zero);
        return new WindowsCommandResult(false, "Failed to install mouse gesture hook.", NativeErrorCode: 1460);
    }

    private void StopRunLocked()
    {
        var run = _run;
        if (run is null) return;
        Volatile.Write(ref run.StopRequested, 1);
        var tid = Volatile.Read(ref run.ThreadId);
        if (tid != 0)
        {
            _ = PostThreadMessageW(tid, WmQuit, IntPtr.Zero, IntPtr.Zero);
        }
        if (run.Thread.IsAlive)
        {
            run.Thread.Join(ThreadWaitBudget);
        }
        _run = null;
    }

    private void RunHookLoop(Run run)
    {
        var mouseInstalled = false;
        var keyboardInstalled = false;
        var nativeError = 0;
        try
        {
            _ = PeekMessageW(out _, IntPtr.Zero, 0, 0, 0);
            Volatile.Write(ref run.ThreadId, GetCurrentThreadId());
            if (Volatile.Read(ref run.StopRequested) != 0) return;

            var module = GetModuleHandleW(null);
            _mouseHook = SetWindowsHookExW(WhMouseLl, _mouseProc, module, 0);
            if (_mouseHook == IntPtr.Zero)
            {
                nativeError = Marshal.GetLastPInvokeError();
                throw new Win32Exception(nativeError);
            }
            mouseInstalled = true;

            _keyboardHook = SetWindowsHookExW(WhKeyboardLl, _keyboardProc, module, 0);
            if (_keyboardHook == IntPtr.Zero)
            {
                nativeError = Marshal.GetLastPInvokeError();
                throw new Win32Exception(nativeError);
            }
            keyboardInstalled = true;

            _stateMachine.Configure(Volatile.Read(ref _desiredConfig));
            _log.Write("info", "mouse_gestures.hook.installed", run.CorrelationId);
            run.Started.TrySetResult(true);

            while (GetMessageW(out var msg, IntPtr.Zero, 0, 0) > 0)
            {
                if (msg.Message == WmAppConfigure)
                {
                    var cancelled = _stateMachine.Configure(Volatile.Read(ref _desiredConfig));
                    if (cancelled is not null) _publish(cancelled);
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
            if (keyboardInstalled && _keyboardHook != IntPtr.Zero)
            {
                _ = UnhookWindowsHookEx(_keyboardHook);
                _keyboardHook = IntPtr.Zero;
            }
            if (mouseInstalled && _mouseHook != IntPtr.Zero)
            {
                _ = UnhookWindowsHookEx(_mouseHook);
                _mouseHook = IntPtr.Zero;
            }
            var cancelled = _stateMachine.Cancel("hook_stopped", triggerButtonStillHeld: false);
            if (cancelled is not null) _publish(cancelled);
            _processNameCache.Clear();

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
            var decision = HandleMouseMessage(msg, hookStruct);

            if (decision.Event is not null)
            {
                _publish(decision.Event);
            }
            if (decision.ReplayTriggerClick)
            {
                _replayQueue.Writer.TryWrite((decision.ReplayButton, decision.ReplayX, decision.ReplayY));
            }
            if (decision.Swallow)
            {
                return (IntPtr)1;
            }
        }
        return CallNextHookEx(_mouseHook, nCode, wParam, lParam);
    }

    private MouseGestureHookDecision HandleMouseMessage(int msg, MsLlHookStruct hookStruct)
    {
        switch (msg)
        {
            case WmMouseMove:
                return _stateMachine.OnMouseMove(hookStruct.Pt.X, hookStruct.Pt.Y);
            case WmLButtonDown:
                return _stateMachine.OnCancelKeyOrButton("left_button");
            case WmRButtonDown:
                return _stateMachine.OnButtonDown(
                    MouseGestureTriggerButton.Right,
                    hookStruct.Pt.X,
                    hookStruct.Pt.Y,
                    hookStruct.DwExtraInfo,
                    () => ResolvePointerTarget(hookStruct.Pt.X, hookStruct.Pt.Y),
                    hasModifierHeld: IsAnyModifierKeyHeld());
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
                    () => ResolvePointerTarget(hookStruct.Pt.X, hookStruct.Pt.Y),
                    hasModifierHeld: IsAnyModifierKeyHeld());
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
                        () => ResolvePointerTarget(hookStruct.Pt.X, hookStruct.Pt.Y),
                        hasModifierHeld: IsAnyModifierKeyHeld());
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
        if (nCode >= 0 && lParam != IntPtr.Zero && (_stateMachine.IsActive || _stateMachine.IsPending))
        {
            var msg = (int)wParam;
            if (msg is WmKeyDown or WmSysKeyDown)
            {
                var vkCode = Marshal.ReadInt32(lParam);
                if (vkCode == VkEscape)
                {
                    var decision = _stateMachine.OnCancelKeyOrButton("escape");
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
        return CallNextHookEx(_keyboardHook, nCode, wParam, lParam);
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
        var processName = pid != 0 ? ResolveNormalizedProcessName(pid) : string.Empty;
        var cursorMonitor = WindowsPlatformAdapter.QueryCurrentCursorMonitor();
        var dpi = cursorMonitor?.Dpi ?? 96u;
        var isFullscreen = false;
        if (Volatile.Read(ref _desiredConfig).SuppressInFullscreen)
        {
            try
            {
                var observation = QuickLaunchSummonGate.QueryWindowsFullscreenState();
                var classification = QuickLaunchSummonGate.Classify(observation);
                isFullscreen = classification.Kind != FullscreenSuppressionKind.None;
            }
            catch
            {
                isFullscreen = false;
            }
        }
        return new MouseGesturePointerTarget(
            WindowHandle: root.ToInt64(),
            FocusWindowHandle: hit.ToInt64(),
            ProcessId: pid,
            ProcessName: processName,
            MonitorDpi: dpi,
            Monitor: cursorMonitor,
            IsFullscreen: isFullscreen);
    }

    private string ResolveNormalizedProcessName(uint pid)
    {
        if (_processNameCache.TryGetValue(pid, out var cached))
        {
            return cached;
        }
        var name = QueryProcessName(pid);
        if (_processNameCache.Count >= 128)
        {
            _processNameCache.Clear();
        }
        if (!string.IsNullOrEmpty(name))
        {
            _processNameCache[pid] = name;
        }
        return name;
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
            SendSyntheticButtonClick(item.Button);
        }
    }

    private static void SendSyntheticButtonClick(MouseGestureTriggerButton button)
    {
        var (downFlag, upFlag, mouseData) = button switch
        {
            MouseGestureTriggerButton.Right => (0x0008u, 0x0010u, 0u),
            MouseGestureTriggerButton.Middle => (0x0020u, 0x0040u, 0u),
            MouseGestureTriggerButton.X1 => (0x0080u, 0x0100u, 1u),
            MouseGestureTriggerButton.X2 => (0x0080u, 0x0100u, 2u),
            _ => (0x0008u, 0x0010u, 0u)
        };
        var inputs = new NativeInput[2];
        inputs[0] = new NativeInput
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
        };
        inputs[1] = new NativeInput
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
        };
        _ = SendInput((uint)inputs.Length, inputs, Marshal.SizeOf<NativeInput>());
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativePoint { public int X; public int Y; }

    [StructLayout(LayoutKind.Sequential)]
    private struct MsLlHookStruct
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
    private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);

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
}
