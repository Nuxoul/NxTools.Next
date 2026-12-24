using System.Text.Json;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;

namespace NxTools.PlatformHost.Tests;

internal static class ClipboardGroup2Tests
{
    public static Task PasteKeyResolvesTerminalsConflictsAndSendsShiftInsert()
    {
        if (ClipboardPasteKeyResolver.Resolve(ClipboardPasteKeyMode.Auto, "putty.exe", false, false) != ClipboardPasteKey.ShiftInsert)
            throw new InvalidOperationException("Auto mode must pick Shift+Insert for PuTTY.");
        if (ClipboardPasteKeyResolver.Resolve(ClipboardPasteKeyMode.Auto, @"C:\Apps\MobaXterm.EXE", false, false) != ClipboardPasteKey.ShiftInsert)
            throw new InvalidOperationException("Auto mode must normalize full path and .exe stem.");
        if (ClipboardPasteKeyResolver.Resolve(ClipboardPasteKeyMode.Auto, "notepad.exe", false, false) != ClipboardPasteKey.CtrlV)
            throw new InvalidOperationException("Auto mode must pick Ctrl+V for ordinary apps.");
        if (ClipboardPasteKeyResolver.Resolve(ClipboardPasteKeyMode.Auto, "notepad.exe", ctrlVConflict: true, shiftInsertConflict: false) != ClipboardPasteKey.ShiftInsert)
            throw new InvalidOperationException("Auto mode must switch to Shift+Insert when Ctrl+V conflicts with a registered hotkey.");
        if (ClipboardPasteKeyResolver.Resolve(ClipboardPasteKeyMode.Auto, "putty.exe", ctrlVConflict: false, shiftInsertConflict: true) != ClipboardPasteKey.CtrlV)
            throw new InvalidOperationException("Auto mode must fall back to Ctrl+V when Shift+Insert conflicts.");
        if (ClipboardPasteKeyResolver.Resolve(ClipboardPasteKeyMode.CtrlV, "putty.exe", true, false) != ClipboardPasteKey.CtrlV)
            throw new InvalidOperationException("Explicit CtrlV mode must override terminal detection.");

        var batches = new List<IReadOnlyList<KeyboardInputSpec>>();
        var result = ActivationModifierReleaser.SendPasteShortcut(
            vk => vk == ActivationModifierReleaser.VkLControl,
            specs =>
            {
                batches.Add(specs.ToArray());
                return specs.Select(spec => new KeyboardInputStep(spec.Name, spec.VirtualKey, spec.Flags, 1, 0)).ToArray();
            },
            _ => { },
            40,
            ClipboardPasteKey.ShiftInsert);

        if (result.Sent != 4)
            throw new InvalidOperationException($"Expected 4 paste inputs, got {result.Sent}.");
        if (batches.Count != 2)
            throw new InvalidOperationException($"Expected 2 SendInput batches, got {batches.Count}.");
        var press = batches[0];
        if (!press.Any(s => s.VirtualKey == ActivationModifierReleaser.VkLControl && (s.Flags & ActivationModifierReleaser.KeyeventfKeyup) != 0))
            throw new InvalidOperationException("Shift+Insert must release reasserted Ctrl before pressing Shift+Insert.");
        if (press[^2].VirtualKey != ActivationModifierReleaser.VkShift || press[^1].VirtualKey != ActivationModifierReleaser.VkInsert ||
            (press[^1].Flags & ActivationModifierReleaser.KeyeventfExtendedKey) == 0)
            throw new InvalidOperationException("Shift+Insert press batch must end with Shift down + extended Insert down.");
        var release = batches[1];
        if (release.Count != 2 || release[0].VirtualKey != ActivationModifierReleaser.VkInsert || release[1].VirtualKey != ActivationModifierReleaser.VkShift)
            throw new InvalidOperationException("Shift+Insert release batch must release Insert then Shift.");
        return Task.CompletedTask;
    }

    public static Task DoubleTapRecognizerRespectsSideAndCancelsOnInterveningKeys()
    {
        var tracker = new ClipboardDoubleTapTracker();
        tracker.Configure(new ClipboardDoubleTapSpec("control_right", 300), enabled: true);

        // Wrong side must not trigger.
        tracker.OnKeyDown(ClipboardDoubleTapTracker.VkLControl, 100);
        if (tracker.OnKeyUp(ClipboardDoubleTapTracker.VkLControl, 120))
            throw new InvalidOperationException("Left Ctrl must not trigger control_right.");
        tracker.OnKeyDown(ClipboardDoubleTapTracker.VkLControl, 200);
        if (tracker.OnKeyUp(ClipboardDoubleTapTracker.VkLControl, 220))
            throw new InvalidOperationException("Double Left Ctrl must not trigger control_right.");

        // Intervening key cancels the first tap.
        tracker.OnKeyDown(ClipboardDoubleTapTracker.VkRControl, 500);
        if (tracker.OnKeyUp(ClipboardDoubleTapTracker.VkRControl, 520))
            throw new InvalidOperationException("First Right Ctrl release should not trigger.");
        tracker.OnKeyDown(0x43, 560); // 'C'
        tracker.OnKeyDown(ClipboardDoubleTapTracker.VkRControl, 600);
        if (tracker.OnKeyUp(ClipboardDoubleTapTracker.VkRControl, 620))
            throw new InvalidOperationException("Intervening key must cancel first tap.");

        // Clean second release within interval triggers exactly once.
        tracker.OnKeyDown(ClipboardDoubleTapTracker.VkRControl, 750);
        if (!tracker.OnKeyUp(ClipboardDoubleTapTracker.VkRControl, 780))
            throw new InvalidOperationException("Clean second Right Ctrl release within 300ms must trigger.");

        // Timeout beyond interval resets.
        tracker.OnKeyDown(ClipboardDoubleTapTracker.VkRControl, 1500);
        if (tracker.OnKeyUp(ClipboardDoubleTapTracker.VkRControl, 1520))
            throw new InvalidOperationException("First release after trigger must not trigger.");
        tracker.OnKeyDown(ClipboardDoubleTapTracker.VkRControl, 2000);
        if (tracker.OnKeyUp(ClipboardDoubleTapTracker.VkRControl, 2020))
            throw new InvalidOperationException("Release beyond interval must not trigger.");
        return Task.CompletedTask;
    }

    public static Task MiddleMouseTrackerEnforcesModifierAndHoldThreshold()
    {
        var tracker = new ClipboardMiddleMouseTracker();
        tracker.Configure(new ClipboardMiddleMouseSpec("alt", 200), enabled: true);

        // Missing modifier never triggers.
        if (tracker.Sample(true, false, false, false, false, 1000))
            throw new InvalidOperationException("Missing Alt must not trigger.");
        if (tracker.Sample(true, false, false, false, false, 1300))
            throw new InvalidOperationException("Holding without Alt must not trigger.");

        // Matching modifier triggers once past threshold.
        if (tracker.Sample(true, false, true, false, false, 2000))
            throw new InvalidOperationException("Initial sample must not trigger immediately.");
        if (tracker.Sample(true, false, true, false, false, 2150))
            throw new InvalidOperationException("Sample before 200ms must not trigger.");
        if (!tracker.Sample(true, false, true, false, false, 2200))
            throw new InvalidOperationException("Sample at 200ms must trigger.");
        if (tracker.Sample(true, false, true, false, false, 2300))
            throw new InvalidOperationException("Continuous hold must not re-fire before release.");

        // Releasing resets for next press.
        _ = tracker.Sample(false, false, true, false, false, 2350);
        _ = tracker.Sample(true, false, true, false, false, 3000);
        if (!tracker.Sample(true, false, true, false, false, 3250))
            throw new InvalidOperationException("Second independent hold must trigger again.");
        return Task.CompletedTask;
    }

    public static Task AppRulesAndQuickPasteSessionTrackStateAndSerialize()
    {
        var rules = new[]
        {
            new ClipboardAppRuleSpec("WeChat.exe", DisableCapture: true, DisableHotkeys: false, DisableEdgeHide: true),
            new ClipboardAppRuleSpec("Game.exe", DisableCapture: false, DisableHotkeys: true, DisableEdgeHide: false)
        };
        var ruleSet = ClipboardAppRuleSet.Create(rules);
        if (ruleSet.IsHotkeysDisabled("wechat.exe"))
            throw new InvalidOperationException("WeChat should still allow hotkeys.");
        if (!ruleSet.IsHotkeysDisabled(@"C:\Games\game.exe"))
            throw new InvalidOperationException("Game.exe must disable hotkeys.");
        var combined = ClipboardCaptureExclusions.Create(
            ClipboardAppRuleSet.CombineCaptureExclusions(["KeePass.exe"], rules));
        if (!combined.Contains("wechat.exe") || combined.Contains("game.exe") || !combined.Contains("keepass.exe"))
            throw new InvalidOperationException("Capture exclusions must merge DisableCapture rules only.");

        var session = new ClipboardQuickPasteSessionTracker();
        session.Configure(0x0001); // Alt
        if (session.OnTriggerHotKey() != "open")
            throw new InvalidOperationException("First trigger must open quick paste.");
        if (session.OnTriggerHotKey() != "step_next")
            throw new InvalidOperationException("Repeat trigger must step next.");
        if (session.OnHookKeyDown(0x26) != "step_previous")
            throw new InvalidOperationException("Up arrow must step previous.");
        if (session.OnHookKeyDown(0x09) != "switch_tab")
            throw new InvalidOperationException("Tab must switch History/Favorites tab.");
        if (session.OnHookKeyUp(ClipboardDoubleTapTracker.VkLMenu, vk => vk == ClipboardDoubleTapTracker.VkLMenu) != "commit")
            throw new InvalidOperationException("Releasing required Alt modifier must commit even while GetAsyncKeyState still reports the releasing key down.");
        if (session.IsActive)
            throw new InvalidOperationException("Session must deactivate after commit.");
        _ = session.OnTriggerHotKey();
        if (session.OnWheel(-60) is not null || session.OnWheel(-60) != "step_next" || session.OnWheel(120) != "step_previous")
            throw new InvalidOperationException("Each full wheel notch must step once.");
        if (session.OnHookKeyUp(ClipboardDoubleTapTracker.VkLMenu, vk => vk == ClipboardDoubleTapTracker.VkLShift) != "commit_image_path")
            throw new InvalidOperationException("Shift held at the release must ask for the image path.");
        _ = session.OnTriggerHotKey();
        if (session.RetireIfReleased(vk => vk == ClipboardDoubleTapTracker.VkLMenu) || !session.RetireIfReleased(_ => false) || session.IsActive)
            throw new InvalidOperationException("A session must end once its modifier is up without a hook release.");

        var queueEnvelope = PlatformEventEnvelopeFactory.Create(new ClipboardQueueHotKeyRequestedEvent(
            "collect_selection",
            new ForegroundContext(11, 22, 33, "notepad.exe", "Untitled"),
            null,
            123456789,
            Guid.NewGuid()));
        var queueJson = JsonSerializer.Serialize(queueEnvelope, JsonDefaults.Options);
        if (!queueJson.Contains("\"clipboard_queue_hot_key_requested\"", StringComparison.Ordinal))
            throw new InvalidOperationException("Queue hotkey event envelope must match Rust snake_case tag clipboard_queue_hot_key_requested.");

        var envelope = PlatformEventEnvelopeFactory.Create(new ClipboardQuickPastePlatformEvent(
            "open",
            new ForegroundContext(11, 22, 33, "notepad.exe", "Untitled"),
            100,
            200,
            96,
            null,
            123456789,
            Guid.NewGuid()));
        var json = JsonSerializer.Serialize(envelope, JsonDefaults.Options);
        if (!json.Contains("clipboard_quick_paste_event", StringComparison.Ordinal))
            throw new InvalidOperationException("Quick paste event envelope must serialize expected event tag.");

        var numberEnvelope = PlatformEventEnvelopeFactory.Create(new ClipboardNumberKeyRequestedEvent(
            2,
            new ForegroundContext(11, 22, 33, "notepad.exe", "Untitled"),
            123456789,
            Guid.NewGuid()));
        var numJson = JsonSerializer.Serialize(numberEnvelope, JsonDefaults.Options);
        if (!numJson.Contains("clipboard_number_key_requested", StringComparison.Ordinal))
            throw new InvalidOperationException("Number key event envelope must serialize expected event tag.");
        return Task.CompletedTask;
    }

    public static Task ImagePasteThreeLayerFallbackCoversFastPathDelayedProbeAndGuards()
    {
        var tempDir = Path.Combine(Path.GetTempPath(), $"nxtools-img-fallback-{Guid.NewGuid():N}", "with space");
        Directory.CreateDirectory(tempDir);
        var imagePath = Path.Combine(tempDir, "shot 1.png");
        File.WriteAllBytes(imagePath, [0x89, 0x50, 0x4E, 0x47]);
        try
        {
            // 1. Classifier covers all three layers and explicit per-app rules.
            var terminalDecision = ClipboardImagePathFallback.Classify(
                ClipboardImagePasteFallbackMode.Auto,
                appRuleForcePath: false,
                new("WindowsTerminal.exe", 10, 0, null, false));
            if (terminalDecision.Kind != ImageFallbackDecisionKind.FastPathTextOnly || !terminalDecision.QuoteForShell)
                throw new InvalidOperationException($"Terminal must use quoted fast path: {terminalDecision}");

            var win32EditDecision = ClipboardImagePathFallback.Classify(
                ClipboardImagePasteFallbackMode.Auto,
                appRuleForcePath: false,
                new("custom.exe", 10, 11, "Edit", false));
            if (win32EditDecision.Kind != ImageFallbackDecisionKind.FastPathTextOnly || win32EditDecision.Reason != "win32_text_control")
                throw new InvalidOperationException($"Win32 Edit class must fast-path: {win32EditDecision}");

            var uiaDecision = ClipboardImagePathFallback.Classify(
                ClipboardImagePasteFallbackMode.Auto,
                appRuleForcePath: false,
                new("chrome.exe", 10, 0, "Chrome_WidgetWin_1", IsChromiumSingleLineEdit: true));
            if (uiaDecision.Kind != ImageFallbackDecisionKind.FastPathTextOnly || uiaDecision.Reason != "uia_single_line_edit")
                throw new InvalidOperationException($"Chromium UIA single-line Edit must fast-path: {uiaDecision}");

            var richBrowserDecision = ClipboardImagePathFallback.Classify(
                ClipboardImagePasteFallbackMode.Auto,
                appRuleForcePath: false,
                new("chrome.exe", 10, 0, "Chrome_WidgetWin_1", IsChromiumSingleLineEdit: false));
            if (richBrowserDecision.Kind != ImageFallbackDecisionKind.DelayedProbe)
                throw new InvalidOperationException($"Rich Chromium target must use delayed probe: {richBrowserDecision}");

            var forcedRuleWhileOff = ClipboardImagePathFallback.Classify(
                ClipboardImagePasteFallbackMode.Off,
                appRuleForcePath: true,
                new("wechat.exe", 10, 0, null, false));
            if (forcedRuleWhileOff.Kind != ImageFallbackDecisionKind.FastPathTextOnly || forcedRuleWhileOff.Reason != "app_rule")
                throw new InvalidOperationException($"Explicit app rule must override global Off mode: {forcedRuleWhileOff}");

            var appRules = ClipboardAppRuleSet.Create([new ClipboardAppRuleSpec("Code.exe", ImagePasteAsPath: true)]);
            if (!appRules.ShouldPasteImageAsPath(@"C:\Program Files\VSCode\Code.exe"))
                throw new InvalidOperationException("App rule set must normalize and match ImagePasteAsPath.");

            // 2. Layer 1 terminal fast path: 0ms single text write with quoted path + marker Data.
            var fastOps = new FakeImageFallbackPasteOperations { ProbeContext = new("wt.exe", 100, 0, null, false) };
            var fastCoord = new WindowsPasteCoordinator(fastOps);
            var fastResult = fastCoord.Execute(
                new ImageClipboardPastePayload(imagePath, 100, 0, true, true, imagePath),
                Guid.NewGuid(),
                ClipboardPasteKey.CtrlV,
                ClipboardImagePasteFallbackMode.Auto,
                appRuleForceImagePath: false,
                targetProcessName: "wt.exe");
            if (!fastResult.Success || fastOps.DelayedProbeWrites != 0 || fastOps.PasteCount != 1)
                throw new InvalidOperationException($"Terminal fast path must paste once without delayed probe: {fastResult}");
            if (fastOps.WrittenPayloads.Single() is not TextClipboardPastePayload fastText ||
                fastText.Text != $"\"{Path.GetFullPath(imagePath)}\"")
                throw new InvalidOperationException($"Expected quoted path payload, got: {fastOps.WrittenPayloads.SingleOrDefault()}");
            if (string.IsNullOrEmpty(fastResult.Data) || !fastResult.Data.Contains("\"terminal_process\"", StringComparison.Ordinal))
                throw new InvalidOperationException($"Expected terminal_process marker data, got: {fastResult.Data}");

            // 3. Layer 2 delayed probe consumed -> single paste, zero fallback text rewrite.
            var consumedOps = new FakeImageFallbackPasteOperations
            {
                ProbeContext = new("wechat.exe", 200, 0, "WeChatMainWndForPC", false),
                DelayedConsumed = true,
            };
            var consumedResult = new WindowsPasteCoordinator(consumedOps).Execute(
                new ImageClipboardPastePayload(imagePath, 200, 0, true, true, imagePath),
                Guid.NewGuid(),
                ClipboardPasteKey.CtrlV,
                ClipboardImagePasteFallbackMode.Auto,
                appRuleForceImagePath: false,
                targetProcessName: "wechat.exe");
            if (!consumedResult.Success || consumedOps.DelayedProbeWrites != 1 || consumedOps.PasteCount != 1 ||
                consumedOps.WrittenPayloads.Count != 0 || consumedResult.Data is not null)
                throw new InvalidOperationException("Consumed delayed image paste must not trigger text fallback.");

            // 4. Layer 2 delayed probe unconsumed -> automatically falls back to path text & re-pastes.
            var unconsumedOps = new FakeImageFallbackPasteOperations
            {
                ProbeContext = new("mystery-app.exe", 300, 0, "MysteryWnd", false),
                DelayedConsumed = false,
            };
            var fallbackResult = new WindowsPasteCoordinator(unconsumedOps).Execute(
                new ImageClipboardPastePayload(imagePath, 300, 0, true, true, imagePath),
                Guid.NewGuid(),
                ClipboardPasteKey.CtrlV,
                ClipboardImagePasteFallbackMode.Auto,
                appRuleForceImagePath: false,
                targetProcessName: "mystery-app.exe");
            if (!fallbackResult.Success || unconsumedOps.DelayedProbeWrites != 1 || unconsumedOps.PasteCount != 2)
                throw new InvalidOperationException("Unconsumed delayed probe must re-paste fallback path.");
            if (unconsumedOps.WrittenPayloads.Single() is not TextClipboardPastePayload fallbackText ||
                fallbackText.Text != Path.GetFullPath(imagePath))
                throw new InvalidOperationException("Unconsumed delayed probe must write unquoted full path.");
            if (string.IsNullOrEmpty(fallbackResult.Data) || !fallbackResult.Data.Contains("\"delayed_unconsumed\"", StringComparison.Ordinal))
                throw new InvalidOperationException($"Expected delayed_unconsumed marker, got: {fallbackResult.Data}");

            // 5. Safety guard: foreground changed during probe window must NOT paste fallback into wrong window,
            //    and restores the original image to the clipboard so a manual paste still works after probe retirement.
            var fgChangedOps = new FakeImageFallbackPasteOperations
            {
                ProbeContext = new("mystery-app.exe", 400, 0, "MysteryWnd", false),
                DelayedConsumed = false,
                DropForegroundOnWait = true,
            };
            var fgResult = new WindowsPasteCoordinator(fgChangedOps).Execute(
                new ImageClipboardPastePayload(imagePath, 400, 0, true, true, imagePath),
                Guid.NewGuid(),
                ClipboardPasteKey.CtrlV,
                ClipboardImagePasteFallbackMode.Auto,
                appRuleForceImagePath: false,
                targetProcessName: "mystery-app.exe");
            if (!fgResult.Success || fgChangedOps.PasteCount != 1 || fgResult.Data is not null ||
                fgChangedOps.WrittenPayloads.SingleOrDefault() is not ImageClipboardPastePayload restoredImage ||
                restoredImage.ImagePath != imagePath)
                throw new InvalidOperationException("Foreground change during probe must skip fallback paste and restore the original image.");

            // 6. Safety guard: external clipboard modification during probe window must skip fallback.
            var seqChangedOps = new FakeImageFallbackPasteOperations
            {
                ProbeContext = new("mystery-app.exe", 500, 0, "MysteryWnd", false),
                DelayedConsumed = false,
                BumpSequenceOnWait = true,
            };
            var seqResult = new WindowsPasteCoordinator(seqChangedOps).Execute(
                new ImageClipboardPastePayload(imagePath, 500, 0, true, true, imagePath),
                Guid.NewGuid(),
                ClipboardPasteKey.CtrlV,
                ClipboardImagePasteFallbackMode.Auto,
                appRuleForceImagePath: false,
                targetProcessName: "mystery-app.exe");
            if (!seqResult.Success || seqChangedOps.PasteCount != 1 || seqChangedOps.WrittenPayloads.Count != 0 || seqResult.Data is not null)
                throw new InvalidOperationException("Clipboard sequence change during probe must skip fallback paste.");

            // 7. CopyOnly never triggers image-to-path fallback even for terminals.
            var copyOnlyOps = new FakeImageFallbackPasteOperations { ProbeContext = new("wt.exe", 600, 0, null, false) };
            var copyResult = new WindowsPasteCoordinator(copyOnlyOps).Execute(
                new ImageClipboardPastePayload(imagePath, 600, 0, true, PasteAfterWrite: false, imagePath),
                Guid.NewGuid(),
                ClipboardPasteKey.CtrlV,
                ClipboardImagePasteFallbackMode.Auto,
                appRuleForceImagePath: true,
                targetProcessName: "wt.exe");
            if (!copyResult.Success || copyOnlyOps.PasteCount != 0 || copyOnlyOps.WrittenPayloads.Single() is not ImageClipboardPastePayload)
                throw new InvalidOperationException("CopyOnly must keep original image formats without fallback.");
        }
        finally
        {
            try { Directory.Delete(Path.GetDirectoryName(tempDir)!, recursive: true); } catch { }
        }
        return Task.CompletedTask;
    }

    private sealed class FakeImageFallbackPasteOperations : IWindowsPasteOperations
    {
        public ImageTargetProbeContext ProbeContext { get; set; } = new("", 1, 0, null, false);
        public bool DelayedConsumed { get; set; }
        public bool DropForegroundOnWait { get; set; }
        public bool BumpSequenceOnWait { get; set; }
        public bool ForegroundActive { get; set; } = true;
        public uint Sequence { get; set; } = 10;
        public int DelayedProbeWrites { get; private set; }
        public int PasteCount { get; private set; }
        public List<ClipboardPastePayload> WrittenPayloads { get; } = [];

        public bool IsWindow(long windowHandle) => windowHandle != 0;
        public uint GetClipboardSequenceNumber() => Sequence;

        public ClipboardWriteResult WriteClipboard(ClipboardPastePayload payload)
        {
            WrittenPayloads.Add(payload);
            Sequence++;
            return new(true, null, [new(1, true, 0, null)]);
        }

        public ImageTargetProbeContext ProbeImagePasteTarget(long targetWindowHandle, long targetFocusWindowHandle, string targetProcessName) =>
            ProbeContext;

        public ClipboardWriteResult WriteClipboardDelayedProbe(ClipboardPastePayload payload, out IDisposable? probeHandle)
        {
            DelayedProbeWrites++;
            Sequence++;
            probeHandle = new DummyDisposable();
            return new(true, null, [new(1, true, 0, null)]);
        }

        public bool WaitForDelayedImageConsumption(IDisposable probeHandle, int timeoutMs)
        {
            if (DropForegroundOnWait) ForegroundActive = false;
            if (BumpSequenceOnWait) Sequence++;
            return DelayedConsumed;
        }

        public void ClearDelayedImageProbe(IDisposable probeHandle) => probeHandle.Dispose();

        public PasteWindowSnapshot CaptureWindowState(long targetWindowHandle) =>
            new(targetWindowHandle, targetWindowHandle, targetWindowHandle, 1, 2, 2, 10, 10);

        public bool TryActivateWindow(long targetWindowHandle, long focusWindowHandle) => true;
        public bool IsForegroundWindowForTarget(long targetWindowHandle) => ForegroundActive;
        public ModifierReleaseResult ReleaseActivationModifiers() => new(true, [], [], 0, []);

        public PasteShortcutResult SendPasteShortcut()
        {
            PasteCount++;
            return new(4, 40, [
                new("ctrl_down", 0x11, 0, 1, 0),
                new("v_down", 0x56, 0, 1, 0),
                new("v_up", 0x56, 2, 1, 0),
                new("ctrl_up", 0x11, 2, 1, 0),
            ]);
        }

        public PostPasteResult PostPaste(long targetWindowHandle) => new(true, 0, null);
        public void Delay(int milliseconds) { }

        private sealed class DummyDisposable : IDisposable
        {
            public void Dispose() { }
        }
    }
}
