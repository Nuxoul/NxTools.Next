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
    NonTextControl,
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
    int ReleaseY,
    bool HasTextSelectionCursor = true,
    string WindowClass = "",
    string WindowTitle = "",
    bool WaitForModifierRelease = false);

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
    byte[]? DibBytes,
    bool WasEmpty = false);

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
    private const int ClipboardPollMaxMs = 260;
    private const int MaxPointAncestorWalk = 16;
    private const long NonTextHwndCooldownMs = 60_000;
    private const int MaxCooldownEntries = 64;
    private const int UiaDocumentControlType = 50030;
    private const int UiaWindowControlType = 50032;
    private const uint GaRoot = 2;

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

    private static readonly HashSet<string> NonTextFallbackProcesses = new(StringComparer.OrdinalIgnoreCase)
    {
        "explorer",
        "qqkit",
        "photos",
        "microsoft.photos",
        "photoviewer",
        "honeyview",
        "bandiview",
        "xnview",
        "xnviewmp",
        "irfanview",
        "i_view64",
        "i_view32",
        "faststone",
        "fsviewer",
        "mspaint",
        "photoshop"
    };

    private readonly object _cooldownGate = new();
    private readonly Dictionary<long, long> _nonTextHwndCooldownUntil = new();
    private readonly Func<long> _clockMs = () => Environment.TickCount64;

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

    private static readonly HashSet<int> NonTextUiaControlTypes =
    [
        50000, // Button
        50002, // CheckBox
        50006, // Image
        50009, // Menu
        50010, // MenuBar
        50011, // MenuItem
        50012, // ProgressBar
        50013, // RadioButton
        50014, // ScrollBar
        50015, // Slider
        50016, // Spinner
        50021, // ToolBar
        50027, // Thumb
        50031, // SplitButton
        50037  // TitleBar
    ];

    private static readonly HashSet<string> NonTextViewerWindowClasses = new(StringComparer.OrdinalIgnoreCase)
    {
        "ImagePreviewWnd",
        "Photo_Lightweight_Viewer",
        "PictureViewerWnd",
        "QImageViewer"
    };

    private static readonly string[] NonTextViewerTitleMarkers =
    [
        "图片查看",
        "查看图片",
        "图片预览",
        "查看大图",
        "Image Viewer"
    ];

    internal static bool IsNonTextControlType(int controlType) =>
        NonTextUiaControlTypes.Contains(controlType);

    internal static bool IsNonTextFallbackProcess(string? processName)
    {
        if (string.IsNullOrWhiteSpace(processName)) return false;
        return NonTextFallbackProcesses.Contains(SelectionDotContract.NormalizeProcessName(processName));
    }

    internal static bool IsNonTextViewerWindow(string? windowClass, string? windowTitle)
    {
        if (!string.IsNullOrWhiteSpace(windowClass) && NonTextViewerWindowClasses.Contains(windowClass.Trim()))
            return true;
        if (string.IsNullOrWhiteSpace(windowTitle))
            return false;
        var title = windowTitle.Trim();
        if (title.Equals("照片", StringComparison.OrdinalIgnoreCase) ||
            title.Equals("图片", StringComparison.OrdinalIgnoreCase) ||
            title.Equals("Photos", StringComparison.OrdinalIgnoreCase))
        {
            return true;
        }
        foreach (var marker in NonTextViewerTitleMarkers)
        {
            if (title.Contains(marker, StringComparison.OrdinalIgnoreCase))
                return true;
        }
        return false;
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
            case UiaProbeStatus.NonTextControl:
                return Failed("non_text_control", context);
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
                if (IsNonTextFallbackProcess(context.ProcessName))
                {
                    return Failed("non_text_process", context);
                }
                if (IsNonTextViewerWindow(context.WindowClass, context.WindowTitle))
                {
                    return Failed("non_text_viewer_window", context);
                }
                if (!context.HasTextSelectionCursor)
                {
                    return Failed("non_text_cursor", context);
                }
                if (IsHwndInNonTextCooldown(context.TargetWindowHandle))
                {
                    return Failed("non_text_hwnd_cooldown", context);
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
        {
            if (!context.WaitForModifierRelease)
                return Failed("modifiers_held", context);
            var waitedMod = 0;
            while (waitedMod < 320 && !cancellation.IsCancellationRequested && _clipboardFallback.HasModifiersHeld())
            {
                _clipboardFallback.Sleep(15);
                waitedMod += 15;
            }
            if (cancellation.IsCancellationRequested)
                return Failed("cancelled", context);
            if (_clipboardFallback.HasModifiersHeld())
                return Failed("modifiers_held", context);
        }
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
                // Ctrl+C would replace content that cannot be put back, such as a screenshot above
                // the snapshot limit.
                if (!snapshot.Captured)
                    return Failed("clipboard_snapshot_unavailable", context);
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
                if (changed)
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
            if (changed)
            {
                // Target app wrote non-text data (e.g. an image or file) on Ctrl+C: cool down this HWND
                // so subsequent drags never trigger repeated non-text copy side effects.
                RecordNonTextHwndCooldown(context.TargetWindowHandle);
            }
            return Failed(changed ? "clipboard_non_text" : "clipboard_unchanged", context);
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
        // The worker can stay blocked inside a UIA provider long after this wait gives up and still
        // signals on its way out, so the event is left to the GC: it owns no kernel handle.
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

                    // Priority 1: Focused UIA element (and its TextChildContainer for Chromium/Electron/WebView2).
                    // Do NOT short-circuit on Empty here: focus often sits in an unrelated input box
                    // while the user drag-selects read-only text elsewhere in the same window.
                    try
                    {
                        using var focused = automation.FocusedElement();
                        if (focused is not null &&
                            TryReadElementOrTextChild(focused, context, Checkpoint, out var outcome) &&
                            outcome.Status is UiaProbeStatus.Success or UiaProbeStatus.Password)
                        {
                            result = outcome;
                            return;
                        }
                    }
                    catch (TimeoutException) { throw; }
                    catch (OperationCanceledException) { throw; }
                    catch (Exception ex) when (ex.HResult == NativeUiaCom.TimedOut) { throw; }
                    catch { /* fall through to handle/point probes */ }

                    // Priority 2: Native focus HWND (classic Win32 Edit/RichEdit/Console).
                    if (context.FocusWindowHandle != 0)
                    {
                        try
                        {
                            using var byHandle = automation.ElementFromHandle(context.FocusWindowHandle);
                            if (TryReadElementOrTextChild(byHandle, context, Checkpoint, out var outcome) &&
                                outcome.Status is UiaProbeStatus.Success or UiaProbeStatus.Password)
                            {
                                result = outcome;
                                return;
                            }
                        }
                        catch (TimeoutException) { throw; }
                        catch (OperationCanceledException) { throw; }
                        catch (Exception ex) when (ex.HResult == NativeUiaCom.TimedOut) { throw; }
                        catch { /* fall through to point probe */ }
                    }

                    // Priority 3: Element at pointer release coordinate -> NonTextControl guard ->
                    // O(1) TextChildPattern container (handles 20+ deep Chromium/Electron DOMs) ->
                    // bounded ancestor walk for providers without TextChildPattern.
                    Checkpoint();
                    try
                    {
                        using var byPoint = automation.ElementFromPoint(context.ReleaseX, context.ReleaseY);
                        if (byPoint is not null)
                        {
                            if (TryReadFromElement(byPoint, context, Checkpoint, out var directOutcome))
                            {
                                result = directOutcome;
                                return;
                            }
                            try
                            {
                                if (IsElementInTargetContext(byPoint, context) &&
                                    IsNonTextControlType(byPoint.ControlType))
                                {
                                    result = new UiaProbeOutcome(UiaProbeStatus.NonTextControl);
                                    return;
                                }
                            }
                            catch { /* fall through to TextChild / ancestor walk */ }

                            if (TryReadFromTextChildContainer(byPoint, context, Checkpoint, out var containerOutcome))
                            {
                                result = containerOutcome;
                                return;
                            }

                            using var walker = automation.RawViewWalker();
                            NativeUiaElement? current = null;
                            try
                            {
                                current = walker.Parent(byPoint);
                                for (var depth = 0; depth < MaxPointAncestorWalk && current is not null; depth++)
                                {
                                    Checkpoint();
                                    if (TryReadElementOrTextChild(current, context, Checkpoint, out var ancestorOutcome))
                                    {
                                        result = ancestorOutcome;
                                        return;
                                    }
                                    try
                                    {
                                        if (current.ControlType == UiaWindowControlType)
                                            break;
                                    }
                                    catch { /* keep walking */ }
                                    var next = walker.Parent(current);
                                    current.Dispose();
                                    current = next;
                                }
                            }
                            catch (TimeoutException) { throw; }
                            catch (OperationCanceledException) { throw; }
                            catch (Exception ex) when (ex.HResult == NativeUiaCom.TimedOut) { throw; }
                            catch { /* fall through */ }
                            finally
                            {
                                current?.Dispose();
                            }
                        }
                    }
                    catch (TimeoutException) { throw; }
                    catch (OperationCanceledException) { throw; }
                    catch (Exception ex) when (ex.HResult == NativeUiaCom.TimedOut) { throw; }
                    catch { /* fall through to terminal document probe */ }

                    // Priority 4: Known terminal hosts (Windows Terminal TermControl / conhost Text Area)
                    // have tiny UIA trees where the Document control owns TextPattern.
                    if (IsTerminalProcess(context.ProcessName))
                    {
                        Checkpoint();
                        var probeHwnd = context.FocusWindowHandle != 0
                            ? context.FocusWindowHandle
                            : context.TargetWindowHandle;
                        if (probeHwnd != 0)
                        {
                            try
                            {
                                using var rootElement = automation.ElementFromHandle(probeHwnd);
                                using var docCondition = automation.ControlTypeCondition(UiaDocumentControlType);
                                using var doc = rootElement.FindFirst(docCondition, treeScope: 4 /* Descendants */);
                                if (doc is not null && TryReadFromElement(doc, context, Checkpoint, out var termOutcome))
                                {
                                    result = termOutcome;
                                    return;
                                }
                            }
                            catch (TimeoutException) { throw; }
                            catch (OperationCanceledException) { throw; }
                            catch (Exception ex) when (ex.HResult == NativeUiaCom.TimedOut) { throw; }
                            catch { /* terminal has no UIA Document TextPattern */ }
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
    }

    private static bool TryReadElementOrTextChild(
        NativeUiaElement element,
        SelectionCaptureContext context,
        Action checkpoint,
        out UiaProbeOutcome outcome)
    {
        if (TryReadFromElement(element, context, checkpoint, out outcome))
            return true;
        return TryReadFromTextChildContainer(element, context, checkpoint, out outcome);
    }

    private static bool TryReadFromTextChildContainer(
        NativeUiaElement element,
        SelectionCaptureContext context,
        Action checkpoint,
        out UiaProbeOutcome outcome)
    {
        outcome = default;
        checkpoint();
        if (!IsElementInTargetContext(element, context))
            return false;
        checkpoint();
        using var container = element.TextChildContainer();
        if (container is null) return false;
        return TryReadFromElement(container, context, checkpoint, out outcome);
    }

    private static bool TryReadFromElement(
        NativeUiaElement element,
        SelectionCaptureContext context,
        Action checkpoint,
        out UiaProbeOutcome outcome)
    {
        outcome = default;
        checkpoint();
        if (!IsElementInTargetContext(element, context))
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
        var selection = pattern.ReadSelectionWithBounds(
            MaximumTextChars,
            checkpoint,
            includeBounds: true,
            truncateToBudget: true);
        if (selection is null) return false;
        if (string.IsNullOrEmpty(selection.Value.Text))
        {
            outcome = new UiaProbeOutcome(UiaProbeStatus.Empty);
            return true;
        }
        outcome = new UiaProbeOutcome(UiaProbeStatus.Success, selection.Value.Text, selection.Value.LastRect);
        return true;
    }

    private static bool IsElementInTargetContext(NativeUiaElement element, SelectionCaptureContext context)
    {
        var elPid = unchecked((uint)element.ProcessId);
        if (elPid == 0) return false;
        if (elPid == context.TargetProcessId) return true;

        // Cross-process hosted surfaces: UWP ApplicationFrameHost, WebView2 child HWNDs,
        // or conhost/OpenConsole hosted inside a terminal window.
        if (context.TargetWindowHandle != 0)
        {
            try
            {
                var elHwnd = element.NativeWindowHandle;
                if (elHwnd != 0)
                {
                    var elRoot = GetAncestor(new IntPtr(elHwnd), GaRoot);
                    if (elRoot.ToInt64() == context.TargetWindowHandle)
                        return true;
                }
            }
            catch { /* ignore and fall through */ }
        }

        if (IsTerminalProcess(context.ProcessName) ||
            string.Equals(
                SelectionDotContract.NormalizeProcessName(context.ProcessName),
                "applicationframehost",
                StringComparison.OrdinalIgnoreCase))
        {
            return true;
        }

        return false;
    }

    private bool IsHwndInNonTextCooldown(long hwnd)
    {
        if (hwnd == 0) return false;
        var now = _clockMs();
        lock (_cooldownGate)
        {
            if (!_nonTextHwndCooldownUntil.TryGetValue(hwnd, out var until))
                return false;
            if (now >= until)
            {
                _nonTextHwndCooldownUntil.Remove(hwnd);
                return false;
            }
            return true;
        }
    }

    private void RecordNonTextHwndCooldown(long hwnd)
    {
        if (hwnd == 0) return;
        var now = _clockMs();
        lock (_cooldownGate)
        {
            if (_nonTextHwndCooldownUntil.Count >= MaxCooldownEntries)
            {
                var expired = new List<long>();
                foreach (var kv in _nonTextHwndCooldownUntil)
                {
                    if (now >= kv.Value) expired.Add(kv.Key);
                }
                foreach (var key in expired) _nonTextHwndCooldownUntil.Remove(key);
                if (_nonTextHwndCooldownUntil.Count >= MaxCooldownEntries)
                    _nonTextHwndCooldownUntil.Clear();
            }
            _nonTextHwndCooldownUntil[hwnd] = now + NonTextHwndCooldownMs;
        }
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
        private const uint GmemMoveable = 0x0002;
        private const int ClipboardOpenAttempts = 5;
        private const int ClipboardOpenRetryMs = 20;
        private static readonly IntPtr HwndMessage = new(-3);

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
                if (CountClipboardFormats() == 0)
                    return new ClipboardSnapshot(true, null, null, null, WasEmpty: true);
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
                WriteDibBytes(dib);
            }
            else if (snapshot.WasEmpty)
            {
                Clipboard.Clear();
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

        private static void WriteDibBytes(byte[] bytes)
        {
            // The image is copied and the owner window exists before the clipboard is emptied, so
            // neither of those failures can leave it blank.
            var memory = GlobalAlloc(GmemMoveable, (UIntPtr)bytes.Length);
            if (memory == IntPtr.Zero) throw ClipboardFailure("allocate the clipboard image");
            var owner = new NativeWindow();
            try
            {
                var ptr = GlobalLock(memory);
                if (ptr == IntPtr.Zero) throw ClipboardFailure("lock the clipboard image");
                try { Marshal.Copy(bytes, 0, ptr, bytes.Length); }
                finally { _ = GlobalUnlock(memory); }

                // EmptyClipboard hands ownership to the window passed to OpenClipboard, and
                // SetClipboardData requires an owner. The window belongs to this thread because
                // two threads opening with one shared HWND do not exclude each other.
                owner.CreateHandle(new CreateParams { Parent = HwndMessage });
                OpenClipboardWithRetry(owner.Handle);
                try
                {
                    if (!EmptyClipboard()) throw ClipboardFailure("empty the clipboard");
                    if (SetClipboardData(CfDib, memory) == IntPtr.Zero)
                        throw ClipboardFailure("set the clipboard image");
                    // Windows owns the memory only after SetClipboardData succeeds.
                    memory = IntPtr.Zero;
                }
                finally { _ = CloseClipboard(); }
            }
            finally
            {
                if (memory != IntPtr.Zero) _ = GlobalFree(memory);
                owner.DestroyHandle();
            }
        }

        private static void OpenClipboardWithRetry(IntPtr owner)
        {
            // Clipboard listeners are still reading the copy that triggered this restore.
            for (var attempt = 1; !OpenClipboard(owner); attempt++)
            {
                if (attempt == ClipboardOpenAttempts) throw ClipboardFailure("open the clipboard");
                Thread.Sleep(ClipboardOpenRetryMs);
            }
        }

        private static ExternalException ClipboardFailure(string operation) =>
            new($"Could not {operation}.", Marshal.GetHRForLastWin32Error());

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
        private static extern int CountClipboardFormats();
        [DllImport("user32.dll", SetLastError = true)]
        private static extern IntPtr SetClipboardData(uint uFormat, IntPtr hMem);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern IntPtr GlobalAlloc(uint uFlags, UIntPtr dwBytes);
        [DllImport("kernel32.dll")]
        private static extern IntPtr GlobalFree(IntPtr hMem);
        [DllImport("kernel32.dll")]
        private static extern UIntPtr GlobalSize(IntPtr hMem);
        [DllImport("kernel32.dll", SetLastError = true)]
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
    private static extern IntPtr GetAncestor(IntPtr hwnd, uint gaFlags);
    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetGUIThreadInfo(uint idThread, ref GuiThreadInfo lpgui);
    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool ClientToScreen(IntPtr hWnd, ref PointStruct lpPoint);
}
