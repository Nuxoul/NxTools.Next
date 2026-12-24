using System.ComponentModel;
using System.Diagnostics;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows;

internal sealed record PasteWindowSnapshot(
    long ForegroundWindow,
    long ForegroundRootWindow,
    long TargetRootWindow,
    uint CurrentThreadId,
    uint TargetThreadId,
    uint ForegroundThreadId,
    uint TargetProcessId,
    uint ForegroundProcessId);

internal sealed record ModifierReleaseResult(
    bool Success,
    IReadOnlyList<ushort> InitiallyPressed,
    IReadOnlyList<ushort> FinallyPressed,
    int Attempts,
    IReadOnlyList<KeyboardInputStep> InputSteps);

internal sealed record ClipboardWriteAttempt(
    int Attempt,
    bool Success,
    int HResult,
    string? Error);

internal sealed record ClipboardWriteResult(
    bool Success,
    string? Error,
    IReadOnlyList<ClipboardWriteAttempt> Attempts);

internal sealed record PostPasteResult(bool Posted, int Win32Error, string? Error);

internal sealed record KeyboardInputStep(
    string Name,
    ushort VirtualKey,
    uint Flags,
    uint Sent,
    int Win32Error);

internal sealed record PasteShortcutResult(
    uint Sent,
    int InputStructSize,
    IReadOnlyList<KeyboardInputStep> Steps);

internal abstract record ClipboardPastePayload(
    long TargetWindowHandle,
    long TargetFocusWindowHandle,
    bool PasteAfterWrite)
{
    public abstract string Kind { get; }
    public virtual int TextLength => 0;
    public virtual int PathCount => 0;
}

internal sealed record TextClipboardPastePayload(
    string Text,
    long TargetWindowHandle,
    long TargetFocusWindowHandle,
    bool PasteAfterWrite) : ClipboardPastePayload(TargetWindowHandle, TargetFocusWindowHandle, PasteAfterWrite)
{
    public override string Kind => "text";
    public override int TextLength => Text.Length;
}

internal sealed record FilesClipboardPastePayload(
    IReadOnlyList<string> Paths,
    long TargetWindowHandle,
    long TargetFocusWindowHandle,
    bool PasteAfterWrite) : ClipboardPastePayload(TargetWindowHandle, TargetFocusWindowHandle, PasteAfterWrite)
{
    public override string Kind => "files";
    public override int PathCount => Paths.Count;
}

internal sealed record ImageClipboardPastePayload(
    string ImagePath,
    long TargetWindowHandle,
    long TargetFocusWindowHandle,
    bool IncludeFileDropFallback,
    bool PasteAfterWrite,
    string? ImageFallbackTextPath = null) : ClipboardPastePayload(TargetWindowHandle, TargetFocusWindowHandle, PasteAfterWrite)
{
    public override string Kind => "image";
    public string EffectiveFallbackTextPath =>
        !string.IsNullOrWhiteSpace(ImageFallbackTextPath) ? ImageFallbackTextPath : ImagePath;
}

internal sealed record NativeFormatsClipboardPastePayload(
    IReadOnlyList<ClipboardNativeFormatData> Formats,
    string? ImagePathFallback,
    long TargetWindowHandle,
    long TargetFocusWindowHandle,
    bool PasteAfterWrite,
    string? ImageFallbackTextPath = null) : ClipboardPastePayload(TargetWindowHandle, TargetFocusWindowHandle, PasteAfterWrite)
{
    public override string Kind => "native_formats";
    public string? EffectiveFallbackTextPath =>
        !string.IsNullOrWhiteSpace(ImageFallbackTextPath) ? ImageFallbackTextPath : ImagePathFallback;
}

internal interface IWindowsPasteOperations
{
    bool IsWindow(long windowHandle);
    uint GetClipboardSequenceNumber();
    ClipboardWriteResult WriteClipboard(ClipboardPastePayload payload);
    ImageTargetProbeContext ProbeImagePasteTarget(
        long targetWindowHandle,
        long targetFocusWindowHandle,
        string targetProcessName) =>
        new(targetProcessName, targetWindowHandle, targetFocusWindowHandle, null, false);
    ClipboardWriteResult WriteClipboardDelayedProbe(
        ClipboardPastePayload payload,
        out IDisposable? probeHandle)
    {
        probeHandle = null;
        return WriteClipboard(payload);
    }
    bool WaitForDelayedImageConsumption(IDisposable probeHandle, int timeoutMs) => true;
    void ClearDelayedImageProbe(IDisposable probeHandle) => probeHandle.Dispose();
    PasteWindowSnapshot CaptureWindowState(long targetWindowHandle);
    bool TryActivateWindow(long targetWindowHandle, long focusWindowHandle);
    bool IsForegroundWindowForTarget(long targetWindowHandle);
    ModifierReleaseResult PrepareActivationModifiers() => new(true, [], [], 0, []);
    ModifierReleaseResult ReleaseActivationModifiers();
    PasteShortcutResult SendPasteShortcut();
    PasteShortcutResult SendPasteShortcut(ClipboardPasteKey pasteKey) => SendPasteShortcut();
    PostPasteResult PostPaste(long targetWindowHandle);
    void Delay(int milliseconds);
}

internal sealed class WindowsPasteCoordinator(
    IWindowsPasteOperations operations,
    IPlatformLog? log = null,
    IElevatedPasteInput? elevatedInput = null)
{
    private const int ActivationAttempts = 4;
    private const uint PasteInputCount = 4;
    private readonly IPlatformLog _log = log ?? NullPlatformLog.Instance;

    public WindowsCommandResult Execute(PasteTextCommand command, Guid correlationId = default)
        => Execute(new TextClipboardPastePayload(
            command.Text, command.TargetWindowHandle,
            command.TargetFocusWindowHandle, command.PasteAfterWrite), correlationId);

    public WindowsCommandResult Execute(PasteFilesCommand command, Guid correlationId = default)
        => Execute(new FilesClipboardPastePayload(
            command.Paths, command.TargetWindowHandle,
            command.TargetFocusWindowHandle, command.PasteAfterWrite), correlationId);

    public WindowsCommandResult Execute(PasteImageCommand command, Guid correlationId = default)
        => Execute(new ImageClipboardPastePayload(
            command.ImagePath, command.TargetWindowHandle,
            command.TargetFocusWindowHandle, command.IncludeFileDropFallback,
            command.PasteAfterWrite, command.ImageFallbackTextPath), correlationId);

    public WindowsCommandResult Execute(PasteNativeFormatsCommand command, Guid correlationId = default)
        => Execute(new NativeFormatsClipboardPastePayload(
            command.Formats, command.ImagePathFallback, command.TargetWindowHandle,
            command.TargetFocusWindowHandle, command.PasteAfterWrite,
            command.ImageFallbackTextPath), correlationId);

    internal WindowsCommandResult Execute(
        ClipboardPastePayload command,
        Guid correlationId,
        ClipboardPasteKey pasteKey = ClipboardPasteKey.CtrlV,
        ClipboardImagePasteFallbackMode imageFallbackMode = ClipboardImagePasteFallbackMode.Auto,
        bool appRuleForceImagePath = false,
        string targetProcessName = "")
    {
        Log("info", "paste.start", correlationId, new Dictionary<string, object?>()
        {
            ["target_window"] = Hex(command.TargetWindowHandle),
            ["target_focus_window"] = Hex(command.TargetFocusWindowHandle),
            ["content_kind"] = command.Kind,
            ["text_length"] = command.TextLength,
            ["path_count"] = command.PathCount,
            ["paste_after_write"] = command.PasteAfterWrite,
            ["paste_key"] = ClipboardPasteKeyResolver.DiagnosticName(pasteKey),
            ["input_struct_size"] = WindowsPlatformAdapter.NativeInputSize
        });
        if (command.PasteAfterWrite &&
            (command.TargetWindowHandle == 0 || !operations.IsWindow(command.TargetWindowHandle)))
        {
            return Fail(correlationId, "paste.target_invalid", "The target window no longer exists.");
        }

        // Three-layer smart image-to-path fallback when pasting an image to a target window.
        var fallbackSourcePath = TryExtractImageFallbackSourcePath(command);
        ImageFallbackDecision? fallbackDecision = null;
        if (command.PasteAfterWrite && !string.IsNullOrWhiteSpace(fallbackSourcePath))
        {
            var probeTarget = operations.ProbeImagePasteTarget(
                command.TargetWindowHandle,
                command.TargetFocusWindowHandle,
                targetProcessName);
            fallbackDecision = ClipboardImagePathFallback.Classify(
                imageFallbackMode,
                appRuleForceImagePath,
                probeTarget);

            // Layer 1 (and Layer 3 UIA single-line Chromium / per-app rule): 0ms fast path.
            if (fallbackDecision.Kind == ImageFallbackDecisionKind.FastPathTextOnly)
            {
                var fallbackText = ClipboardImagePathFallback.ResolveFallbackText(
                    fallbackSourcePath,
                    fallbackDecision.QuoteForShell);
                if (!string.IsNullOrWhiteSpace(fallbackText))
                {
                    Log("info", "clipboard.image_paste.fallback_fast_path", correlationId,
                        new Dictionary<string, object?>
                        {
                            ["reason"] = fallbackDecision.Reason,
                            ["target_process"] = ClipboardPasteKeyResolver.NormalizeStem(targetProcessName),
                            ["focus_class"] = probeTarget.FocusClassName,
                            ["quoted"] = fallbackDecision.QuoteForShell
                        });
                    var textPayload = new TextClipboardPastePayload(
                        fallbackText,
                        command.TargetWindowHandle,
                        command.TargetFocusWindowHandle,
                        PasteAfterWrite: true);
                    var fastResult = ExecuteDirect(textPayload, correlationId, pasteKey);
                    return fastResult.Success
                        ? new WindowsCommandResult(
                            true,
                            Data: ClipboardImagePathFallback.BuildFallbackResultData(
                                fallbackDecision.Reason,
                                targetProcessName))
                        : fastResult;
                }
            }
        }

        // Layer 2: Windows WM_RENDERFORMAT delayed rendering observation for unknown targets.
        if (command.PasteAfterWrite &&
            !string.IsNullOrWhiteSpace(fallbackSourcePath) &&
            fallbackDecision?.Kind == ImageFallbackDecisionKind.DelayedProbe)
        {
            return ExecuteImageWithDelayedProbe(
                command,
                fallbackSourcePath,
                targetProcessName,
                correlationId,
                pasteKey);
        }

        return ExecuteDirect(command, correlationId, pasteKey);
    }

    private static string? TryExtractImageFallbackSourcePath(ClipboardPastePayload payload) =>
        payload switch
        {
            ImageClipboardPastePayload image => image.EffectiveFallbackTextPath,
            NativeFormatsClipboardPastePayload native => native.EffectiveFallbackTextPath,
            _ => null,
        };

    private WindowsCommandResult ExecuteImageWithDelayedProbe(
        ClipboardPastePayload command,
        string fallbackSourcePath,
        string targetProcessName,
        Guid correlationId,
        ClipboardPasteKey pasteKey)
    {
        var startedAt = Stopwatch.GetTimestamp();
        var clipboardBefore = operations.GetClipboardSequenceNumber();
        var probeWrite = operations.WriteClipboardDelayedProbe(command, out var probeHandle);
        LogClipboardWriteAttempts(correlationId, probeWrite);
        if (!probeWrite.Success)
        {
            return FailClipboardWrite(correlationId, clipboardBefore, probeWrite);
        }

        // If the host did not create a delayed probe handle (e.g. unit-test default stub),
        // proceed with regular paste input directly.
        if (probeHandle is null)
        {
            return DispatchPasteInput(command, correlationId, pasteKey);
        }

        var sequenceAfterProbeWrite = operations.GetClipboardSequenceNumber();
        Log("info", "clipboard.image_paste.delayed_probe_started", correlationId,
            new Dictionary<string, object?>
            {
                ["target_process"] = ClipboardPasteKeyResolver.NormalizeStem(targetProcessName),
                ["timeout_ms"] = ClipboardImagePathFallback.DelayedRenderProbeTimeoutMs,
                ["sequence_after"] = sequenceAfterProbeWrite
            });

        var pasteResult = DispatchPasteInput(command, correlationId, pasteKey);
        if (!pasteResult.Success)
        {
            operations.ClearDelayedImageProbe(probeHandle);
            RestoreProbedImage(command, sequenceAfterProbeWrite, correlationId);
            return pasteResult;
        }

        var consumed = operations.WaitForDelayedImageConsumption(
            probeHandle,
            ClipboardImagePathFallback.DelayedRenderProbeTimeoutMs);
        var elapsedMs = Stopwatch.GetElapsedTime(startedAt).TotalMilliseconds;
        if (consumed)
        {
            // Keep the delayed session alive until WM_DESTROYCLIPBOARD so multi-format targets
            // can still read additional formats after the first hit.
            Log("info", "clipboard.image_paste.delayed_consumed", correlationId,
                new Dictionary<string, object?>
                {
                    ["target_process"] = ClipboardPasteKeyResolver.NormalizeStem(targetProcessName),
                    ["elapsed_ms"] = Math.Round(elapsedMs, 1)
                });
            return pasteResult;
        }

        operations.ClearDelayedImageProbe(probeHandle);

        if (!operations.IsForegroundWindowForTarget(command.TargetWindowHandle))
        {
            Log("info", "clipboard.image_paste.fallback_skipped", correlationId,
                new Dictionary<string, object?>
                {
                    ["reason"] = "foreground_changed",
                    ["target_process"] = ClipboardPasteKeyResolver.NormalizeStem(targetProcessName),
                    ["elapsed_ms"] = Math.Round(elapsedMs, 1)
                });
            RestoreProbedImage(command, sequenceAfterProbeWrite, correlationId);
            return pasteResult;
        }
        if (operations.GetClipboardSequenceNumber() != sequenceAfterProbeWrite)
        {
            Log("info", "clipboard.image_paste.fallback_skipped", correlationId,
                new Dictionary<string, object?>
                {
                    ["reason"] = "clipboard_changed",
                    ["target_process"] = ClipboardPasteKeyResolver.NormalizeStem(targetProcessName),
                    ["elapsed_ms"] = Math.Round(elapsedMs, 1)
                });
            return pasteResult;
        }

        var fallbackText = ClipboardImagePathFallback.ResolveFallbackText(
            fallbackSourcePath,
            quoteForShell: ClipboardImagePathFallback.IsTerminalProcess(targetProcessName));
        if (string.IsNullOrWhiteSpace(fallbackText))
        {
            Log("warning", "clipboard.image_paste.fallback_skipped", correlationId,
                new Dictionary<string, object?>
                {
                    ["reason"] = "fallback_path_unavailable",
                    ["target_process"] = ClipboardPasteKeyResolver.NormalizeStem(targetProcessName)
                });
            RestoreProbedImage(command, sequenceAfterProbeWrite, correlationId);
            return pasteResult;
        }

        var fallbackPayload = new TextClipboardPastePayload(
            fallbackText,
            command.TargetWindowHandle,
            command.TargetFocusWindowHandle,
            PasteAfterWrite: true);
        var fallbackResult = ExecuteDirect(fallbackPayload, correlationId, pasteKey);
        Log(fallbackResult.Success ? "info" : "warning", "clipboard.image_paste.delayed_fallback_path",
            correlationId,
            new Dictionary<string, object?>
            {
                ["success"] = fallbackResult.Success,
                ["target_process"] = ClipboardPasteKeyResolver.NormalizeStem(targetProcessName),
                ["elapsed_ms"] = Math.Round(Stopwatch.GetElapsedTime(startedAt).TotalMilliseconds, 1),
                ["error"] = fallbackResult.Error
            });
        return fallbackResult.Success
            ? new WindowsCommandResult(
                true,
                Data: ClipboardImagePathFallback.BuildFallbackResultData(
                    "delayed_unconsumed",
                    targetProcessName))
            : fallbackResult;
    }

    // A retired probe leaves formats on the clipboard that can no longer render. Writing the image
    // itself keeps a manual paste working.
    private void RestoreProbedImage(
        ClipboardPastePayload command,
        uint sequenceAfterProbeWrite,
        Guid correlationId)
    {
        if (operations.GetClipboardSequenceNumber() == sequenceAfterProbeWrite)
        {
            LogClipboardWriteAttempts(correlationId, operations.WriteClipboard(command));
        }
    }

    private WindowsCommandResult ExecuteDirect(
        ClipboardPastePayload command,
        Guid correlationId,
        ClipboardPasteKey pasteKey)
    {
        var clipboardBefore = operations.GetClipboardSequenceNumber();
        var clipboardWrite = operations.WriteClipboard(command);
        LogClipboardWriteAttempts(correlationId, clipboardWrite);
        if (!clipboardWrite.Success)
        {
            return FailClipboardWrite(correlationId, clipboardBefore, clipboardWrite);
        }
        Log("info", "paste.clipboard_write", correlationId, new Dictionary<string, object?>()
        {
            ["success"] = true,
            ["sequence_before"] = clipboardBefore,
            ["sequence_after"] = operations.GetClipboardSequenceNumber()
        });

        if (!command.PasteAfterWrite)
        {
            Log("info", "clipboard.copy.completed", correlationId,
                new Dictionary<string, object?> { ["content_kind"] = command.Kind });
            return new WindowsCommandResult(true);
        }

        return DispatchPasteInput(command, correlationId, pasteKey);
    }

    private WindowsCommandResult DispatchPasteInput(
        ClipboardPastePayload command,
        Guid correlationId,
        ClipboardPasteKey pasteKey)
    {
        var input = new ElevatedPasteInput(
            command.TargetWindowHandle, command.TargetFocusWindowHandle, correlationId, pasteKey);
        if (elevatedInput?.TryPasteInput(input) is { } elevatedResult)
        {
            Log(elevatedResult.Success ? "info" : "error", "paste.elevated_result", correlationId,
                new Dictionary<string, object?> { ["success"] = elevatedResult.Success,
                    ["error"] = elevatedResult.Error });
            return elevatedResult;
        }
        return ExecuteInput(input);
    }

    private void LogClipboardWriteAttempts(Guid correlationId, ClipboardWriteResult clipboardWrite)
    {
        foreach (var attempt in clipboardWrite.Attempts)
        {
            Log(attempt.Success ? "info" : "warning", "paste.clipboard_write_attempt",
                correlationId, new Dictionary<string, object?>
                {
                    ["attempt"] = attempt.Attempt,
                    ["success"] = attempt.Success,
                    ["hresult"] = $"0x{attempt.HResult:X8}",
                    ["error"] = attempt.Error
                });
        }
    }

    private WindowsCommandResult FailClipboardWrite(
        Guid correlationId,
        uint clipboardBefore,
        ClipboardWriteResult clipboardWrite)
    {
        Log("error", "paste.clipboard_write", correlationId, new Dictionary<string, object?>()
        {
            ["success"] = false,
            ["sequence_before"] = clipboardBefore,
            ["sequence_after"] = operations.GetClipboardSequenceNumber(),
            ["error"] = clipboardWrite.Error
        });
        return Fail(
            correlationId,
            "paste.failed",
            clipboardWrite.Error ?? "Could not write the Windows clipboard.");
    }

    internal WindowsCommandResult ExecuteInput(ElevatedPasteInput command)
    {
        var correlationId = command.CorrelationId;
        if (command.TargetWindowHandle == 0 || !operations.IsWindow(command.TargetWindowHandle))
            return Fail(correlationId, "paste.target_invalid", "The target window no longer exists.");

        // Release held invocation modifiers (e.g. Alt during Alt+Click) before activating
        // the target window so its menu loop never observes the initial Alt release.
        var preRelease = operations.PrepareActivationModifiers();
        if (preRelease.InitiallyPressed.Count > 0)
        {
            Log(preRelease.Success ? "info" : "warning", "paste.pre_activation_modifier_release", correlationId,
                new Dictionary<string, object?>
                {
                    ["success"] = preRelease.Success,
                    ["initially_pressed"] = preRelease.InitiallyPressed.Select(KeyName).ToArray(),
                    ["finally_pressed"] = preRelease.FinallyPressed.Select(KeyName).ToArray(),
                    ["attempts"] = preRelease.Attempts
                });
            foreach (var step in preRelease.InputSteps)
            {
                Log(step.Sent == 1 ? "info" : "error", "paste.pre_activation_modifier_input_step", correlationId,
                    InputStepFields(step, WindowsPlatformAdapter.NativeInputSize));
            }
        }

        var targetReady = false;
        for (var attempt = 0; attempt < ActivationAttempts; attempt++)
        {
            var before = operations.CaptureWindowState(command.TargetWindowHandle);
            var activated = operations.TryActivateWindow(
                command.TargetWindowHandle,
                command.TargetFocusWindowHandle);
            var after = operations.CaptureWindowState(command.TargetWindowHandle);
            targetReady = activated &&
                operations.IsForegroundWindowForTarget(command.TargetWindowHandle);
            Log(targetReady ? "info" : "warning", "paste.activation_attempt", correlationId,
                new Dictionary<string, object?>()
                {
                    ["attempt"] = attempt + 1,
                    ["activated"] = activated,
                    ["target_ready"] = targetReady,
                    ["before"] = before,
                    ["after"] = after
                });
            if (targetReady)
            {
                break;
            }
            operations.Delay(25 + attempt * 20);
        }

        var pasteTarget = command.TargetFocusWindowHandle != 0 &&
            operations.IsWindow(command.TargetFocusWindowHandle)
                ? command.TargetFocusWindowHandle
                : command.TargetWindowHandle;
        if (!targetReady)
        {
            var post = operations.PostPaste(pasteTarget);
            Log("error", "paste.wm_paste_fallback", correlationId,
                new Dictionary<string, object?>()
                {
                    ["reason"] = "target_activation_failed",
                    ["target_window"] = Hex(pasteTarget),
                    ["posted"] = post.Posted,
                    ["win32_error"] = post.Win32Error,
                    ["error"] = post.Error
                });
            return UnconfirmedFallback(
                correlationId,
                "Could not restore the target window",
                post.Posted,
                post.Error);
        }

        operations.Delay(40);
        var modifierResult = operations.ReleaseActivationModifiers();
        Log(modifierResult.Success ? "info" : "error", "paste.modifier_release", correlationId,
            new Dictionary<string, object?>
            {
                ["success"] = modifierResult.Success,
                ["initially_pressed"] = modifierResult.InitiallyPressed.Select(KeyName).ToArray(),
                ["finally_pressed"] = modifierResult.FinallyPressed.Select(KeyName).ToArray(),
                ["attempts"] = modifierResult.Attempts
            });
        foreach (var step in modifierResult.InputSteps)
        {
            Log(step.Sent == 1 ? "info" : "error", "paste.modifier_input_step", correlationId,
                InputStepFields(step, WindowsPlatformAdapter.NativeInputSize));
        }
        if (!modifierResult.Success)
        {
            var post = operations.PostPaste(pasteTarget);
            Log("error", "paste.wm_paste_fallback", correlationId,
                new Dictionary<string, object?>()
                {
                    ["reason"] = "modifiers_remained_pressed",
                    ["target_window"] = Hex(pasteTarget),
                    ["posted"] = post.Posted,
                    ["win32_error"] = post.Win32Error,
                    ["error"] = post.Error
                });
            return UnconfirmedFallback(
                correlationId,
                "Activation modifiers remained pressed",
                post.Posted,
                post.Error);
        }

        if (!operations.IsForegroundWindowForTarget(command.TargetWindowHandle))
            return Fail(correlationId, "paste.foreground_changed", "The target window is no longer in the foreground.");

        var shortcut = operations.SendPasteShortcut(command.PasteKey);
        foreach (var step in shortcut.Steps)
        {
            Log(step.Sent == 1 ? "info" : "error", "paste.send_input_step", correlationId,
                InputStepFields(step, shortcut.InputStructSize));
        }
        if (shortcut.Sent == PasteInputCount)
        {
            Log("info", "paste.completed", correlationId, new Dictionary<string, object?>()
            {
                ["method"] = "send_input",
                ["paste_key"] = ClipboardPasteKeyResolver.DiagnosticName(command.PasteKey),
                ["sent"] = shortcut.Sent
            });
            return new WindowsCommandResult(true);
        }

        var inputPost = operations.PostPaste(pasteTarget);
        var firstInputError = shortcut.Steps.FirstOrDefault(step => step.Sent == 0)?.Win32Error ?? 0;
        Log("error", "paste.wm_paste_fallback", correlationId,
            new Dictionary<string, object?>()
            {
                ["reason"] = "send_input_incomplete",
                ["target_window"] = Hex(pasteTarget),
                ["posted"] = inputPost.Posted,
                ["win32_error"] = inputPost.Win32Error,
                ["error"] = inputPost.Error,
                ["sent"] = shortcut.Sent,
                ["expected"] = PasteInputCount
            });
        return UnconfirmedFallback(
            correlationId,
            $"SendInput accepted {shortcut.Sent}/{PasteInputCount} events (Win32={firstInputError})",
            inputPost.Posted,
            inputPost.Error);
    }

    private WindowsCommandResult UnconfirmedFallback(
        Guid correlationId,
        string reason,
        bool posted,
        string? postError) =>
        Fail(
            correlationId,
            "paste.failed",
            posted
                ? $"{reason}; WM_PASTE was dispatched but the paste could not be confirmed."
                : $"{reason}; WM_PASTE failed: {postError}");

    private WindowsCommandResult Fail(Guid correlationId, string eventName, string error)
    {
        Log("error", eventName, correlationId,
            new Dictionary<string, object?> { ["error"] = error });
        return new WindowsCommandResult(false, error);
    }

    private void Log(
        string level,
        string eventName,
        Guid correlationId,
        IReadOnlyDictionary<string, object?> fields) =>
        _log.Write(level, eventName, correlationId == default ? null : correlationId, fields);

    private static string Hex(long windowHandle) => $"0x{windowHandle:X}";

    private static string KeyName(ushort key) => $"VK_0x{key:X2}";

    private static IReadOnlyDictionary<string, object?> InputStepFields(
        KeyboardInputStep step,
        int inputStructSize) =>
        new Dictionary<string, object?>
        {
            ["step"] = step.Name,
            ["virtual_key"] = $"0x{step.VirtualKey:X2}",
            ["flags"] = $"0x{step.Flags:X8}",
            ["sent"] = step.Sent,
            ["win32_error"] = step.Win32Error,
            ["win32_message"] = step.Win32Error == 0
                ? null
                : new Win32Exception(step.Win32Error).Message,
            ["input_struct_size"] = inputStructSize
        };
}
