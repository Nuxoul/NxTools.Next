using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;
using NxTools.PlatformHost.Windows.SelectionDot;

namespace NxTools.PlatformHost.Tests;

internal static class SelectionDotTests
{
    private sealed class NullPlatformLog : IPlatformLog
    {
        public void Write(string level, string eventName, Guid? correlationId = null, IReadOnlyDictionary<string, object?>? fields = null) { }
    }

    private sealed class FakeClipboardFallback : ISelectionClipboardFallback
    {
        public bool ModifiersHeld { get; set; }
        public long ForegroundWindow { get; set; } = 100;
        public uint Sequence { get; set; } = 10;
        public ClipboardSnapshot InitialSnapshot { get; set; } = new(true, "previous clipboard", null, null);
        public string? SyntheticCopiedText { get; set; } = "copied by fallback";
        public bool ForceClipboardSequenceBump { get; set; }
        public bool SendCtrlCCalled { get; private set; }
        public int SendCtrlCCount { get; private set; }
        public bool SuppressionEntered { get; private set; }
        public bool SuppressionExited { get; private set; }
        public ClipboardSnapshot? RestoredSnapshot { get; private set; }

        public bool HasModifiersHeld() => ModifiersHeld;
        public long GetForegroundWindowHandle() => ForegroundWindow;
        public uint GetClipboardSequenceNumber() => Sequence;

        public IDisposable BeginCaptureSuppression(Func<uint> getPostSequence)
        {
            SuppressionEntered = true;
            return new CallbackDisposable(() =>
            {
                _ = getPostSequence();
                SuppressionExited = true;
            });
        }

        public ClipboardSnapshot SnapshotClipboard() => InitialSnapshot;

        public bool SendSyntheticCtrlC()
        {
            SendCtrlCCalled = true;
            SendCtrlCCount++;
            if (SyntheticCopiedText is not null || ForceClipboardSequenceBump)
            {
                Sequence++;
            }
            return true;
        }

        public string? ReadClipboardUnicodeText() => SyntheticCopiedText;

        public void RestoreClipboard(ClipboardSnapshot snapshot)
        {
            RestoredSnapshot = snapshot;
            Sequence++;
        }

        public void Sleep(int milliseconds) { }

        private sealed class CallbackDisposable(Action onDispose) : IDisposable
        {
            public void Dispose() => onDispose();
        }
    }

    public static Task StrictWireAndNativeActionValidation()
    {
        var validConfigure = ProtocolEnvelope.Create("platform_command", new
        {
            Command = SelectionDotContract.Command,
            Data = new
            {
                Action = "configure",
                Enabled = true,
                TriggerOnDrag = true,
                TriggerOnDoubleClick = false,
                TriggerModifier = "alt",
                ClipboardFallbackEnabled = true,
                SuppressInFullscreen = true,
                ProcessFilterMode = "whitelist",
                ExcludedProcesses = new[] { @"C:\Windows\Notepad.EXE", "Code" },
                SummonHotkeyModifiers = new[] { "alt" },
                SummonHotkeyKey = "Q",
                SummonHotkeyDisplay = "Alt+Q",
                DotWindowHandle = 42L,
                SurfaceActive = true
            }
        });
        if (!SelectionDotContract.TryParseCommand(
                validConfigure, out var action, out var configure, out _, out _, out _, out _, out var err) ||
            action != "configure" || configure is null || err is not null ||
            configure.TriggerModifier != "alt" ||
            configure.ProcessFilterMode != "whitelist" ||
            configure.SummonHotkeyKey != "Q")
        {
            throw new InvalidOperationException("Expected valid configure payload to parse.");
        }
        if (configure.ExcludedProcesses.Length != 2 ||
            configure.ExcludedProcesses[0] != "notepad" ||
            configure.ExcludedProcesses[1] != "code")
        {
            throw new InvalidOperationException("Excluded processes were not normalized.");
        }

        var unknownField = ProtocolEnvelope.Create("platform_command", new
        {
            Command = SelectionDotContract.Command,
            Data = new
            {
                Action = "configure",
                Enabled = true,
                TriggerOnDrag = true,
                TriggerOnDoubleClick = true,
                ClipboardFallbackEnabled = true,
                SuppressInFullscreen = true,
                Unexpected = 123
            }
        });
        if (SelectionDotContract.TryParseCommand(unknownField, out _, out _, out _, out _, out _, out _, out _))
        {
            throw new InvalidOperationException("Unknown field must be rejected.");
        }

        var invalidUrl = ProtocolEnvelope.Create("platform_command", new
        {
            Command = SelectionDotContract.Command,
            Data = new
            {
                Action = "open_browser_url",
                Url = "file:///C:/Windows/win.ini"
            }
        });
        if (SelectionDotContract.TryParseCommand(invalidUrl, out _, out _, out _, out _, out _, out _, out _))
        {
            throw new InvalidOperationException("Non-HTTP(S) URL must be rejected for open_browser_url.");
        }

        // Registry path normalization
        if (!SelectionDotNativeActions.TryNormalizeRegistryPath(@"HKCU\Software\NxTools\", out var norm1) ||
            norm1 != @"Computer\HKEY_CURRENT_USER\Software\NxTools")
        {
            throw new InvalidOperationException($"Unexpected registry normalization: {norm1}");
        }
        if (!SelectionDotNativeActions.TryNormalizeRegistryPath(@"计算机\HKEY_LOCAL_MACHINE\SYSTEM", out var norm2) ||
            norm2 != @"Computer\HKEY_LOCAL_MACHINE\SYSTEM")
        {
            throw new InvalidOperationException($"Unexpected Chinese prefix normalization: {norm2}");
        }
        if (SelectionDotNativeActions.TryNormalizeRegistryPath(@"C:\Windows\System32", out _))
        {
            throw new InvalidOperationException("Ordinary filesystem path must not normalize as registry key.");
        }

        // Injected regedit & browser launchers (zero live OS mutation)
        string? writtenLastKey = null;
        var regeditLaunched = false;
        var regResult = SelectionDotNativeActions.OpenRegistryPath(
            @"HKCU\AppEvents",
            key => writtenLastKey = key,
            () => regeditLaunched = true);
        if (!regResult.Success || writtenLastKey != @"Computer\HKEY_CURRENT_USER\AppEvents" || !regeditLaunched)
        {
            throw new InvalidOperationException("Registry launcher did not write normalized LastKey and launch regedit.");
        }

        var badBrowserResult = SelectionDotNativeActions.OpenBrowserUrl("https://example.com", "relative.exe", (_, _) => new(true));
        if (badBrowserResult.Success)
        {
            throw new InvalidOperationException("Relative custom browser path must be rejected.");
        }
        return Task.CompletedTask;
    }

    public static Task TwoTierCaptureAnchorPriorityAndTerminalExclusion()
    {
        var log = new NullPlatformLog();
        var ctx = new SelectionCaptureContext(100, 101, 2000, "chrome", 500, 300);

        // 1. UIA hit skips clipboard fallback and uses UIA bounding rect (Right, Bottom)
        var fake1 = new FakeClipboardFallback();
        var cap1 = new SelectionDotTextCapture(
            (_, _) => new UiaProbeOutcome(UiaProbeStatus.Success, "hello world", new NativeUiaRect(100, 200, 80, 20)),
            _ => (999, 999),
            fake1,
            log);
        var r1 = cap1.Capture(ctx, allowClipboardFallback: true, Guid.NewGuid(), CancellationToken.None);
        if (!r1.Succeeded || r1.CaptureSource != "uia" || fake1.SendCtrlCCalled ||
            r1.AnchorX != 180 || r1.AnchorY != 220 || r1.AnchorSource != "uia_selection_rect")
        {
            throw new InvalidOperationException($"UIA capture/anchor mismatch: {r1}");
        }

        // 2. UIA confirmed empty or password must NEVER invoke Ctrl+C fallback
        var fakeEmpty = new FakeClipboardFallback();
        var capEmpty = new SelectionDotTextCapture(
            (_, _) => new UiaProbeOutcome(UiaProbeStatus.Empty),
            _ => null,
            fakeEmpty,
            log);
        var rEmpty = capEmpty.Capture(ctx, allowClipboardFallback: true, Guid.NewGuid(), CancellationToken.None);
        if (rEmpty.Succeeded || fakeEmpty.SendCtrlCCalled)
        {
            throw new InvalidOperationException("Empty UIA result must not trigger clipboard fallback.");
        }

        var fakePwd = new FakeClipboardFallback();
        var capPwd = new SelectionDotTextCapture(
            (_, _) => new UiaProbeOutcome(UiaProbeStatus.Password),
            _ => null,
            fakePwd,
            log);
        var rPwd = capPwd.Capture(ctx, allowClipboardFallback: true, Guid.NewGuid(), CancellationToken.None);
        if (rPwd.Succeeded || fakePwd.SendCtrlCCalled)
        {
            throw new InvalidOperationException("Password control must never trigger clipboard fallback.");
        }

        // 3. UIA unsupported on non-terminal invokes suppressed Ctrl+C, restores clipboard, and falls back to Caret -> Cursor
        var fakeFb = new FakeClipboardFallback();
        var capFb = new SelectionDotTextCapture(
            (_, _) => new UiaProbeOutcome(UiaProbeStatus.Unsupported),
            _ => (420, 260),
            fakeFb,
            log);
        var rFb = capFb.Capture(ctx, allowClipboardFallback: true, Guid.NewGuid(), CancellationToken.None);
        if (!rFb.Succeeded || rFb.CaptureSource != "clipboard_fallback" || rFb.Text != "copied by fallback" ||
            !fakeFb.SuppressionEntered || !fakeFb.SuppressionExited ||
            fakeFb.RestoredSnapshot?.Text != "previous clipboard" ||
            rFb.AnchorX != 420 || rFb.AnchorY != 260 || rFb.AnchorSource != "caret_rect")
        {
            throw new InvalidOperationException($"Clipboard fallback/caret mismatch: {rFb}");
        }

        // 4. Cursor fallback when neither UIA rect nor caret exists
        var fakeCursor = new FakeClipboardFallback();
        var capCursor = new SelectionDotTextCapture(
            (_, _) => new UiaProbeOutcome(UiaProbeStatus.Unsupported),
            _ => null,
            fakeCursor,
            log);
        var rCursor = capCursor.Capture(ctx, allowClipboardFallback: true, Guid.NewGuid(), CancellationToken.None);
        if (!rCursor.Succeeded || rCursor.AnchorX != 500 || rCursor.AnchorY != 300 || rCursor.AnchorSource != "cursor_release")
        {
            throw new InvalidOperationException($"Cursor anchor fallback mismatch: {rCursor}");
        }

        // 5. Terminal process hard-excludes Ctrl+C fallback even when enabled
        var fakeTerm = new FakeClipboardFallback();
        var capTerm = new SelectionDotTextCapture(
            (_, _) => new UiaProbeOutcome(UiaProbeStatus.Unsupported),
            _ => null,
            fakeTerm,
            log);
        var termCtx = ctx with { ProcessName = "WindowsTerminal.exe" };
        var rTerm = capTerm.Capture(termCtx, allowClipboardFallback: true, Guid.NewGuid(), CancellationToken.None);
        if (rTerm.Succeeded || fakeTerm.SendCtrlCCalled || rTerm.Reason != "terminal_excluded")
        {
            throw new InvalidOperationException("Terminal process must never receive synthetic Ctrl+C.");
        }

        // 6. Disabled fallback stops cleanly on UIA unsupported
        var fakeOff = new FakeClipboardFallback();
        var capOff = new SelectionDotTextCapture(
            (_, _) => new UiaProbeOutcome(UiaProbeStatus.Unsupported),
            _ => null,
            fakeOff,
            log);
        var rOff = capOff.Capture(ctx, allowClipboardFallback: false, Guid.NewGuid(), CancellationToken.None);
        if (rOff.Succeeded || fakeOff.SendCtrlCCalled)
        {
            throw new InvalidOperationException("Disabled clipboard fallback must not send Ctrl+C.");
        }

        // 7. Non-text cursor (e.g. panning image / dragging UI) must NEVER trigger synthetic Ctrl+C
        var fakeArrow = new FakeClipboardFallback();
        var capArrow = new SelectionDotTextCapture(
            (_, _) => new UiaProbeOutcome(UiaProbeStatus.Unsupported),
            _ => null,
            fakeArrow,
            log);
        var arrowCtx = ctx with { HasTextSelectionCursor = false };
        var rArrow = capArrow.Capture(arrowCtx, allowClipboardFallback: true, Guid.NewGuid(), CancellationToken.None);
        if (rArrow.Succeeded || fakeArrow.SendCtrlCCalled || rArrow.Reason != "non_text_cursor")
        {
            throw new InvalidOperationException($"Non-text cursor must not trigger Ctrl+C: {rArrow}");
        }

        // 8. Dedicated image viewer windows (QQ 图片查看器 / WeChat ImagePreviewWnd) must NEVER trigger synthetic Ctrl+C
        var fakeQqImage = new FakeClipboardFallback();
        var capQqImage = new SelectionDotTextCapture(
            (_, _) => new UiaProbeOutcome(UiaProbeStatus.Unsupported),
            _ => null,
            fakeQqImage,
            log);
        var qqImageCtx = ctx with { ProcessName = "qq", WindowTitle = "图片查看器", HasTextSelectionCursor = true };
        var rQqImage = capQqImage.Capture(qqImageCtx, allowClipboardFallback: true, Guid.NewGuid(), CancellationToken.None);
        if (rQqImage.Succeeded || fakeQqImage.SendCtrlCCalled || rQqImage.Reason != "non_text_viewer_window")
        {
            throw new InvalidOperationException($"QQ image viewer must never receive synthetic Ctrl+C: {rQqImage}");
        }
        if (!SelectionDotTextCapture.IsNonTextViewerWindow("ImagePreviewWnd", string.Empty))
        {
            throw new InvalidOperationException("WeChat ImagePreviewWnd must be classified as non-text viewer.");
        }

        // 9. Non-text UIA control types (Image / Button) skip Ctrl+C, while ListItem (chat bubbles) stays allowed
        var fakeImgCtrl = new FakeClipboardFallback();
        var capImgCtrl = new SelectionDotTextCapture(
            (_, _) => new UiaProbeOutcome(UiaProbeStatus.NonTextControl),
            _ => null,
            fakeImgCtrl,
            log);
        var rImgCtrl = capImgCtrl.Capture(ctx, allowClipboardFallback: true, Guid.NewGuid(), CancellationToken.None);
        if (rImgCtrl.Succeeded || fakeImgCtrl.SendCtrlCCalled || rImgCtrl.Reason != "non_text_control" ||
            !SelectionDotTextCapture.IsNonTextControlType(50006) ||
            SelectionDotTextCapture.IsNonTextControlType(50007))
        {
            throw new InvalidOperationException($"Non-text UIA control rules violated: {rImgCtrl}");
        }

        // 10. Non-text processes (explorer / photos / QQKit media viewer) skip Ctrl+C fallback
        var fakeExplorer = new FakeClipboardFallback();
        var capExplorer = new SelectionDotTextCapture(
            (_, _) => new UiaProbeOutcome(UiaProbeStatus.Unsupported),
            _ => null,
            fakeExplorer,
            log);
        var rExplorer = capExplorer.Capture(ctx with { ProcessName = "explorer.exe" }, allowClipboardFallback: true, Guid.NewGuid(), CancellationToken.None);
        var rQqKit = capExplorer.Capture(ctx with { ProcessName = "QQKit.exe", WindowClass = "Qt51519QWindowIcon", WindowTitle = "QQKit" }, allowClipboardFallback: true, Guid.NewGuid(), CancellationToken.None);
        if (rExplorer.Succeeded || rQqKit.Succeeded || fakeExplorer.SendCtrlCCalled ||
            rExplorer.Reason != "non_text_process" || rQqKit.Reason != "non_text_process")
        {
            throw new InvalidOperationException($"Explorer/QQKit must not receive synthetic Ctrl+C: explorer={rExplorer}, qqkit={rQqKit}");
        }

        // 11. Non-text Ctrl+C payload (e.g. image copy) restores even previously empty clipboard and cools down HWND
        var fakeCooldown = new FakeClipboardFallback
        {
            InitialSnapshot = new ClipboardSnapshot(true, null, null, null, WasEmpty: true),
            SyntheticCopiedText = null,
            ForceClipboardSequenceBump = true
        };
        var capCooldown = new SelectionDotTextCapture(
            (_, _) => new UiaProbeOutcome(UiaProbeStatus.Unsupported),
            _ => null,
            fakeCooldown,
            log);
        var unknownViewerCtx = ctx with { TargetWindowHandle = 999, ProcessName = "unknownviewer" };
        fakeCooldown.ForegroundWindow = 999;
        var rCd1 = capCooldown.Capture(unknownViewerCtx, allowClipboardFallback: true, Guid.NewGuid(), CancellationToken.None);
        var rCd2 = capCooldown.Capture(unknownViewerCtx, allowClipboardFallback: true, Guid.NewGuid(), CancellationToken.None);
        if (rCd1.Reason != "clipboard_non_text" || rCd2.Reason != "non_text_hwnd_cooldown" ||
            fakeCooldown.SendCtrlCCount != 1 || fakeCooldown.RestoredSnapshot?.WasEmpty != true)
        {
            throw new InvalidOperationException($"Expected empty-clipboard restore + per-HWND non-text cooldown: r1={rCd1}, r2={rCd2}, count={fakeCooldown.SendCtrlCCount}, restored={fakeCooldown.RestoredSnapshot}");
        }

        return Task.CompletedTask;
    }

    public static async Task TriggerStateMachineDismissAndSessionLifecycle()
    {
        var sm = new SelectionDotTriggerStateMachine();

        // Short single click below drag threshold produces nothing
        var (_, d1) = sm.OnLeftButtonDown(100, 100, 1000, insideDotSurface: false, surfaceActive: false);
        var c1 = sm.OnLeftButtonUp(102, 101, 1050, insideDotSurface: false, triggerOnDrag: true, triggerOnDoubleClick: true);
        if (d1 is not null || c1 is not null)
            throw new InvalidOperationException("Single short click should not trigger.");

        // Second click within double-click window triggers double-click candidate
        var _ = sm.OnLeftButtonDown(102, 101, 1180, insideDotSurface: false, surfaceActive: false);
        var c2 = sm.OnLeftButtonUp(103, 102, 1210, insideDotSurface: false, triggerOnDrag: true, triggerOnDoubleClick: true);
        if (c2 is null || !c2.Value.IsDoubleClick)
            throw new InvalidOperationException("Double click should trigger double-click selection candidate.");

        // Drag selection beyond threshold triggers drag candidate and preserves mid-drag text cursor detection
        _ = sm.OnLeftButtonDown(200, 200, 2000, insideDotSurface: false, surfaceActive: false, cursor: PointerCursorClass.ArrowOrHand);
        sm.OnPointerMove(2020, () => PointerCursorClass.IBeam);
        var c3 = sm.OnLeftButtonUp(240, 202, 2120, insideDotSurface: false, triggerOnDrag: true, triggerOnDoubleClick: true, cursor: PointerCursorClass.ArrowOrHand);
        if (c3 is null || c3.Value.IsDoubleClick || !c3.Value.HasTextSelectionCursor)
            throw new InvalidOperationException("Drag beyond threshold should trigger drag selection candidate and retain text cursor observation.");

        // Drag on arrow/hand or custom-themed cursor stays allowed; explicit resize/pan cursor blocks Ctrl+C
        _ = sm.OnLeftButtonDown(200, 200, 2300, insideDotSurface: false, surfaceActive: false, cursor: PointerCursorClass.ArrowOrHand);
        sm.OnPointerMove(2320, () => PointerCursorClass.UnknownOrCustom);
        var cArrow = sm.OnLeftButtonUp(250, 205, 2400, insideDotSurface: false, triggerOnDrag: true, triggerOnDoubleClick: true, cursor: PointerCursorClass.ArrowOrHand);
        if (cArrow is null || !cArrow.Value.HasTextSelectionCursor)
            throw new InvalidOperationException("Arrow/Hand/custom-themed text drag must keep HasTextSelectionCursor=true.");

        _ = sm.OnLeftButtonDown(200, 200, 2500, insideDotSurface: false, surfaceActive: false, cursor: PointerCursorClass.ArrowOrHand);
        sm.OnPointerMove(2520, () => PointerCursorClass.NonSelectableDrag);
        var c4 = sm.OnLeftButtonUp(260, 240, 2620, insideDotSurface: false, triggerOnDrag: true, triggerOnDoubleClick: true, cursor: PointerCursorClass.NonSelectableDrag);
        if (c4 is null || c4.Value.HasTextSelectionCursor)
            throw new InvalidOperationException("Pan/resize drag without I-beam cursor must set HasTextSelectionCursor=false.");

        if (!SelectionDotTriggerStateMachine.IsModifierOnlyKey(0x11) || SelectionDotTriggerStateMachine.IsModifierOnlyKey(0x1B))
            throw new InvalidOperationException("Modifier-only key filter mismatch.");

        // Click inside active dot surface must NOT dismiss; outside click & wheel MUST dismiss
        var (_, insideDismiss) = sm.OnLeftButtonDown(10, 10, 3000, insideDotSurface: true, surfaceActive: true);
        var (_, outsideDismiss) = sm.OnLeftButtonDown(500, 500, 3100, insideDotSurface: false, surfaceActive: true);
        var wheelDismiss = sm.OnOtherButtonOrWheel(insideDotSurface: false, surfaceActive: true, isWheel: true);
        if (insideDismiss is not null || outsideDismiss != "outside_pointer" || wheelDismiss != "wheel")
            throw new InvalidOperationException("Surface dismiss rules violated.");

        // Non-client chrome hit-test filter & blacklist/whitelist filter & trigger modifier
        if (!SelectionDotHookMonitor.IsNonClientHitTestCode(2 /* HTCAPTION */) ||
            !SelectionDotHookMonitor.IsNonClientHitTestCode(7 /* HTVSCROLL */) ||
            SelectionDotHookMonitor.IsNonClientHitTestCode(1 /* HTCLIENT */))
        {
            throw new InvalidOperationException("Non-client hit-test classification incorrect.");
        }
        var filterSet = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { "chrome" };
        if (SelectionDotHookMonitor.IsProcessAllowedByFilter("chrome", "blacklist", filterSet) ||
            !SelectionDotHookMonitor.IsProcessAllowedByFilter("edge", "blacklist", filterSet) ||
            !SelectionDotHookMonitor.IsProcessAllowedByFilter("chrome", "whitelist", filterSet) ||
            SelectionDotHookMonitor.IsProcessAllowedByFilter("edge", "whitelist", filterSet))
        {
            throw new InvalidOperationException("Blacklist/whitelist process filtering violated.");
        }
        _ = sm.OnLeftButtonDown(100, 100, 4000, insideDotSurface: false, surfaceActive: false, requiredModifierHeld: false);
        var modRejected = sm.OnLeftButtonUp(180, 105, 4100, insideDotSurface: false, triggerOnDrag: true, triggerOnDoubleClick: true, requiredModifierHeld: false, hasTriggerModifier: true);
        _ = sm.OnLeftButtonDown(100, 100, 4200, insideDotSurface: false, surfaceActive: false, requiredModifierHeld: true);
        var modAccepted = sm.OnLeftButtonUp(180, 105, 4300, insideDotSurface: false, triggerOnDrag: true, triggerOnDoubleClick: true, requiredModifierHeld: true, hasTriggerModifier: true);
        if (modRejected is not null || modAccepted is null || !modAccepted.Value.WaitForModifierRelease)
        {
            throw new InvalidOperationException("Trigger modifier gating violated.");
        }

        // Session surface generation monotonicity & stop auto-hide
        var prepared = new List<(long Hwnd, bool Visible)>();
        var hidden = new List<long>();
        var log = new NullPlatformLog();
        var capture = new SelectionDotTextCapture(
            (_, _) => new UiaProbeOutcome(UiaProbeStatus.Empty),
            _ => null,
            new FakeClipboardFallback(),
            log);
        await using var session = new SelectionDotSession(
            desktopProcessId: 999,
            textCapture: capture,
            publishEnvelope: _ => true,
            log: log,
            prepareSurface: (hwnd, _, _, _, _, visible) => { prepared.Add((hwnd, visible)); return new(true); },
            hideSurface: hwnd => { hidden.Add(hwnd); return new(true); },
            openRegistry: _ => new(true),
            openBrowser: (_, _) => new(true));

        var showGen2 = ProtocolEnvelope.Create("platform_command", new
        {
            Command = SelectionDotContract.Command,
            Data = new { Action = "prepare_surface", WindowHandle = 777L, X = 10, Y = 20, Width = 24, Height = 24, Visible = true, Generation = 2UL }
        });
        var staleGen1 = ProtocolEnvelope.Create("platform_command", new
        {
            Command = SelectionDotContract.Command,
            Data = new { Action = "prepare_surface", WindowHandle = 777L, X = 0, Y = 0, Width = 24, Height = 24, Visible = false, Generation = 1UL }
        });
        var res2 = await session.DispatchAsync(showGen2, CancellationToken.None);
        var res1 = await session.DispatchAsync(staleGen1, CancellationToken.None);
        if (!res2.Success || !res1.Success || prepared.Count != 1)
            throw new InvalidOperationException("Stale generation prepare_surface should be ignored.");

        session.Stop();
        if (hidden.Count != 1 || hidden[0] != 777L)
            throw new InvalidOperationException("Session Stop() must auto-hide visible selection dot surface.");
    }
}
