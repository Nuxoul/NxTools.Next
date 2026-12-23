using System.Collections.Specialized;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Windows.Forms;
using NxTools.PlatformHost.Diagnostics;

namespace NxTools.PlatformHost.Windows.SelectionDot;

internal enum UiaProbeStatus
{
    Success,
    Empty,
    Password,
    Unsupported,
    TimedOut
}

internal readonly record struct UiaProbeOutcome(
    UiaProbeStatus Status,
    string? Text = null,
    NativeUiaRect? LastRect = null,
    int? NativeErrorCode = null);

internal readonly record struct SelectionCaptureContext(
    long TargetWindowHandle,
    long FocusWindowHandle,
    uint TargetProcessId,
    string ProcessName,
    int ReleaseX,
    int ReleaseY);

internal readonly record struct SelectionCaptureResult(
    bool Succeeded,
    string? Text,
    string CaptureSource,
    int AnchorX,
    int AnchorY,
    string AnchorSource,
    string Reason,
    int? NativeErrorCode = null);

internal readonly record struct ClipboardSnapshot(
    bool Captured,
    string? Text,
    string[]? FileDropList,
    byte[]? DibBytes);

internal interface ISelectionClipboardFallback
{
    bool HasModifiersHeld();
    long GetForegroundWindowHandle();
    uint GetClipboardSequenceNumber();
    IDisposable BeginCaptureSuppression(Func<uint> getPostSequence);
    ClipboardSnapshot SnapshotClipboard();
    bool SendSyntheticCtrlC();
    string? ReadClipboardUnicodeText();
    void RestoreClipboard(ClipboardSnapshot snapshot);
    void Sleep(int milliseconds);
}

internal sealed class SelectionDotTextCapture
{
    internal const int MaximumTextChars = 32 * 1024; // <= 64 KiB UTF-8/UTF-16 safe bound
    internal const int MaximumSnapshotBytes = 8 * 1024 * 1024;
    private static readonly TimeSpan UiaBudget = TimeSpan.FromMilliseconds(400);
    private const int ClipboardPollStepMs = 10;
    private const int ClipboardPollMaxMs = 150;

    private static readonly HashSet<string> HardExcludedTerminalProcesses = new(StringComparer.OrdinalIgnoreCase)
    {
        "windowsterminal",
        "wt",
        "cmd",
        "powershell",
        "pwsh",
        "conhost",
        "mintty",
        "alacritty",
        "wezterm-gui",
        "kitty",
        "tabby",
        "hyper",
        "putty",
        "xshell",
        "securecrt",
        "bash",
        "wsl"
    };

    private readonly Func<SelectionCaptureContext, CancellationToken, UiaProbeOutcome> _uiaProbe;
    private readonly Func<long, (int X, int Y)?> _queryCaretBottomRight;
    private readonly ISelectionClipboardFallback _clipboardFallback;
    private readonly IPlatformLog _log;
    private int _uiaOccupied;

    public SelectionDotTextCapture(WindowsPlatformAdapter adapter, IPlatformLog log)
        : this(
            null,
            QueryNativeCaretBottomRight,
            new Win32SelectionClipboardFallback(adapter),
            log)
    {
    }

    internal SelectionDotTextCapture(
        Func<SelectionCaptureContext, CancellationToken, UiaProbeOutcome>? uiaProbe,
        Func<long, (int X, int Y)?> queryCaretBottomRight,
        ISelectionClipboardFallback clipboardFallback,
        IPlatformLog log)
    {
        _uiaProbe = uiaProbe ?? ProbeNativeUia;
        _queryCaretBottomRight = queryCaretBottomRight;
        _clipboardFallback = clipboardFallback;
        _log = log;
    }

    internal static bool IsTerminalProcess(string? processName)
    {
        if (string.IsNullOrWhiteSpace(processName)) return false;
        var normalized = SelectionDotContract.NormalizeProcessName(processName);
        return HardExcludedTerminalProcesses.Contains(normalized);
    }

    internal SelectionCaptureResult Capture(
        SelectionCaptureContext context,
        bool allowClipboardFallback,
        Guid correlationId,
        CancellationToken cancellation)
    {
        if (cancellation.IsCancellationRequested)
            return Failed("cancelled", context);

        var started = Stopwatch.GetTimestamp();
        var uia = _uiaProbe(context, cancellation);
        switch (uia.Status)
        {
            case UiaProbeStatus.Success when !string.IsNullOrWhiteSpace(uia.Text):
            {
                var (ax, ay, anchorSource) = ResolveAnchor(context, uia.LastRect);
                return new SelectionCaptureResult(
                    true,
                    TrimToBudget(uia.Text!),
                    "uia",
                    ax,
                    ay,
                    anchorSource,
                    "uia_ok");
            }
            case UiaProbeStatus.Success:
            case UiaProbeStatus.Empty:
                return Failed("selection_empty", context, uia.NativeErrorCode);
            case UiaProbeStatus.Password:
                return Failed("password_control", context);
            case UiaProbeStatus.Unsupported:
            case UiaProbeStatus.TimedOut:
                if (!allowClipboardFallback)
                    return Failed(uia.Status == UiaProbeStatus.TimedOut ? "uia_timed_out" : "uia_unsupported", context, uia.NativeErrorCode);
                if (IsTerminalProcess(context.ProcessName))
                {
                    _log.Write("info", "selection_dot.capture.terminal_fallback_skipped", correlationId, new Dictionary<string, object?>
                    {
                        ["process_name"] = SelectionDotContract.NormalizeProcessName(context.ProcessName),
                        ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds
                    });
                    return Failed("terminal_excluded", context);
                }
                return CaptureViaClipboardFallback(context, correlationId, cancellation, started);
            default:
                return Failed("capture_failed", context);
        }
    }

    private SelectionCaptureResult CaptureViaClipboardFallback(
        SelectionCaptureContext context,
        Guid correlationId,
        CancellationToken cancellation,
        long started)
    {
        if (cancellation.IsCancellationRequested)
            return Failed("cancelled", context);
        if (_clipboardFallback.HasModifiersHeld())
            return Failed("modifiers_held", context);
        if (_clipboardFallback.GetForegroundWindowHandle() != context.TargetWindowHandle)
            return Failed("foreground_changed", context);

        string? capturedText = null;
        var changed = false;
        var sequenceBefore = _clipboardFallback.GetClipboardSequenceNumber();
        var snapshot = default(ClipboardSnapshot);

        using (_clipboardFallback.BeginCaptureSuppression(_clipboardFallback.GetClipboardSequenceNumber))
        {
            try
            {
                snapshot = _clipboardFallback.SnapshotClipboard();
                sequenceBefore = _clipboardFallback.GetClipboardSequenceNumber();
                if (!_clipboardFallback.SendSyntheticCtrlC())
                    return Failed("send_copy_failed", context);

                var waited = 0;
                while (waited < ClipboardPollMaxMs && !cancellation.IsCancellationRequested)
                {
                    _clipboardFallback.Sleep(ClipboardPollStepMs);
                    waited += ClipboardPollStepMs;
                    var nowSeq = _clipboardFallback.GetClipboardSequenceNumber();
                    if (nowSeq != sequenceBefore)
                    {
                        changed = true;
                        break;
                    }
                }

                if (changed && !cancellation.IsCancellationRequested)
                {
                    capturedText = _clipboardFallback.ReadClipboardUnicodeText();
                }
            }
            finally
            {
                if (changed && snapshot.Captured)
                {
                    try
                    {
                        _clipboardFallback.RestoreClipboard(snapshot);
                    }
                    catch (Exception ex)
                    {
                        _log.Write("warning", "selection_dot.capture.restore_failed", correlationId, new Dictionary<string, object?>
                        {
                            ["hresult"] = $"0x{ex.HResult:X8}"
                        });
                    }
                }
            }
        }

        if (string.IsNullOrWhiteSpace(capturedText))
        {
            return Failed(changed ? "clipboard_empty" : "clipboard_unchanged", context);
        }

        var (ax, ay, anchorSource) = ResolveAnchor(context, null);
        _log.Write("info", "selection_dot.capture.clipboard_fallback_ok", correlationId, new Dictionary<string, object?>
        {
            ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds,
            ["anchor_source"] = anchorSource
        });
        return new SelectionCaptureResult(
            true,
            TrimToBudget(capturedText),
            "clipboard_fallback",
            ax,
            ay,
            anchorSource,
            "clipboard_fallback_ok");
    }

    internal (int X, int Y, string Source) ResolveAnchor(SelectionCaptureContext context, NativeUiaRect? uiaRect)
    {
        if (uiaRect is { IsValid: true } rect)
        {
            var right = (int)Math.Round(rect.Left + rect.Width);
            var bottom = (int)Math.Round(rect.Top + rect.Height);
            return (right, bottom, "uia_selection_rect");
        }
        if (_queryCaretBottomRight(context.TargetWindowHandle) is { } caret)
        {
            return (caret.X, caret.Y, "caret_rect");
        }
        return (context.ReleaseX, context.ReleaseY, "cursor_release");
    }

    private UiaProbeOutcome ProbeNativeUia(SelectionCaptureContext context, CancellationToken cancellation)
    {
        if (Interlocked.CompareExchange(ref _uiaOccupied, 1, 0) != 0)
            return new UiaProbeOutcome(UiaProbeStatus.TimedOut);

        var started = Stopwatch.GetTimestamp();
        var result = new UiaProbeOutcome(UiaProbeStatus.Unsupported);
        var done = new ManualResetEventSlim(false);
        try
        {
            var worker = new Thread(() =>
            {
                try
                {
                    void Checkpoint()
                    {
                        cancellation.ThrowIfCancellationRequested();
                        if (Stopwatch.GetElapsedTime(started) >= UiaBudget)
                            throw new TimeoutException();
                    }

                    using var automation = new NativeUiAutomation();
                    Checkpoint();
                    automation.SetTimeouts(300, disableAutoSetFocus: true);
                    Checkpoint();

                    // Priority 1: Focused UIA element (works across Chromium/Electron/WPF/WinUI).
                    using (var focused = automation.FocusedElement())
                    {
                        if (focused is not null && TryReadFromElement(focused, context.TargetProcessId, Checkpoint, out var outcome))
                        {
                            result = outcome;
                            return;
                        }
                    }

                    // Priority 2: Native focus HWND (classic Win32 Edit/RichEdit).
                    if (context.FocusWindowHandle != 0)
                    {
                        try
                        {
                            using var byHandle = automation.ElementFromHandle(context.FocusWindowHandle);
                            if (TryReadFromElement(byHandle, context.TargetProcessId, Checkpoint, out var outcome))
                            {
                                result = outcome;
                                return;
                            }
                        }
                        catch { /* fall through to point probe */ }
                    }

                    // Priority 3: Element at pointer release coordinate.
                    Checkpoint();
                    using (var byPoint = automation.ElementFromPoint(context.ReleaseX, context.ReleaseY))
                    {
                        if (byPoint is not null && TryReadFromElement(byPoint, context.TargetProcessId, Checkpoint, out var outcome))
                        {
                            result = outcome;
                            return;
                        }
                    }

                    result = new UiaProbeOutcome(UiaProbeStatus.Unsupported);
                }
                catch (TimeoutException)
                {
                    result = new UiaProbeOutcome(UiaProbeStatus.TimedOut);
                }
                catch (OperationCanceledException)
                {
                    result = new UiaProbeOutcome(UiaProbeStatus.TimedOut);
                }
                catch (Exception ex) when (ex.HResult == NativeUiaCom.TimedOut)
                {
                    result = new UiaProbeOutcome(UiaProbeStatus.TimedOut, NativeErrorCode: ex.HResult);
                }
                catch (Exception ex)
                {
                    result = new UiaProbeOutcome(UiaProbeStatus.Unsupported, NativeErrorCode: ex.HResult);
                }
                finally
                {
                    Volatile.Write(ref _uiaOccupied, 0);
                    done.Set();
                }
            })
            {
                IsBackground = true,
                Name = "NxTools.SelectionDot.UIA"
            };
            worker.SetApartmentState(ApartmentState.MTA);
            worker.Start();

            if (!done.Wait(UiaBudget + TimeSpan.FromMilliseconds(50), cancellation))
            {
                return new UiaProbeOutcome(UiaProbeStatus.TimedOut);
            }
            return result;
        }
        catch (OperationCanceledException)
        {
            return new UiaProbeOutcome(UiaProbeStatus.TimedOut);
        }
        finally
        {
            done.Dispose();
        }
    }

    private static bool TryReadFromElement(
        NativeUiaElement element,
        uint expectedPid,
        Action checkpoint,
        out UiaProbeOutcome outcome)
    {
        outcome = default;
        checkpoint();
        if (unchecked((uint)element.ProcessId) != expectedPid)
            return false;
        checkpoint();
        if (element.IsPassword)
        {
            outcome = new UiaProbeOutcome(UiaProbeStatus.Password);
            return true;
        }
        checkpoint();
        using var pattern = element.TextPattern();
        if (pattern is null) return false;
        checkpoint();
        var selection = pattern.ReadSelectionWithBounds(MaximumTextChars, checkpoint, includeBounds: true);
        if (selection is null) return false;
        if (string.IsNullOrEmpty(selection.Value.Text))
        {
            outcome = new UiaProbeOutcome(UiaProbeStatus.Empty);
            return true;
        }
        outcome = new UiaProbeOutcome(UiaProbeStatus.Success, selection.Value.Text, selection.Value.LastRect);
        return true;
    }

    private static string TrimToBudget(string text)
    {
        var clean = text.Replace("\0", string.Empty);
        if (clean.Length > MaximumTextChars)
            clean = clean[..MaximumTextChars];
        return clean;
    }

    private static SelectionCaptureResult Failed(string reason, SelectionCaptureContext context, int? nativeCode = null) =>
        new(false, null, "uia", context.ReleaseX, context.ReleaseY, "cursor_release", reason, nativeCode);

    private static (int X, int Y)? QueryNativeCaretBottomRight(long targetWindowHandle)
    {
        if (targetWindowHandle == 0) return null;
        var threadId = GetWindowThreadProcessId(new IntPtr(targetWindowHandle), out _);
        if (threadId == 0) return null;
        var info = new GuiThreadInfo { cbSize = Marshal.SizeOf<GuiThreadInfo>() };
        if (!GetGUIThreadInfo(threadId, ref info) || info.hwndCaret == IntPtr.Zero)
            return null;
        if (info.rcCaret.Right <= info.rcCaret.Left && info.rcCaret.Bottom <= info.rcCaret.Top)
            return null;
        var pt = new PointStruct { X = info.rcCaret.Right, Y = info.rcCaret.Bottom };
        if (!ClientToScreen(info.hwndCaret, ref pt))
            return null;
        return (pt.X, pt.Y);
    }

    private sealed class Win32SelectionClipboardFallback(WindowsPlatformAdapter adapter) : ISelectionClipboardFallback
    {
        private const ushort VkControl = 0x11;
        private const ushort VkMenu = 0x12;
        private const ushort VkShift = 0x10;
        private const ushort VkLWin = 0x5B;
        private const ushort VkRWin = 0x5C;
        private const ushort VkC = 0x43;
        private const uint InputKeyboard = 1;
        private const uint KeyeventfKeyup = 0x0002;
        private const uint CfDib = 8;

        public bool HasModifiersHeld() =>
            IsKeyDown(VkControl) || IsKeyDown(VkMenu) || IsKeyDown(VkShift) || IsKeyDown(VkLWin) || IsKeyDown(VkRWin);

        public long GetForegroundWindowHandle() => GetForegroundWindow().ToInt64();

        public uint GetClipboardSequenceNumber() => NativeGetClipboardSequenceNumber();

        public IDisposable BeginCaptureSuppression(Func<uint> getPostSequence) =>
            adapter.SuppressClipboardCaptureForInternalProbe(getPostSequence);

        public ClipboardSnapshot SnapshotClipboard() => RunOnSta(() =>
        {
            try
            {
                if (Clipboard.ContainsText(TextDataFormat.UnicodeText))
                {
                    var text = Clipboard.GetText(TextDataFormat.UnicodeText);
                    if (text.Length * 2 <= MaximumSnapshotBytes)
                        return new ClipboardSnapshot(true, text, null, null);
                }
                if (Clipboard.ContainsFileDropList())
                {
                    var list = Clipboard.GetFileDropList();
                    var items = new string[list.Count];
                    list.CopyTo(items, 0);
                    return new ClipboardSnapshot(true, null, items, null);
                }
                var dib = TryReadDibBytes();
                if (dib is not null)
                    return new ClipboardSnapshot(true, null, null, dib);
                return new ClipboardSnapshot(false, null, null, null);
            }
            catch
            {
                return new ClipboardSnapshot(false, null, null, null);
            }
        });

        public bool SendSyntheticCtrlC()
        {
            var extra = new UIntPtr(0x4E58_5344); // 'NXSD' marker
            var inputs = new InputStruct[]
            {
                KeyboardInput(VkControl, 0, extra),
                KeyboardInput(VkC, 0, extra),
                KeyboardInput(VkC, KeyeventfKeyup, extra),
                KeyboardInput(VkControl, KeyeventfKeyup, extra)
            };
            return SendInput((uint)inputs.Length, inputs, Marshal.SizeOf<InputStruct>()) == inputs.Length;
        }

        public string? ReadClipboardUnicodeText() => RunOnSta(() =>
        {
            try
            {
                return Clipboard.ContainsText(TextDataFormat.UnicodeText)
                    ? Clipboard.GetText(TextDataFormat.UnicodeText)
                    : null;
            }
            catch
            {
                return null;
            }
        });

        public void RestoreClipboard(ClipboardSnapshot snapshot) => RunOnSta(() =>
        {
            if (snapshot.Text is not null)
            {
                Clipboard.SetText(snapshot.Text, TextDataFormat.UnicodeText);
            }
            else if (snapshot.FileDropList is { Length: > 0 } files)
            {
                var collection = new StringCollection();
                collection.AddRange(files);
                Clipboard.SetFileDropList(collection);
            }
            else if (snapshot.DibBytes is { Length: > 0 } dib)
            {
                TryWriteDibBytes(dib);
            }
            return true;
        });

        public void Sleep(int milliseconds) => Thread.Sleep(milliseconds);

        private static T RunOnSta<T>(Func<T> action)
        {
            if (Thread.CurrentThread.GetApartmentState() == ApartmentState.STA)
                return action();
            T result = default!;
            Exception? captured = null;
            var t = new Thread(() =>
            {
                try { result = action(); }
                catch (Exception ex) { captured = ex; }
            }) { IsBackground = true, Name = "NxTools.SelectionDot.ClipSTA" };
            t.SetApartmentState(ApartmentState.STA);
            t.Start();
            t.Join(TimeSpan.FromMilliseconds(500));
            if (captured is not null) throw captured;
            return result;
        }

        private static byte[]? TryReadDibBytes()
        {
            if (!OpenClipboard(IntPtr.Zero)) return null;
            try
            {
                var handle = GetClipboardData(CfDib);
                if (handle == IntPtr.Zero) return null;
                var size = GlobalSize(handle).ToUInt64();
                if (size == 0 || size > (ulong)MaximumSnapshotBytes) return null;
                var ptr = GlobalLock(handle);
                if (ptr == IntPtr.Zero) return null;
                try
                {
                    var bytes = new byte[(int)size];
                    Marshal.Copy(ptr, bytes, 0, bytes.Length);
                    return bytes;
                }
                finally { _ = GlobalUnlock(handle); }
            }
            finally { _ = CloseClipboard(); }
        }

        private static void TryWriteDibBytes(byte[] bytes)
        {
            if (!OpenClipboard(IntPtr.Zero)) return;
            try
            {
                if (!EmptyClipboard()) return;
                var hGlobal = GlobalAlloc(0x0002 /* GMEM_MOVEABLE */, (UIntPtr)bytes.Length);
                if (hGlobal == IntPtr.Zero) return;
                var ptr = GlobalLock(hGlobal);
                if (ptr == IntPtr.Zero)
                {
                    _ = GlobalFree(hGlobal);
                    return;
                }
                try { Marshal.Copy(bytes, 0, ptr, bytes.Length); }
                finally { _ = GlobalUnlock(hGlobal); }
                if (SetClipboardData(CfDib, hGlobal) == IntPtr.Zero)
                    _ = GlobalFree(hGlobal);
            }
            finally { _ = CloseClipboard(); }
        }

        private static bool IsKeyDown(ushort vk) => (GetAsyncKeyState(vk) & 0x8000) != 0;

        private static InputStruct KeyboardInput(ushort vk, uint flags, UIntPtr extra) => new()
        {
            Type = InputKeyboard,
            Union = new InputUnion
            {
                Keyboard = new KeyboardInputStruct
                {
                    Vk = vk,
                    Flags = flags,
                    ExtraInfo = extra
                }
            }
        };

        [DllImport("user32.dll")]
        private static extern short GetAsyncKeyState(int vKey);
        [DllImport("user32.dll")]
        private static extern IntPtr GetForegroundWindow();
        [DllImport("user32.dll", EntryPoint = "GetClipboardSequenceNumber")]
        private static extern uint NativeGetClipboardSequenceNumber();
        [DllImport("user32.dll", SetLastError = true)]
        private static extern uint SendInput(uint nInputs, InputStruct[] pInputs, int cbSize);
        [DllImport("user32.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool OpenClipboard(IntPtr hWndNewOwner);
        [DllImport("user32.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool CloseClipboard();
        [DllImport("user32.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool EmptyClipboard();
        [DllImport("user32.dll")]
        private static extern IntPtr GetClipboardData(uint uFormat);
        [DllImport("user32.dll")]
        private static extern IntPtr SetClipboardData(uint uFormat, IntPtr hMem);
        [DllImport("kernel32.dll")]
        private static extern IntPtr GlobalAlloc(uint uFlags, UIntPtr dwBytes);
        [DllImport("kernel32.dll")]
        private static extern IntPtr GlobalFree(IntPtr hMem);
        [DllImport("kernel32.dll")]
        private static extern UIntPtr GlobalSize(IntPtr hMem);
        [DllImport("kernel32.dll")]
        private static extern IntPtr GlobalLock(IntPtr hMem);
        [DllImport("kernel32.dll")]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool GlobalUnlock(IntPtr hMem);

        [StructLayout(LayoutKind.Sequential)]
        private struct InputStruct
        {
            public uint Type;
            public InputUnion Union;
        }

        [StructLayout(LayoutKind.Explicit)]
        private struct InputUnion
        {
            [FieldOffset(0)] public MouseInputStruct Mouse;
            [FieldOffset(0)] public KeyboardInputStruct Keyboard;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct MouseInputStruct
        {
            public int Dx;
            public int Dy;
            public uint MouseData;
            public uint Flags;
            public uint Time;
            public UIntPtr ExtraInfo;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct KeyboardInputStruct
        {
            public ushort Vk;
            public ushort Scan;
            public uint Flags;
            public uint Time;
            public UIntPtr ExtraInfo;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RectStruct { public int Left, Top, Right, Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    private struct PointStruct { public int X, Y; }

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

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetGUIThreadInfo(uint idThread, ref GuiThreadInfo lpgui);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool ClientToScreen(IntPtr hWnd, ref PointStruct lpPoint);
}
