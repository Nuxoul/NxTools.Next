using System.Runtime.InteropServices;
using NxTools.PlatformHost.Diagnostics;

namespace NxTools.PlatformHost.Windows;

/// <summary>
/// Owns one WH_MOUSE_LL hook for as long as a Quick Paste session is open. The overlay sits beside
/// the pointer, so wheel input would otherwise go to the window under it.
/// </summary>
internal sealed class ClipboardQuickPasteWheelMonitor : IDisposable
{
    private const int WhMouseLl = 14;
    private const int WmMouseWheel = 0x020A;
    private const uint WmQuit = 0x0012;

    private readonly Func<int, bool> _onWheel;
    private readonly IPlatformLog _log;
    private readonly HookProcedure _procedure;
    private readonly object _lifecycle = new();
    private Run? _run;
    private bool _disposed;

    private delegate IntPtr HookProcedure(int code, IntPtr message, IntPtr data);

    private sealed class Run
    {
        internal uint ThreadId;
        internal bool StopRequested;
    }

    /// <param name="onWheel">Receives the wheel delta on the hook thread; true swallows the event.</param>
    /// <param name="log">Receives installation failures.</param>
    public ClipboardQuickPasteWheelMonitor(Func<int, bool> onWheel, IPlatformLog log)
    {
        _onWheel = onWheel;
        _log = log;
        _procedure = HookCallback;
    }

    public void Start()
    {
        lock (_lifecycle)
        {
            if (_disposed || _run is not null)
            {
                return;
            }
            var run = new Run();
            _run = run;
            new Thread(() => RunHook(run)) { IsBackground = true, Name = "NxTools.QuickPasteWheel" }.Start();
        }
    }

    public void Stop()
    {
        lock (_lifecycle)
        {
            if (_run is not { } run)
            {
                return;
            }
            _run = null;
            run.StopRequested = true;
            if (run.ThreadId != 0)
            {
                _ = PostThreadMessageW(run.ThreadId, WmQuit, UIntPtr.Zero, IntPtr.Zero);
            }
        }
    }

    public void Dispose()
    {
        lock (_lifecycle)
        {
            _disposed = true;
        }
        Stop();
    }

    private void RunHook(Run run)
    {
        var hook = IntPtr.Zero;
        try
        {
            // The queue must exist before the thread id is published, or a posted WM_QUIT is lost.
            _ = PeekMessageW(out _, IntPtr.Zero, 0, 0, 0);
            lock (_lifecycle)
            {
                if (run.StopRequested)
                {
                    return;
                }
                run.ThreadId = GetCurrentThreadId();
            }
            hook = SetWindowsHookExW(WhMouseLl, _procedure, GetModuleHandleW(null), 0);
            if (hook == IntPtr.Zero)
            {
                _log.Write("warning", "clipboard.quick_paste.wheel_hook_failed", null,
                    new Dictionary<string, object?> { ["native_error_code"] = Marshal.GetLastWin32Error() });
                return;
            }
            while (GetMessageW(out _, IntPtr.Zero, 0, 0) > 0)
            {
            }
        }
        finally
        {
            if (hook != IntPtr.Zero)
            {
                _ = UnhookWindowsHookEx(hook);
            }
            lock (_lifecycle)
            {
                if (ReferenceEquals(_run, run))
                {
                    _run = null;
                }
            }
        }
    }

    private IntPtr HookCallback(int code, IntPtr message, IntPtr data)
    {
        if (code >= 0 && message.ToInt32() == WmMouseWheel)
        {
            var info = Marshal.PtrToStructure<MouseHookData>(data);
            if (_onWheel(unchecked((short)(info.MouseData >> 16))))
            {
                return new IntPtr(1);
            }
        }
        return CallNextHookEx(IntPtr.Zero, code, message, data);
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MouseHookData
    {
        internal int X;
        internal int Y;
        internal uint MouseData;
        internal uint Flags;
        internal uint Time;
        internal UIntPtr ExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativeMessage
    {
        internal IntPtr Window;
        internal uint Message;
        internal UIntPtr WParam;
        internal IntPtr LParam;
        internal uint Time;
        internal int X;
        internal int Y;
    }

    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern IntPtr SetWindowsHookExW(int hookType, HookProcedure procedure, IntPtr module, uint threadId);

    [DllImport("user32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool UnhookWindowsHookEx(IntPtr hook);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern IntPtr CallNextHookEx(IntPtr hook, int code, IntPtr message, IntPtr data);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern int GetMessageW(out NativeMessage message, IntPtr window, uint minimum, uint maximum);

    [DllImport("user32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PeekMessageW(
        out NativeMessage message, IntPtr window, uint minimum, uint maximum, uint remove);

    [DllImport("user32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PostThreadMessageW(uint threadId, uint message, UIntPtr wParam, IntPtr lParam);

    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern uint GetCurrentThreadId();

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern IntPtr GetModuleHandleW(string? moduleName);
}
