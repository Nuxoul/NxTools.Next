using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows;

internal enum ClipboardImagePasteFallbackMode
{
    Auto,
    TerminalsOnly,
    Off,
}

internal enum ImageFallbackDecisionKind
{
    None,
    FastPathTextOnly,
    DelayedProbe,
}

internal sealed record ImageFallbackDecision(
    ImageFallbackDecisionKind Kind,
    string Reason,
    bool QuoteForShell);

internal sealed record ImageTargetProbeContext(
    string TargetProcessName,
    long TargetWindowHandle,
    long TargetFocusWindowHandle,
    string? FocusClassName,
    bool IsChromiumSingleLineEdit);

internal sealed record ImageFallbackResultMarker(
    bool ImageFallbackPath,
    string Reason,
    string Process);

/// <summary>
/// Three-layer smart image-to-path fallback classifier, Win32/UIA target prober,
/// and non-reentrant WM_RENDERFORMAT delayed rendering observer.
/// </summary>
internal static class ClipboardImagePathFallback
{
    internal const int DelayedRenderProbeTimeoutMs = 150;
    private const int UiaProbeTimeoutMs = 45;

    private static readonly HashSet<string> TerminalProcessStems = new(StringComparer.OrdinalIgnoreCase)
    {
        "wt",
        "windowsterminal",
        "powershell",
        "pwsh",
        "cmd",
        "conhost",
        "openconsole",
        "putty",
        "kitty",
        "mintty",
        "xshell",
        "securecrt",
        "mobaxterm",
        "wezterm",
        "wezterm-gui",
        "alacritty",
        "hyper",
        "tabby",
        "bash",
        "git-bash",
        "wsl",
    };

    private static readonly HashSet<string> PlainTextEditorStems = new(StringComparer.OrdinalIgnoreCase)
    {
        "notepad",
        "notepad++",
        "sublime_text",
    };

    private static readonly HashSet<string> PlainTextWin32Classes = new(StringComparer.OrdinalIgnoreCase)
    {
        "Edit",
        "ComboBox",
        "ComboBoxEx32",
        "Scintilla",
        "ConsoleWindowClass",
        "TMemo",
        "TEdit",
    };

    private static readonly HashSet<string> ChromiumHostStems = new(StringComparer.OrdinalIgnoreCase)
    {
        "chrome",
        "msedge",
        "brave",
        "vivaldi",
        "opera",
        "arc",
        "code",
        "cursor",
        "windsurf",
    };

    public static ClipboardImagePasteFallbackMode ParseMode(string? mode) =>
        mode?.Trim().ToLowerInvariant() switch
        {
            "off" => ClipboardImagePasteFallbackMode.Off,
            "terminals_only" => ClipboardImagePasteFallbackMode.TerminalsOnly,
            _ => ClipboardImagePasteFallbackMode.Auto,
        };

    public static bool IsTerminalProcess(string? processName)
    {
        var stem = ClipboardPasteKeyResolver.NormalizeStem(processName);
        return stem.Length > 0 && TerminalProcessStems.Contains(stem);
    }

    public static bool IsPlainTextEditor(string? processName)
    {
        var stem = ClipboardPasteKeyResolver.NormalizeStem(processName);
        return stem.Length > 0 && PlainTextEditorStems.Contains(stem);
    }

    public static bool IsPlainTextWin32ControlClass(string? className) =>
        !string.IsNullOrWhiteSpace(className) && PlainTextWin32Classes.Contains(className.Trim());

    public static bool IsChromiumHost(string? processName)
    {
        var stem = ClipboardPasteKeyResolver.NormalizeStem(processName);
        return stem.Length > 0 && ChromiumHostStems.Contains(stem);
    }

    public static ImageFallbackDecision Classify(
        ClipboardImagePasteFallbackMode mode,
        bool appRuleForcePath,
        ImageTargetProbeContext target)
    {
        var isTerminal = IsTerminalProcess(target.TargetProcessName);
        if (appRuleForcePath)
        {
            return new(ImageFallbackDecisionKind.FastPathTextOnly, "app_rule", isTerminal);
        }
        if (mode == ClipboardImagePasteFallbackMode.Off)
        {
            return new(ImageFallbackDecisionKind.None, "disabled", false);
        }
        if (isTerminal)
        {
            return new(ImageFallbackDecisionKind.FastPathTextOnly, "terminal_process", QuoteForShell: true);
        }
        if (IsPlainTextEditor(target.TargetProcessName))
        {
            return new(ImageFallbackDecisionKind.FastPathTextOnly, "plain_text_editor", QuoteForShell: false);
        }
        if (IsPlainTextWin32ControlClass(target.FocusClassName))
        {
            return new(ImageFallbackDecisionKind.FastPathTextOnly, "win32_text_control", QuoteForShell: false);
        }
        if (target.IsChromiumSingleLineEdit)
        {
            return new(ImageFallbackDecisionKind.FastPathTextOnly, "uia_single_line_edit", QuoteForShell: false);
        }
        if (mode == ClipboardImagePasteFallbackMode.TerminalsOnly)
        {
            return new(ImageFallbackDecisionKind.None, "terminals_only_mode", false);
        }
        return new(ImageFallbackDecisionKind.DelayedProbe, "delayed_render_probe", QuoteForShell: false);
    }

    public static string? ResolveFallbackText(string? imagePath, bool quoteForShell)
    {
        if (string.IsNullOrWhiteSpace(imagePath))
        {
            return null;
        }
        string fullPath;
        try
        {
            fullPath = Path.GetFullPath(imagePath.Trim());
        }
        catch
        {
            return null;
        }
        if (!File.Exists(fullPath))
        {
            return null;
        }
        if (quoteForShell && NeedsShellQuotes(fullPath))
        {
            return $"\"{fullPath}\"";
        }
        return fullPath;
    }

    public static string BuildFallbackResultData(string reason, string? targetProcess)
    {
        var stem = ClipboardPasteKeyResolver.NormalizeStem(targetProcess);
        return JsonSerializer.Serialize(
            new ImageFallbackResultMarker(true, reason, stem),
            JsonDefaults.Options);
    }

    public static ImageTargetProbeContext ProbeTargetFocus(
        long targetWindowHandle,
        long targetFocusWindowHandle,
        string targetProcessName,
        bool allowUiaProbe)
    {
        var focusClass = TryQueryFocusClassName(targetWindowHandle, targetFocusWindowHandle, out var targetPid);
        var chromiumSingleLine = false;
        if (allowUiaProbe &&
            !IsTerminalProcess(targetProcessName) &&
            !IsPlainTextEditor(targetProcessName) &&
            !IsPlainTextWin32ControlClass(focusClass) &&
            IsChromiumHost(targetProcessName) &&
            targetPid != 0)
        {
            chromiumSingleLine = TryDetectChromiumSingleLineEdit(targetPid);
        }
        return new ImageTargetProbeContext(
            targetProcessName,
            targetWindowHandle,
            targetFocusWindowHandle,
            focusClass,
            chromiumSingleLine);
    }

    private static bool NeedsShellQuotes(string path)
    {
        foreach (var ch in path)
        {
            if (char.IsWhiteSpace(ch) || ch is '&' or '(' or ')' or '^' or ';' or '\'')
            {
                return true;
            }
        }
        return false;
    }

    private static string? TryQueryFocusClassName(
        long targetWindowHandle,
        long targetFocusWindowHandle,
        out uint targetProcessId)
    {
        targetProcessId = 0;
        var root = new IntPtr(targetWindowHandle);
        if (root == IntPtr.Zero)
        {
            return null;
        }
        var threadId = GetWindowThreadProcessId(root, out targetProcessId);
        var focus = new IntPtr(targetFocusWindowHandle);
        if (focus == IntPtr.Zero && threadId != 0)
        {
            var info = new GuiThreadInfo { Size = Marshal.SizeOf<GuiThreadInfo>() };
            if (GetGUIThreadInfo(threadId, ref info) && info.HwndFocus != IntPtr.Zero)
            {
                focus = info.HwndFocus;
            }
        }
        if (focus == IntPtr.Zero)
        {
            focus = root;
        }
        var buffer = new StringBuilder(128);
        var len = GetClassNameW(focus, buffer, buffer.Capacity);
        return len > 0 ? buffer.ToString(0, len) : null;
    }

    /// <summary>
    /// Bounded MTA UI Automation check for Chromium/Electron single-line non-rich inputs
    /// (e.g. Omnibox address bar or ComboBox). Avoids matching multiline HTML textareas
    /// or contenteditable editors (GitHub comments, ChatGPT, Notion) that accept images.
    /// </summary>
    private static bool TryDetectChromiumSingleLineEdit(uint targetProcessId)
    {
        const int uiaEditControlType = 50004;
        const int uiaComboBoxControlType = 50003;
        try
        {
            var task = Task.Run(() =>
            {
                try
                {
                    using var uia = new NativeUiAutomation();
                    uia.SetTimeouts(35, disableAutoSetFocus: true);
                    using var focused = uia.FocusedElement();
                    if (focused is null || (uint)focused.ProcessId != targetProcessId)
                    {
                        return false;
                    }
                    var controlType = focused.ControlType;
                    if (controlType == uiaComboBoxControlType)
                    {
                        return true;
                    }
                    if (controlType != uiaEditControlType)
                    {
                        return false;
                    }
                    using var valuePattern = focused.ValuePattern();
                    if (valuePattern is null)
                    {
                        return false;
                    }
                    using var textPattern = focused.TextPattern();
                    // Native Chromium omnibox / single-line toolbar inputs expose ValuePattern
                    // without TextPattern; web textareas / contenteditable expose TextPattern.
                    return textPattern is null;
                }
                catch
                {
                    return false;
                }
            });
            return task.Wait(UiaProbeTimeoutMs) && task.Result;
        }
        catch
        {
            return false;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct GuiThreadInfo
    {
        internal int Size;
        internal uint Flags;
        internal IntPtr HwndActive;
        internal IntPtr HwndFocus;
        internal IntPtr HwndCapture;
        internal IntPtr HwndMenuOwner;
        internal IntPtr HwndMoveSize;
        internal IntPtr HwndCaret;
        internal int Left;
        internal int Top;
        internal int Right;
        internal int Bottom;
    }

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint processId);

    [DllImport("user32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetGUIThreadInfo(uint threadId, ref GuiThreadInfo info);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern int GetClassNameW(IntPtr hwnd, StringBuilder className, int maxCount);
}

/// <summary>
/// Holds pre-prepared clipboard format bytes in memory so WM_RENDERFORMAT can serve them
/// instantaneously on demand while observing whether the target application consumed any image format.
/// </summary>
internal sealed class DelayedImageClipboardSession : IDisposable
{
    private const uint QsSendMessage = 0x0040;
    private const uint PmNoRemove = 0x0000;
    private const uint PmQsSendMessage = QsSendMessage << 16;

    private readonly Dictionary<uint, byte[]> _formatBytes;
    private readonly HashSet<uint> _observedImageFormats;
    private readonly IntPtr _ownerWindow;
    private long _imageConsumedCount;
    private uint _lastConsumedFormat;
    private int _disposed;

    public DelayedImageClipboardSession(
        IntPtr ownerWindow,
        Dictionary<uint, byte[]> formatBytes,
        HashSet<uint> observedImageFormats)
    {
        _ownerWindow = ownerWindow;
        _formatBytes = formatBytes;
        _observedImageFormats = observedImageFormats;
    }

    public bool WasImageConsumed => Volatile.Read(ref _imageConsumedCount) > 0;
    public uint LastConsumedFormat => Volatile.Read(ref _lastConsumedFormat);

    /// <summary>
    /// Called synchronously from EventWindow.WndProc(WM_RENDERFORMAT).
    /// Per Win32 contract, the clipboard is already open; only SetClipboardData is called.
    /// </summary>
    public bool HandleRenderFormat(uint formatId)
    {
        if (Volatile.Read(ref _disposed) != 0)
        {
            return false;
        }
        if (!_formatBytes.TryGetValue(formatId, out var bytes) || bytes.Length == 0)
        {
            return false;
        }
        if (!NativeClipboardFormats.TryRenderDelayedFormatInOpenClipboard(formatId, bytes))
        {
            return false;
        }
        if (_observedImageFormats.Contains(formatId))
        {
            Volatile.Write(ref _lastConsumedFormat, formatId);
            Interlocked.Increment(ref _imageConsumedCount);
        }
        return true;
    }

    /// <summary>
    /// Called from EventWindow.WndProc(WM_RENDERALLFORMATS) when the clipboard owner is closing.
    /// </summary>
    public void HandleRenderAllFormats(IntPtr owner)
    {
        if (Volatile.Read(ref _disposed) != 0 || _formatBytes.Count == 0)
        {
            return;
        }
        NativeClipboardFormats.RenderAllDelayedFormats(owner, _formatBytes);
    }

    /// <summary>
    /// Pumps ONLY inter-thread sent messages (such as WM_RENDERFORMAT) on the owner STA thread
    /// without dispatching unrelated posted messages (hotkeys, timers, queued commands).
    /// Returns immediately as soon as any observed image format is consumed.
    /// </summary>
    public bool WaitForImageConsumption(int timeoutMs)
    {
        if (WasImageConsumed)
        {
            return true;
        }
        var deadline = Stopwatch.GetTimestamp() +
            (long)(Math.Max(1, timeoutMs) * (Stopwatch.Frequency / 1000.0));
        while (Volatile.Read(ref _disposed) == 0)
        {
            // PeekMessage with PM_NOREMOVE | PM_QS_SENDMESSAGE dispatches incoming SendMessage
            // calls (WM_RENDERFORMAT) directly to WndProc without touching the posted queue.
            _ = PeekMessageW(out _, _ownerWindow, 0, 0, PmNoRemove | PmQsSendMessage);
            if (WasImageConsumed)
            {
                return true;
            }
            var remainingTicks = deadline - Stopwatch.GetTimestamp();
            if (remainingTicks <= 0)
            {
                break;
            }
            var remainingMs = (uint)Math.Clamp(
                (remainingTicks * 1000L) / Stopwatch.Frequency,
                1L,
                25L);
            _ = MsgWaitForMultipleObjectsEx(0, IntPtr.Zero, remainingMs, QsSendMessage, 0);
        }
        _ = PeekMessageW(out _, _ownerWindow, 0, 0, PmNoRemove | PmQsSendMessage);
        return WasImageConsumed;
    }

    public void Dispose()
    {
        Interlocked.Exchange(ref _disposed, 1);
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativeMsg
    {
        public IntPtr Hwnd;
        public uint Message;
        public IntPtr WParam;
        public IntPtr LParam;
        public uint Time;
        public int PtX;
        public int PtY;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PeekMessageW(
        out NativeMsg lpMsg,
        IntPtr hwnd,
        uint msgFilterMin,
        uint msgFilterMax,
        uint removeMsg);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern uint MsgWaitForMultipleObjectsEx(
        uint count,
        IntPtr handles,
        uint milliseconds,
        uint wakeMask,
        uint flags);
}
