using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;
using NxTools.PlatformHost.Windows.MouseGestures;

namespace NxTools.PlatformHost.Tests;

internal static class MouseGestureTests
{
    private sealed class NullPlatformLog : IPlatformLog
    {
        public void Write(
            string level,
            string eventName,
            Guid? correlationId = null,
            IReadOnlyDictionary<string, object?>? fields = null)
        {
        }
    }
    private static MouseGesturePointerTarget Target(
        string processName = "chrome",
        uint pid = 1234,
        bool fullscreen = false,
        uint dpi = 96,
        long hwnd = 0x1001) =>
        new(hwnd, hwnd, pid, processName, dpi, new CursorMonitorSnapshot(1, 0, 0, 1920, 1040, dpi), fullscreen);

    private static MouseGestureConfigureRequest ActiveConfig(
        MouseGestureTriggerButton triggerButton = MouseGestureTriggerButton.Right,
        bool trackTrail = true,
        int thresholdDip = 16,
        int segmentDip = 28,
        bool suppressInFullscreen = true,
        IEnumerable<string>? excluded = null,
        bool recording = false,
        bool paused = false) =>
        new(
            Enabled: true,
            Paused: paused,
            TriggerButton: triggerButton,
            TrackTrail: trackTrail,
            ThresholdDip: thresholdDip,
            SegmentDip: segmentDip,
            SuppressInFullscreen: suppressInFullscreen,
            ExcludedProcesses: new HashSet<string>(excluded ?? Array.Empty<string>(), StringComparer.OrdinalIgnoreCase),
            Recording: recording);

    public static Task ShortRightClickPreservesMenuAndSmallJitterNeverTriggers()
    {
        var sm = new MouseGestureStateMachine(desktopProcessId: 999);
        sm.Configure(ActiveConfig(thresholdDip: 16));

        var down = sm.OnButtonDown(MouseGestureTriggerButton.Right, 500, 500, 0, () => Target());
        Assert(down.Swallow, "enabled non-excluded right-down must enter Pending and swallow");
        Assert(sm.IsPending && !sm.IsActive, "must remain Pending before movement");

        // Small jitter (< 16 px) must not start a gesture.
        var jitter = sm.OnMouseMove(508, 506);
        Assert(!jitter.Swallow && jitter.Event is null, "sub-threshold jitter must emit no event");
        Assert(sm.IsPending && !sm.IsActive, "must remain Pending on small jitter");

        // Release replays synthetic right-click at start coordinates.
        var up = sm.OnButtonUp(MouseGestureTriggerButton.Right, 508, 506, 0);
        Assert(up.Swallow && up.ReplayTriggerClick && up.ReplayButton == MouseGestureTriggerButton.Right,
            "short click must swallow raw up and replay synthetic click");
        Assert(up.ReplayX == 500 && up.ReplayY == 500, "replay preserves origin");
        Assert(up.Event is null, "short click must emit no gesture event");

        // Synthetic replayed down/up with marker must pass through cleanly without recursion.
        var syntheticDown = sm.OnButtonDown(MouseGestureTriggerButton.Right, 500, 500, MouseGestureStateMachine.SyntheticClickMarker, () => Target());
        var syntheticUp = sm.OnButtonUp(MouseGestureTriggerButton.Right, 500, 500, MouseGestureStateMachine.SyntheticClickMarker);
        Assert(!syntheticDown.Swallow && !syntheticUp.Swallow, "marked synthetic click must pass through");

        // Middle-button trigger preserves short middle-click replay too.
        sm.Configure(ActiveConfig(triggerButton: MouseGestureTriggerButton.Middle));
        var midDown = sm.OnButtonDown(MouseGestureTriggerButton.Middle, 300, 300, 0, () => Target());
        var midUp = sm.OnButtonUp(MouseGestureTriggerButton.Middle, 302, 302, 0);
        Assert(midDown.Swallow && midUp.ReplayTriggerClick && midUp.ReplayButton == MouseGestureTriggerButton.Middle,
            "short middle-click replays Middle button");

        SyntheticMouseMoveDoesNotPolluteSubsequentGesture();
        return Task.CompletedTask;
    }

    private static void SyntheticMouseMoveDoesNotPolluteSubsequentGesture()
    {
        const int wmMouseMove = 0x0200;
        const int wmRButtonDown = 0x0204;
        const int wmRButtonUp = 0x0205;
        var events = new List<MouseGestureEventPayload>();
        using var monitor = new MouseGestureHookMonitor(
            desktopProcessId: 999,
            publish: events.Add,
            log: new NullPlatformLog(),
            resolvePointerTarget: (_, _) => Target(),
            isAnyModifierKeyHeld: () => false);
        monitor.ConfigureStateMachineForTest(ActiveConfig(thresholdDip: 16, segmentDip: 28, trackTrail: true));

        var down = monitor.HandleMouseMessage(
            wmRButtonDown,
            new MouseGestureHookMonitor.MsLlHookStruct
            {
                Pt = new MouseGestureHookMonitor.NativePoint { X = 500, Y = 500 },
                DwExtraInfo = 0
            });
        Assert(down.Swallow && monitor.IsGesturePendingOrActiveForTest,
            "new right-down enters Pending");

        // Late synthetic MOUSEEVENTF_MOVE from a prior async short-click replay must pass through untouched.
        var syntheticMove = monitor.HandleMouseMessage(
            wmMouseMove,
            new MouseGestureHookMonitor.MsLlHookStruct
            {
                Pt = new MouseGestureHookMonitor.NativePoint { X = 100, Y = 100 },
                DwExtraInfo = MouseGestureStateMachine.SyntheticClickMarker
            });
        Assert(!syntheticMove.Swallow && syntheticMove.Event is null && monitor.CurrentPatternForTest == string.Empty,
            "synthetic move must not trigger or buffer points into subsequent Pending gesture");

        // Real move right 40 px starts "R" without any polluted (100, 100) trail point.
        var realStart = monitor.HandleMouseMessage(
            wmMouseMove,
            new MouseGestureHookMonitor.MsLlHookStruct
            {
                Pt = new MouseGestureHookMonitor.NativePoint { X = 540, Y = 500 },
                DwExtraInfo = 0
            });
        Assert(realStart.Event?.Phase == "started" && realStart.Event.Pattern == "R",
            "real movement starts R gesture cleanly");
        Assert(realStart.Event!.Points is not null && !realStart.Event.Points.Any(p => p.X == 100 && p.Y == 100),
            "started trail must not contain synthetic replay coordinates");

        // Synthetic move while Active must not inject a spurious turn.
        var syntheticActiveMove = monitor.HandleMouseMessage(
            wmMouseMove,
            new MouseGestureHookMonitor.MsLlHookStruct
            {
                Pt = new MouseGestureHookMonitor.NativePoint { X = 540, Y = 200 },
                DwExtraInfo = MouseGestureStateMachine.SyntheticClickMarker
            });
        Assert(!syntheticActiveMove.Swallow && syntheticActiveMove.Event is null && monitor.CurrentPatternForTest == "R",
            "synthetic move while Active must not pollute pattern");

        var up = monitor.HandleMouseMessage(
            wmRButtonUp,
            new MouseGestureHookMonitor.MsLlHookStruct
            {
                Pt = new MouseGestureHookMonitor.NativePoint { X = 540, Y = 500 },
                DwExtraInfo = 0
            });
        Assert(up.Swallow && up.Event?.Phase == "committed" && up.Event.Pattern == "R",
            "gesture commits cleanly as R");
    }

    public static Task MultiSegmentPolylineCommitsOnceAndRespectsDpiScaling()
    {
        var sm = new MouseGestureStateMachine(desktopProcessId: 999);
        // At 144 DPI (1.5x), 16 DIP threshold = 24 px, 28 DIP segment = 42 px.
        sm.Configure(ActiveConfig(thresholdDip: 16, segmentDip: 28, trackTrail: true));

        _ = sm.OnButtonDown(MouseGestureTriggerButton.Right, 400, 400, 0, () => Target(dpi: 144));
        // 20 px at 144 DPI is still below 24 px threshold.
        var stillPending = sm.OnMouseMove(400, 420);
        Assert(stillPending.Event is null && sm.IsPending, "144 DPI threshold must scale to 24 px");

        // Move down 30 px -> crosses 24 px threshold -> Started("D") with buffered start points.
        var started = sm.OnMouseMove(400, 430);
        Assert(started.Event?.Phase == "started" && started.Event.Pattern == "D", "must start with D");
        Assert(started.Event!.CursorMonitorDpi == 144, "DPI preserved");
        Assert(started.Event.Points is { Count: >= 2 } && started.Event.Points[0].Y == 400,
            "Started carries initial stroke trail from origin");

        // Continue moving down -> emits coalesced trail without duplicating D.
        var moreDown = sm.OnMouseMove(400, 510);
        Assert(moreDown.Event?.Phase == "trail" && sm.CurrentPattern == "D",
            "continuing same direction emits coalesced trail without duplicating D");

        // Turn right 50 px from corner -> Updated("DR").
        var turned = sm.OnMouseMove(450, 510);
        Assert(turned.Event?.Phase == "updated" && turned.Event.Pattern == "DR", "turning right must emit DR");

        // Release commits once with exact captured target.
        var committed = sm.OnButtonUp(MouseGestureTriggerButton.Right, 450, 510, 0);
        Assert(committed.Swallow && !committed.ReplayTriggerClick, "active gesture release must not replay menu");
        Assert(committed.Event?.Phase == "committed" && committed.Event.Pattern == "DR", "release commits DR once");
        Assert(committed.Event!.TargetWindowHandle == 0x1001, "target HWND preserved");
        Assert(!sm.IsActive && !sm.IsPending, "state resets to Idle after commit");

        // Pure 45-degree diagonal stroke starts Active with live trail points for freeform custom matching.
        sm.Configure(ActiveConfig(thresholdDip: 16, segmentDip: 28, trackTrail: true));
        _ = sm.OnButtonDown(MouseGestureTriggerButton.Right, 300, 400, 0, () => Target(dpi: 96));
        var diagStart = sm.OnMouseMove(340, 360);
        Assert(diagStart.Event?.Phase == "started" && diagStart.Event.Pattern == string.Empty
            && diagStart.Event.Points is { Count: >= 2 },
            "45-degree diagonal movement must start Active and stream trail points");
        var diagTrail = sm.OnMouseMove(380, 320);
        Assert(diagTrail.Event?.Phase == "trail" && diagTrail.Event.Points is { Count: 1 },
            "diagonal continuation streams trail points");
        var diagCommit = sm.OnButtonUp(MouseGestureTriggerButton.Right, 380, 320, 0);
        Assert(diagCommit.Swallow && diagCommit.Event?.Phase == "committed",
            "diagonal freeform stroke commits without replaying stray click");
        return Task.CompletedTask;
    }

    public static Task ExclusionsFullscreenAndRecordingPassThroughWithoutSwallowing()
    {
        var sm = new MouseGestureStateMachine(desktopProcessId: 999);
        sm.Configure(ActiveConfig(excluded: new[] { "blender", "msedge" }, suppressInFullscreen: true));

        var excluded = sm.OnButtonDown(MouseGestureTriggerButton.Right, 100, 100, 0, () => Target(processName: "blender"));
        Assert(!excluded.Swallow && !sm.IsPending, "excluded CAD process must pass right-down through untouched");

        var fullscreen = sm.OnButtonDown(MouseGestureTriggerButton.Right, 100, 100, 0, () => Target(processName: "game", fullscreen: true));
        Assert(!fullscreen.Swallow && !sm.IsPending, "fullscreen app must pass right-down through untouched");

        // Recording mode passes desktop process button-down straight through.
        sm.Configure(ActiveConfig(recording: true));
        var desktopRecord = sm.OnButtonDown(MouseGestureTriggerButton.Right, 200, 200, 0, () => Target(processName: "nxtools", pid: 999));
        Assert(!desktopRecord.Swallow, "recording mode must pass desktop PID right-drag through");

        // Modifier held (e.g. Shift+RightClick in Explorer or Alt+RightDrag in Photoshop/CAD) passes through cleanly.
        sm.Configure(ActiveConfig());
        var shiftRight = sm.OnButtonDown(
            MouseGestureTriggerButton.Right,
            200,
            200,
            0,
            () => Target(processName: "explorer"),
            hasModifierHeld: true);
        Assert(!shiftRight.Swallow && !sm.IsPending, "modifier+button down must pass straight through");

        // Paused or disabled passes everything through.
        sm.Configure(ActiveConfig(paused: true));
        var paused = sm.OnButtonDown(MouseGestureTriggerButton.Right, 200, 200, 0, () => Target(processName: "chrome"));
        Assert(!paused.Swallow, "paused state must pass right-down through");
        return Task.CompletedTask;
    }

    public static Task EscapeAndLeftClickCancelSuppressTrailingRightUp()
    {
        var sm = new MouseGestureStateMachine(desktopProcessId: 999);
        sm.Configure(ActiveConfig());

        _ = sm.OnButtonDown(MouseGestureTriggerButton.Right, 300, 300, 0, () => Target());
        var started = sm.OnMouseMove(260, 300);
        Assert(started.Event?.Phase == "started" && started.Event.Pattern == "L", "started L");

        var cancel = sm.OnCancelKeyOrButton("escape");
        Assert(cancel.Swallow && cancel.Event?.Phase == "cancelled" && cancel.Event.Reason == "escape",
            "Escape cancels active gesture");
        Assert(!sm.IsActive && !sm.IsPending, "cancelled gesture returns to Idle");

        // Releasing right button after mid-gesture Escape must swallow without replaying a stray menu or committing.
        var trailingUp = sm.OnButtonUp(MouseGestureTriggerButton.Right, 260, 300, 0);
        Assert(trailingUp.Swallow && !trailingUp.ReplayTriggerClick && trailingUp.Event is null,
            "trailing right-up after active cancel must neither commit nor pop context menu");

        // Next right-click works normally again.
        var nextDown = sm.OnButtonDown(MouseGestureTriggerButton.Right, 300, 300, 0, () => Target());
        Assert(nextDown.Swallow && sm.IsPending, "subsequent click works cleanly");
        return Task.CompletedTask;
    }

    public static Task StrictWireAndVirtualKeyMapping()
    {
        var cfgEnvelope = ProtocolEnvelope.Create("platform_command", new
        {
            Command = MouseGestureContract.Command,
            Data = new
            {
                Action = "configure",
                Enabled = true,
                Paused = false,
                TriggerButton = "x1",
                TrackTrail = true,
                ThresholdDip = 16,
                SegmentDip = 28,
                SuppressInFullscreen = true,
                ExcludedProcesses = new[] { @"C:\Apps\Blender.EXE", "msedge" },
                Recording = false
            }
        });
        var parsedCfg = (MouseGestureConfigureRequest)MouseGestureContract.ParseCommand(cfgEnvelope);
        Assert(parsedCfg.Enabled
            && parsedCfg.TriggerButton == MouseGestureTriggerButton.X1
            && parsedCfg.TrackTrail
            && parsedCfg.ExcludedProcesses.Contains("blender")
            && parsedCfg.ExcludedProcesses.Contains("msedge"),
            "configure wire parses trigger_button, track_trail, and normalized processes");

        var execEnvelope = ProtocolEnvelope.Create("platform_command", new
        {
            Command = MouseGestureContract.Command,
            Data = new
            {
                Action = "execute_action",
                SessionId = Guid.NewGuid(),
                TargetWindowHandle = 0x1234L,
                TargetFocusWindowHandle = 0x5678L,
                ActivateStartWindow = true,
                NativeAction = new
                {
                    Kind = "shortcut",
                    Modifiers = new[] { "Ctrl", "Shift" },
                    Key = "T"
                }
            }
        });
        var parsedExec = (MouseGestureExecuteRequest)MouseGestureContract.ParseCommand(execEnvelope);
        Assert(parsedExec.NativeActionKind == "shortcut" && parsedExec.ActivateStartWindow
            && parsedExec.Key == "T" && parsedExec.Modifiers.Count == 2,
            "execute shortcut wire parses");

        var overlayEnvelope = ProtocolEnvelope.Create("platform_command", new
        {
            Command = MouseGestureContract.Command,
            Data = new
            {
                Action = "prepare_overlay",
                WindowHandle = 0x9999L,
                X = 0,
                Y = 0,
                Width = 1920,
                Height = 1040,
                Visible = true
            }
        });
        var parsedOverlay = (MouseGesturePrepareOverlayRequest)MouseGestureContract.ParseCommand(overlayEnvelope);
        Assert(parsedOverlay.WindowHandle == 0x9999L && parsedOverlay.Width == 1920 && parsedOverlay.Visible,
            "prepare_overlay wire parses");

        var hideEnvelope = ProtocolEnvelope.Create("platform_command", new
        {
            Command = MouseGestureContract.Command,
            Data = new
            {
                Action = "hide_overlay",
                WindowHandle = 0x9999L
            }
        });
        var parsedHide = (MouseGestureHideOverlayRequest)MouseGestureContract.ParseCommand(hideEnvelope);
        Assert(parsedHide.WindowHandle == 0x9999L, "hide_overlay wire parses");

        Assert(MouseGestureActionExecutor.TryMapVirtualKey("Left", out var vkLeft, out var extLeft) && vkLeft == 0x25 && extLeft,
            "Left maps to VK_LEFT extended");
        Assert(MouseGestureActionExecutor.TryMapVirtualKey("W", out var vkW, out var extW) && vkW == 'W' && !extW,
            "W maps to 'W'");
        Assert(MouseGestureActionExecutor.TryMapVirtualKey("F4", out var vkF4, out _) && vkF4 == 0x73,
            "F4 maps to VK_F4");
        Assert(MouseGestureActionExecutor.TryMapVirtualKey("=", out var vkEq, out _) && vkEq == 0xBB,
            "= maps to VK_OEM_PLUS");
        Assert(MouseGestureActionExecutor.TryMapVirtualKey("-", out var vkMin, out _) && vkMin == 0xBD,
            "- maps to VK_OEM_MINUS");
        Assert(MouseGestureActionExecutor.TryMapVirtualKey("/", out var vkSlash, out _) && vkSlash == 0xBF,
            "/ maps to VK_OEM_2");
        Assert(MouseGestureActionExecutor.TryMapVirtualKey("[", out var vkLbr, out _) && vkLbr == 0xDB,
            "[ maps to VK_OEM_4");
        Assert(MouseGestureActionExecutor.TryMapVirtualKey("`", out var vkTick, out _) && vkTick == 0xC0,
            "` maps to VK_OEM_3");
        Assert(MouseGestureActionExecutor.TryMapVirtualKey("PrintScreen", out var vkPrt, out var extPrt) && vkPrt == 0x2C && extPrt,
            "PrintScreen maps to VK_SNAPSHOT extended");
        Assert(MouseGestureActionExecutor.TryMapVirtualKey("Pause", out var vkPause, out _) && vkPause == 0x13,
            "Pause maps to VK_PAUSE");
        Assert(!MouseGestureActionExecutor.TryMapVirtualKey("NotAKey", out _, out _),
            "unknown key rejected");

        // Reject invalid threshold on wire.
        var badEnvelope = ProtocolEnvelope.Create("platform_command", new
        {
            Command = MouseGestureContract.Command,
            Data = new
            {
                Action = "configure",
                Enabled = true,
                Paused = false,
                ThresholdDip = 2,
                SegmentDip = 28,
                SuppressInFullscreen = true,
                ExcludedProcesses = Array.Empty<string>(),
                Recording = false
            }
        });
        var threw = false;
        try { _ = MouseGestureContract.ParseCommand(badEnvelope); }
        catch (InvalidDataException) { threw = true; }
        Assert(threw, "out-of-range threshold must reject");
        return Task.CompletedTask;
    }

    public static async Task VirtualDesktopReplayMappingAsyncContextCacheAndOnDemandKeyboardHook()
    {
        // 1. Multi-monitor virtual desktop mapping including negative secondary-monitor coordinates.
        var (leftDx, leftDy, leftValid) = MouseGestureHookMonitor.MapToVirtualDesktopAbsolute(
            -1920, -1080, virtualLeft: -1920, virtualTop: -1080, virtualWidth: 3840, virtualHeight: 2160);
        Assert(leftValid && leftDx == 0 && leftDy == 0, "top-left of negative virtual screen maps to (0, 0)");

        var (rightDx, rightDy, rightValid) = MouseGestureHookMonitor.MapToVirtualDesktopAbsolute(
            1919, 1079, virtualLeft: -1920, virtualTop: -1080, virtualWidth: 3840, virtualHeight: 2160);
        Assert(rightValid && rightDx == 65535 && rightDy == 65535, "bottom-right of virtual screen maps to (65535, 65535)");

        var (negMidDx, negMidDy, negMidValid) = MouseGestureHookMonitor.MapToVirtualDesktopAbsolute(
            -960, 0, virtualLeft: -1920, virtualTop: 0, virtualWidth: 3840, virtualHeight: 1080);
        Assert(negMidValid && Math.Abs(negMidDx - 16388) <= 2 && negMidDy == 0,
            $"negative secondary monitor midpoint must map cleanly without clamping to 0, got ({negMidDx}, {negMidDy})");

        var (_, _, zeroValid) = MouseGestureHookMonitor.MapToVirtualDesktopAbsolute(10, 10, 0, 0, 0, 1080);
        Assert(!zeroValid, "zero virtual screen size reports invalid");

        // 2. Async pointer context cache never blocks hook read path even when fullscreen/process query stalls.
        using var gate = new ManualResetEventSlim(false);
        var fullscreenCalls = 0;
        var processCalls = 0;
        var cache = new MouseGesturePointerContextCache(
            queryFullscreen: () =>
            {
                Interlocked.Increment(ref fullscreenCalls);
                gate.Wait(TimeSpan.FromSeconds(5));
                return true;
            },
            queryProcessName: pid =>
            {
                Interlocked.Increment(ref processCalls);
                return pid == 4242 ? "blender" : string.Empty;
            },
            queryForegroundPid: () => 0u,
            refreshInterval: TimeSpan.FromMilliseconds(20));

        using var cts = new CancellationTokenSource();
        var loop = Task.Run(() => cache.RunRefreshLoopAsync(() => true, cts.Token));

        // Reading cached state while background Shell RPC is blocked must return instantaneously.
        var sw = System.Diagnostics.Stopwatch.StartNew();
        var fsImmediate = cache.IsFullscreenCached;
        var procImmediate = cache.GetCachedProcessNameOrSchedule(4242);
        sw.Stop();
        Assert(!fsImmediate && procImmediate == string.Empty && sw.ElapsedMilliseconds < 100,
            $"hook cache read must stay non-blocking, elapsed={sw.ElapsedMilliseconds}ms");

        gate.Set();
        var deadline = DateTime.UtcNow.AddSeconds(2);
        while (DateTime.UtcNow < deadline && (!cache.IsFullscreenCached || cache.GetCachedProcessNameOrSchedule(4242) != "blender"))
        {
            await Task.Delay(10);
        }
        Assert(cache.IsFullscreenCached, "background refresh publishes fullscreen snapshot");
        Assert(cache.GetCachedProcessNameOrSchedule(4242) == "blender",
            "background refresh populates scheduled unknown PID without blocking hook");
        Assert(Volatile.Read(ref fullscreenCalls) >= 1 && Volatile.Read(ref processCalls) >= 1,
            "queries executed strictly on background worker");
        cts.Cancel();
        await loop;

        // 3. On-demand WH_KEYBOARD_LL controller: zero global keyboard hook when idle,
        // installed only while Pending/Tracking, uninstalled immediately upon Escape or button-up.
        var installs = 0;
        var uninstalls = 0;
        var nextHandle = 0x1000;
        var kb = new OnDemandKeyboardHookController(
            install: () => { installs++; return new IntPtr(nextHandle++); },
            uninstall: _ => { uninstalls++; });
        var sm = new MouseGestureStateMachine(desktopProcessId: 999);
        sm.Configure(ActiveConfig());

        kb.Sync(sm.IsPending || sm.IsActive);
        Assert(!kb.IsInstalled && installs == 0, "idle state must not install global keyboard hook");

        _ = sm.OnButtonDown(MouseGestureTriggerButton.Right, 300, 300, 0, () => Target());
        kb.Sync(sm.IsPending || sm.IsActive);
        Assert(kb.IsInstalled && installs == 1 && uninstalls == 0, "Pending state installs keyboard hook on demand");

        _ = sm.OnMouseMove(260, 300);
        kb.Sync(sm.IsPending || sm.IsActive);
        Assert(kb.IsInstalled && installs == 1 && uninstalls == 0, "Tracking keeps the same single keyboard hook");

        var escape = sm.OnCancelKeyOrButton("escape");
        Assert(escape.Swallow && escape.Event?.Reason == "escape", "Escape cancels active gesture");
        kb.Sync(sm.IsPending || sm.IsActive);
        Assert(!kb.IsInstalled && uninstalls == 1, "returning to Idle uninstalls global keyboard hook immediately");

        await ConcurrentCancelRestartTimeoutAndAbnormalUnhookDoNotThrowOrLeak();
        PidReuseExpiryAndNonForegroundExcludedWindowFirstClickHit();
    }

    private static async Task ConcurrentCancelRestartTimeoutAndAbnormalUnhookDoNotThrowOrLeak()
    {
        // 1. Concurrent Cancel + Dispose + Reset on MouseGesturePointerContextCache never throws ObjectDisposedException
        //    or violates Channel SingleReader invariants.
        for (var i = 0; i < 25; i++)
        {
            using var queryGate = new ManualResetEventSlim(false);
            var cache = new MouseGesturePointerContextCache(
                queryFullscreen: () =>
                {
                    queryGate.Wait(TimeSpan.FromMilliseconds(30));
                    return false;
                },
                queryProcessName: pid => $"proc_{pid}",
                queryForegroundPid: () => 100u,
                refreshInterval: TimeSpan.FromMilliseconds(5));

            var cts = new CancellationTokenSource();
            var token = cts.Token;
            var loopTask = Task.Run(() => cache.RunRefreshLoopAsync(() => true, token));
            for (var p = 1u; p <= 8; p++)
            {
                _ = cache.GetCachedProcessNameOrSchedule(p);
            }
            cache.Reset();
            cts.Cancel();
            cts.Dispose();
            queryGate.Set();
            await loopTask;
        }

        // 2. Abnormal unhook / install failure in RunHookLoop cancels ContextRefreshCts in finally so 250ms loop stops.
        var failFullscreenCalls = 0;
        var failEvents = new List<MouseGestureEventPayload>();
        using (var failMonitor = new MouseGestureHookMonitor(
            desktopProcessId: 999,
            publish: e => { lock (failEvents) failEvents.Add(e); },
            log: new NullPlatformLog(),
            resolvePointerTarget: (_, _) => Target(),
            isAnyModifierKeyHeld: () => false,
            installMouseHook: () => IntPtr.Zero,
            uninstallMouseHook: _ => { },
            queryFullscreen: () => { Interlocked.Increment(ref failFullscreenCalls); return false; },
            queryProcessName: _ => "chrome",
            queryForegroundPid: () => 100u,
            queryWarmPids: Array.Empty<uint>,
            threadWaitBudget: TimeSpan.FromMilliseconds(400),
            contextRefreshInterval: TimeSpan.FromMilliseconds(15),
            refreshWaitBudget: TimeSpan.FromMilliseconds(100)))
        {
            var failResult = failMonitor.ApplyConfiguration(ActiveConfig(), Guid.NewGuid());
            Assert(!failResult.Success, "failed hook install returns failure");
            var snapshotCount = Volatile.Read(ref failFullscreenCalls);
            await Task.Delay(120);
            var countAfterDelay = Volatile.Read(ref failFullscreenCalls);
            Assert(countAfterDelay - snapshotCount <= 1,
                $"abnormal hook exit must cancel background polling loop (before={snapshotCount}, after={countAfterDelay})");
        }

        // 3. Start timeout + restart + stop + dispose with stalled refresh query never throws ObjectDisposedException.
        using var installGate = new ManualResetEventSlim(false);
        using var refreshGate = new ManualResetEventSlim(false);
        var allowInstall = 0;
        using var timeoutMonitor = new MouseGestureHookMonitor(
            desktopProcessId: 999,
            publish: _ => { },
            log: new NullPlatformLog(),
            resolvePointerTarget: (_, _) => Target(),
            isAnyModifierKeyHeld: () => false,
            installMouseHook: () =>
            {
                if (Volatile.Read(ref allowInstall) == 0)
                {
                    installGate.Wait(TimeSpan.FromMilliseconds(300));
                    return IntPtr.Zero;
                }
                return new IntPtr(1);
            },
            uninstallMouseHook: _ => { },
            queryFullscreen: () =>
            {
                refreshGate.Wait(TimeSpan.FromMilliseconds(250));
                return false;
            },
            queryProcessName: _ => "chrome",
            queryForegroundPid: () => 100u,
            queryWarmPids: Array.Empty<uint>,
            threadWaitBudget: TimeSpan.FromMilliseconds(40),
            contextRefreshInterval: TimeSpan.FromMilliseconds(10),
            refreshWaitBudget: TimeSpan.FromMilliseconds(20));

        var timedOut = timeoutMonitor.ApplyConfiguration(ActiveConfig(), Guid.NewGuid());
        Assert(!timedOut.Success, "timed-out hook start reports failure cleanly");

        // Immediately restart and stop while earlier refresh query is still blocked -> zero ObjectDisposedException.
        Volatile.Write(ref allowInstall, 1);
        installGate.Set();
        refreshGate.Set();
        var restarted = timeoutMonitor.ApplyConfiguration(ActiveConfig(), Guid.NewGuid());
        Assert(restarted.Success, "restart after timeout succeeds cleanly");
        timeoutMonitor.Stop();
    }

    private static void PidReuseExpiryAndNonForegroundExcludedWindowFirstClickHit()
    {
        long nowMs = 1000;
        var currentNames = new Dictionary<uint, string>
        {
            [100] = "chrome",
            [200] = "blender",
            [5001] = "chrome"
        };
        uint fgPid = 5001;
        uint[] warmPids = [200];

        var cache = new MouseGesturePointerContextCache(
            queryFullscreen: () => false,
            queryProcessName: pid => currentNames.TryGetValue(pid, out var name) ? name : string.Empty,
            queryForegroundPid: () => fgPid,
            refreshInterval: TimeSpan.FromMilliseconds(50),
            queryWarmPids: () => warmPids,
            processEntryTtl: TimeSpan.FromMilliseconds(500),
            nowMs: () => Interlocked.Read(ref nowMs));

        // Initial refresh warms both foreground (5001) and non-foreground excluded window (200).
        cache.RefreshOnce(checkFullscreen: false);
        Assert(cache.GetCachedProcessNameOrSchedule(5001) == "chrome", "foreground PID cached");

        // First click on non-foreground excluded window (PID 200) hits immediately!
        var firstNonForegroundHit = cache.GetCachedProcessNameOrSchedule(200);
        Assert(firstNonForegroundHit == "blender",
            $"non-foreground excluded window must hit on first click, got '{firstNonForegroundHit}'");

        var sm = new MouseGestureStateMachine(desktopProcessId: 999);
        sm.Configure(ActiveConfig(excluded: new[] { "blender" }));
        var down = sm.OnButtonDown(
            MouseGestureTriggerButton.Right,
            150,
            150,
            0,
            () => Target(processName: cache.GetCachedProcessNameOrSchedule(200), pid: 200));
        Assert(!down.Swallow && !sm.IsPending, "first right-click on non-foreground excluded window must pass through");

        // Before TTL expires (t=1400), cached entry stays valid, and proactive refresh before TTL
        // prevents any 250ms exclusion bypass window for active foreground/warm PIDs.
        Interlocked.Exchange(ref nowMs, 1400);
        currentNames[5001] = "blender"; // simulate OS PID reuse
        Assert(cache.GetCachedProcessNameOrSchedule(5001) == "chrome", "entry remains cached before TTL");

        // Proactive renewal inside the renew margin (t=1450 < 1500 expiry) extends warm PID 200 without gap.
        Interlocked.Exchange(ref nowMs, 1450);
        cache.RefreshOnce(checkFullscreen: false);
        Interlocked.Exchange(ref nowMs, 1550);
        Assert(cache.GetCachedProcessNameOrSchedule(200) == "blender",
            "active warm excluded PID must renew proactively before TTL expiry without bypass window");
        Assert(cache.GetCachedProcessNameOrSchedule(5001) == "blender",
            "proactive refresh picks up reused PID before expiry");

        // Without refresh after renewed TTL expires (t=2100), stale entry is not trusted.
        Interlocked.Exchange(ref nowMs, 2100);
        Assert(cache.GetCachedProcessNameOrSchedule(5001) == string.Empty,
            "expired PID entry must not return stale process name");
        cache.RefreshOnce(checkFullscreen: false);
        Assert(cache.GetCachedProcessNameOrSchedule(5001) == "blender",
            "refresh after TTL repopulates active PID");

        // If process exits and PID becomes invalid after TTL, entry is evicted.
        Interlocked.Exchange(ref nowMs, 2700);
        currentNames.Remove(5001);
        cache.RefreshOnce(checkFullscreen: false);
        Assert(cache.GetCachedProcessNameOrSchedule(5001) == string.Empty,
            "expired dead PID is evicted cleanly");
    }

    public static async Task OverlayClickThroughOrderingLostButtonUpAndStopAutoHide()
    {
        // 1. Real native HWND gets WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE
        // and genuinely hides on HideGestureOverlayWindow.
        var nativeCheck = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var sta = new Thread(() =>
        {
            try
            {
                using var form = new System.Windows.Forms.Form
                {
                    FormBorderStyle = System.Windows.Forms.FormBorderStyle.None,
                    ShowInTaskbar = false,
                    StartPosition = System.Windows.Forms.FormStartPosition.Manual,
                    Bounds = new System.Drawing.Rectangle(-32000, -32000, 16, 16),
                };
                var hwnd = form.Handle.ToInt64();
                var prepared = WindowsPlatformAdapter.PrepareGestureOverlayWindow(hwnd, -32000, -32000, 64, 64, visible: true);
                Assert(prepared.Success, $"PrepareGestureOverlayWindow failed: {prepared.Error} ({prepared.NativeErrorCode})");
                Assert(NativeOverlayIsWindowVisible(new IntPtr(hwnd)), "successful prepare must show the popup");
                Assert(WindowsPlatformAdapter.HasClickThroughOverlayStyles(hwnd),
                    "gesture overlay must carry WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE without WS_EX_APPWINDOW");
                var hidden = WindowsPlatformAdapter.HideGestureOverlayWindow(hwnd);
                Assert(hidden.Success, $"HideGestureOverlayWindow failed: {hidden.Error} ({hidden.NativeErrorCode})");
                Assert(!NativeOverlayIsWindowVisible(new IntPtr(hwnd)), "hidden gesture overlay must not remain visible");
                Assert(WindowsPlatformAdapter.HideGestureOverlayWindow(hwnd).Success,
                    "the independent end-of-session hide must be idempotent");
                nativeCheck.SetResult();
            }
            catch (Exception error)
            {
                nativeCheck.SetException(error);
            }
        });
        sta.SetApartmentState(ApartmentState.STA);
        sta.Start();
        await nativeCheck.Task.WaitAsync(TimeSpan.FromSeconds(5));

        // 2. Out-of-order HideOverlay(gen=2) arriving before stale PrepareOverlay(gen=1) must NEVER show overlay.
        var visibleState = false;
        var prepareCalls = 0;
        var hideCalls = 0;
        await using (var session = new MouseGestureSession(
            desktopProcessId: 999,
            publishEnvelope: _ => true,
            log: new NullPlatformLog(),
            prepareOverlay: (_, _, _, _, _, visible) =>
            {
                Interlocked.Increment(ref prepareCalls);
                visibleState = visible;
                return new WindowsCommandResult(true);
            },
            hideOverlay: _ =>
            {
                Interlocked.Increment(ref hideCalls);
                visibleState = false;
                return new WindowsCommandResult(true);
            }))
        {
            var hideGen2 = ProtocolEnvelope.Create("platform_command", new
            {
                Command = MouseGestureContract.Command,
                Data = new { Action = "hide_overlay", WindowHandle = 0x5555L, Generation = 2UL }
            });
            var stalePrepareGen1 = ProtocolEnvelope.Create("platform_command", new
            {
                Command = MouseGestureContract.Command,
                Data = new { Action = "prepare_overlay", WindowHandle = 0x5555L, X = 0, Y = 0, Width = 2560, Height = 1400, Visible = true, Generation = 1UL }
            });
            Assert((await session.DispatchAsync(hideGen2, CancellationToken.None)).Success, "hide gen 2 succeeds");
            Assert((await session.DispatchAsync(stalePrepareGen1, CancellationToken.None)).Success, "stale prepare gen 1 acked without showing");
            Assert(!visibleState && prepareCalls == 0 && hideCalls == 1,
                $"stale PrepareOverlay(gen=1) must be dropped after HideOverlay(gen=2): visible={visibleState}, prepares={prepareCalls}, hides={hideCalls}");

            // 3. Delayed PrepareOverlay for a session that already Committed must be dropped even with newer generation.
            var endedSession = Guid.NewGuid();
            session.ObserveGestureLifecycle(new MouseGestureEventPayload(
                Phase: "committed",
                SessionId: endedSession,
                Pattern: "R",
                TargetWindowHandle: 0x1001,
                TargetFocusWindowHandle: 0x1001,
                TargetProcessId: 1234,
                TargetProcessName: "chrome",
                CursorX: 400,
                CursorY: 400,
                CursorMonitorDpi: 96,
                CursorMonitor: null));
            var lateEndedPrepare = ProtocolEnvelope.Create("platform_command", new
            {
                Command = MouseGestureContract.Command,
                Data = new
                {
                    Action = "prepare_overlay",
                    WindowHandle = 0x5555L,
                    X = 0,
                    Y = 0,
                    Width = 2560,
                    Height = 1400,
                    Visible = true,
                    Generation = 3UL,
                    SessionId = endedSession
                }
            });
            Assert((await session.DispatchAsync(lateEndedPrepare, CancellationToken.None)).Success, "ended-session prepare acked");
            Assert(!visibleState && prepareCalls == 0,
                "delayed PrepareOverlay for already-committed session must never show overlay");

            // 4. Valid active session shows overlay, then session.Stop() (disconnect) auto-hides it even without HideOverlay.
            var liveSession = Guid.NewGuid();
            session.ObserveGestureLifecycle(new MouseGestureEventPayload(
                Phase: "started",
                SessionId: liveSession,
                Pattern: "D",
                TargetWindowHandle: 0x1001,
                TargetFocusWindowHandle: 0x1001,
                TargetProcessId: 1234,
                TargetProcessName: "chrome",
                CursorX: 400,
                CursorY: 400,
                CursorMonitorDpi: 96,
                CursorMonitor: null));
            var livePrepare = ProtocolEnvelope.Create("platform_command", new
            {
                Command = MouseGestureContract.Command,
                Data = new
                {
                    Action = "prepare_overlay",
                    WindowHandle = 0x5555L,
                    X = 0,
                    Y = 0,
                    Width = 2560,
                    Height = 1400,
                    Visible = true,
                    Generation = 4UL,
                    SessionId = liveSession
                }
            });
            Assert((await session.DispatchAsync(livePrepare, CancellationToken.None)).Success, "live prepare succeeds");
            Assert(visibleState && prepareCalls == 1, "live active session shows overlay");
            session.Stop();
            Assert(!visibleState && hideCalls == 2,
                $"session.Stop() must auto-hide visible overlay: visible={visibleState}, hides={hideCalls}");
        }

        // 5. Swallowed WM_RBUTTONDOWN -> WM_MOUSEMOVE -> WM_RBUTTONUP must complete normally without relying on
        //    GetAsyncKeyState (win32k leaves VK_RBUTTON unset when WH_MOUSE_LL swallows WM_RBUTTONDOWN), and a
        //    subsequent WM_RBUTTONDOWN after a lost WM_RBUTTONUP emits cancelled(button_down_recovery) cleanly.
        const int wmMouseMove = 0x0200;
        const int wmRButtonDown = 0x0204;
        const int wmRButtonUp = 0x0205;
        using var monitor = new MouseGestureHookMonitor(
            desktopProcessId: 999,
            publish: _ => { },
            log: new NullPlatformLog(),
            resolvePointerTarget: (_, _) => Target(),
            isAnyModifierKeyHeld: () => false);
        monitor.ConfigureStateMachineForTest(ActiveConfig(thresholdDip: 16, segmentDip: 28, trackTrail: true));

        // Normal full gesture through MouseGestureHookMonitor while physical VK_RBUTTON is NOT pressed.
        var down1 = monitor.HandleMouseMessage(wmRButtonDown, new MouseGestureHookMonitor.MsLlHookStruct
        {
            Pt = new MouseGestureHookMonitor.NativePoint { X = 300, Y = 300 }
        });
        Assert(down1.Swallow && monitor.IsGesturePendingOrActiveForTest, "right-down enters Pending");
        var smallMove = monitor.HandleMouseMessage(wmMouseMove, new MouseGestureHookMonitor.MsLlHookStruct
        {
            Pt = new MouseGestureHookMonitor.NativePoint { X = 303, Y = 300 }
        });
        Assert(smallMove.Event is null && monitor.IsGesturePendingOrActiveForTest,
            "first sub-threshold move after swallowed button-down must remain Pending (never false-cancelled by GetAsyncKeyState)");
        var started1 = monitor.HandleMouseMessage(wmMouseMove, new MouseGestureHookMonitor.MsLlHookStruct
        {
            Pt = new MouseGestureHookMonitor.NativePoint { X = 340, Y = 300 }
        });
        Assert(started1.Event?.Phase == "started" && started1.Event.Pattern == "R",
            "dragging past threshold must start gesture even when GetAsyncKeyState(VK_RBUTTON) is 0");
        var committed1 = monitor.HandleMouseMessage(wmRButtonUp, new MouseGestureHookMonitor.MsLlHookStruct
        {
            Pt = new MouseGestureHookMonitor.NativePoint { X = 340, Y = 300 }
        });
        Assert(committed1.Swallow && committed1.Event?.Phase == "committed" && committed1.Event.Pattern == "R",
            "right-up commits normal gesture cleanly");
        Assert(!monitor.IsGesturePendingOrActiveForTest, "state machine returns to Idle after commit");

        // Lost WM_RBUTTONUP while Active: next WM_RBUTTONDOWN emits cancelled(button_down_recovery) for the orphaned session.
        var down2 = monitor.HandleMouseMessage(wmRButtonDown, new MouseGestureHookMonitor.MsLlHookStruct
        {
            Pt = new MouseGestureHookMonitor.NativePoint { X = 400, Y = 400 }
        });
        Assert(down2.Swallow && down2.Event is null, "fresh right-down enters Pending cleanly");
        var started2 = monitor.HandleMouseMessage(wmMouseMove, new MouseGestureHookMonitor.MsLlHookStruct
        {
            Pt = new MouseGestureHookMonitor.NativePoint { X = 440, Y = 400 }
        });
        Assert(started2.Event?.Phase == "started", "enters Active before simulated lost button-up");
        var orphanedSession = started2.Event!.SessionId;
        var recoveredDown = monitor.HandleMouseMessage(wmRButtonDown, new MouseGestureHookMonitor.MsLlHookStruct
        {
            Pt = new MouseGestureHookMonitor.NativePoint { X = 450, Y = 450 }
        });
        Assert(recoveredDown.Swallow
               && recoveredDown.Event?.Phase == "cancelled"
               && recoveredDown.Event.SessionId == orphanedSession
               && recoveredDown.Event.Reason == "button_down_recovery",
            "subsequent trigger button-down after lost button-up must cancel orphaned active session");
        var shortUp = monitor.HandleMouseMessage(wmRButtonUp, new MouseGestureHookMonitor.MsLlHookStruct
        {
            Pt = new MouseGestureHookMonitor.NativePoint { X = 450, Y = 450 }
        });
        Assert(shortUp.ReplayTriggerClick && !monitor.IsGesturePendingOrActiveForTest,
            "recovered short right-click replays cleanly and returns to Idle");
    }

    public static async Task HookLifecycleNeverBlocksDuringStalledOverlayAndNormalizesPopupStyle()
    {
        // 1. Cross-process PrepareOverlay stalling in Win32 must NEVER block WH_MOUSE_LL's
        //    ObserveGestureLifecycle, and if the gesture commits while PrepareOverlay is in flight,
        //    the overlay must be auto-hidden immediately once PrepareOverlay returns.
        using var prepareEntered = new ManualResetEventSlim(false);
        using var releasePrepare = new ManualResetEventSlim(false);
        using var hideEntered = new ManualResetEventSlim(false);
        using var releaseHide = new ManualResetEventSlim(true);
        var visibleState = false;
        var hideCalls = 0;
        var blockNextHide = 0;

        await using (var session = new MouseGestureSession(
            desktopProcessId: 999,
            publishEnvelope: _ => true,
            log: new NullPlatformLog(),
            prepareOverlay: (_, _, _, _, _, visible) =>
            {
                prepareEntered.Set();
                releasePrepare.Wait(TimeSpan.FromSeconds(5));
                visibleState = visible;
                return new WindowsCommandResult(true);
            },
            hideOverlay: _ =>
            {
                if (Interlocked.Exchange(ref blockNextHide, 0) == 1)
                {
                    hideEntered.Set();
                    releaseHide.Wait(TimeSpan.FromSeconds(5));
                }
                Interlocked.Increment(ref hideCalls);
                visibleState = false;
                return new WindowsCommandResult(true);
            }))
        {
            var sessionId = Guid.NewGuid();
            session.ObserveGestureLifecycle(new MouseGestureEventPayload(
                Phase: "started",
                SessionId: sessionId,
                Pattern: "R",
                TargetWindowHandle: 0x1001,
                TargetFocusWindowHandle: 0x1001,
                TargetProcessId: 1234,
                TargetProcessName: "chrome",
                CursorX: 400,
                CursorY: 400,
                CursorMonitorDpi: 96,
                CursorMonitor: null));

            var prepareEnvelope = ProtocolEnvelope.Create("platform_command", new
            {
                Command = MouseGestureContract.Command,
                Data = new
                {
                    Action = "prepare_overlay",
                    WindowHandle = 0x7777L,
                    X = 0,
                    Y = 0,
                    Width = 2560,
                    Height = 1400,
                    Visible = true,
                    Generation = 1UL,
                    SessionId = sessionId
                }
            });

            var prepareTask = Task.Run(() => session.DispatchAsync(prepareEnvelope, CancellationToken.None));
            Assert(prepareEntered.Wait(TimeSpan.FromSeconds(2)), "prepareOverlay should enter");

            try
            {
                var observeSw = System.Diagnostics.Stopwatch.StartNew();
                var observeTask = Task.Run(() =>
                {
                    session.ObserveGestureLifecycle(new MouseGestureEventPayload(
                        Phase: "trail",
                        SessionId: sessionId,
                        Pattern: "R",
                        TargetWindowHandle: 0x1001,
                        TargetFocusWindowHandle: 0x1001,
                        TargetProcessId: 1234,
                        TargetProcessName: "chrome",
                        CursorX: 460,
                        CursorY: 400,
                        CursorMonitorDpi: 96,
                        CursorMonitor: null));
                    session.ObserveGestureLifecycle(new MouseGestureEventPayload(
                        Phase: "committed",
                        SessionId: sessionId,
                        Pattern: "R",
                        TargetWindowHandle: 0x1001,
                        TargetFocusWindowHandle: 0x1001,
                        TargetProcessId: 1234,
                        TargetProcessName: "chrome",
                        CursorX: 520,
                        CursorY: 400,
                        CursorMonitorDpi: 96,
                        CursorMonitor: null));
                });
                var observeCompleted = observeTask.Wait(TimeSpan.FromMilliseconds(250));
                observeSw.Stop();
                Assert(observeCompleted,
                    $"ObserveGestureLifecycle blocked for >250ms while PrepareOverlay was stalled in Win32 (WH_MOUSE_LL freeze)");
            }
            finally
            {
                releasePrepare.Set();
            }

            var prepareResult = await prepareTask.WaitAsync(TimeSpan.FromSeconds(2));
            Assert(prepareResult.Success, "prepareTask should complete cleanly");
            Assert(!visibleState && Volatile.Read(ref hideCalls) >= 1,
                $"overlay shown after gesture committed in flight must be auto-hidden immediately: visible={visibleState}, hides={Volatile.Read(ref hideCalls)}");

            // 2. Stalled HideOverlay must NEVER block a subsequent gesture's ObserveGestureLifecycle either.
            var session2 = Guid.NewGuid();
            session.ObserveGestureLifecycle(new MouseGestureEventPayload(
                Phase: "started",
                SessionId: session2,
                Pattern: "D",
                TargetWindowHandle: 0x1001,
                TargetFocusWindowHandle: 0x1001,
                TargetProcessId: 1234,
                TargetProcessName: "chrome",
                CursorX: 300,
                CursorY: 300,
                CursorMonitorDpi: 96,
                CursorMonitor: null));
            var prepare2 = ProtocolEnvelope.Create("platform_command", new
            {
                Command = MouseGestureContract.Command,
                Data = new
                {
                    Action = "prepare_overlay",
                    WindowHandle = 0x7777L,
                    X = 0,
                    Y = 0,
                    Width = 2560,
                    Height = 1400,
                    Visible = true,
                    Generation = 2UL,
                    SessionId = session2
                }
            });
            Assert((await session.DispatchAsync(prepare2, CancellationToken.None)).Success, "second prepare succeeds");

            releaseHide.Reset();
            Volatile.Write(ref blockNextHide, 1);
            var hide2 = ProtocolEnvelope.Create("platform_command", new
            {
                Command = MouseGestureContract.Command,
                Data = new { Action = "hide_overlay", WindowHandle = 0x7777L, Generation = 3UL }
            });
            var hideTask = Task.Run(() => session.DispatchAsync(hide2, CancellationToken.None));
            Assert(hideEntered.Wait(TimeSpan.FromSeconds(2)), "hideOverlay should enter");
            try
            {
                var session3 = Guid.NewGuid();
                var observeDuringHide = Task.Run(() =>
                {
                    session.ObserveGestureLifecycle(new MouseGestureEventPayload(
                        Phase: "started",
                        SessionId: session3,
                        Pattern: "L",
                        TargetWindowHandle: 0x1001,
                        TargetFocusWindowHandle: 0x1001,
                        TargetProcessId: 1234,
                        TargetProcessName: "chrome",
                        CursorX: 250,
                        CursorY: 300,
                        CursorMonitorDpi: 96,
                        CursorMonitor: null));
                });
                Assert(observeDuringHide.Wait(TimeSpan.FromMilliseconds(250)),
                    "ObserveGestureLifecycle blocked while HideOverlay was stalled in Win32 (WH_MOUSE_LL freeze)");
            }
            finally
            {
                releaseHide.Set();
            }
            Assert((await hideTask.WaitAsync(TimeSpan.FromSeconds(2))).Success, "hideTask should complete cleanly");
        }

        // 3. PrepareGestureOverlayWindow must normalize GWL_STYLE to WS_POPUP without caption/thickframe chrome.
        var styleCheck = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var sta = new Thread(() =>
        {
            try
            {
                using var form = new System.Windows.Forms.Form
                {
                    ShowInTaskbar = false,
                    StartPosition = System.Windows.Forms.FormStartPosition.Manual,
                    Bounds = new System.Drawing.Rectangle(-32000, -32000, 32, 32),
                };
                var hwnd = form.Handle.ToInt64();
                var prepared = WindowsPlatformAdapter.PrepareGestureOverlayWindow(hwnd, -32000, -32000, 64, 64, visible: true);
                Assert(prepared.Success, $"PrepareGestureOverlayWindow failed: {prepared.Error} ({prepared.NativeErrorCode})");
                var baseStyle = NativeOverlayGetWindowLongPtrW(new IntPtr(hwnd), -16).ToInt64() & 0xFFFF_FFFFL;
                const long wsPopup = 0x8000_0000L;
                const long disallowedFrame = 0x40CF_0000L;
                Assert((baseStyle & wsPopup) == wsPopup && (baseStyle & disallowedFrame) == 0,
                    $"gesture overlay GWL_STYLE must set WS_POPUP and strip overlapped frame chrome, got 0x{baseStyle:X8}");
                Assert(WindowsPlatformAdapter.HasClickThroughOverlayStyles(hwnd),
                    "gesture overlay must satisfy popup + click-through styles");
                var hidden = WindowsPlatformAdapter.HideGestureOverlayWindow(hwnd);
                Assert(hidden.Success && !NativeOverlayIsWindowVisible(new IntPtr(hwnd)),
                    "gesture overlay must be hidden before releasing its owner");
                styleCheck.SetResult();
            }
            catch (Exception error)
            {
                styleCheck.SetException(error);
            }
        });
        sta.SetApartmentState(ApartmentState.STA);
        sta.Start();
        await styleCheck.Task.WaitAsync(TimeSpan.FromSeconds(5));
        Assert(sta.Join(TimeSpan.FromSeconds(5)), "gesture overlay STA must destroy the window and exit");

        // 4. WH_MOUSE_LL callback must never call SetWindowsHookExW/UnhookWindowsHookEx synchronously
        //    when the hook message loop is active; it posts WmAppSyncKeyboardHook instead.
        var syncKbInstalls = 0;
        var syncKbUninstalls = 0;
        var postedMessages = new List<(uint ThreadId, uint Msg)>();
        using (var hookMonitor = new MouseGestureHookMonitor(
            desktopProcessId: 999,
            publish: _ => { },
            log: new NullPlatformLog(),
            resolvePointerTarget: (_, _) => Target(),
            isAnyModifierKeyHeld: () => false,
            installKeyboardHook: () => { Interlocked.Increment(ref syncKbInstalls); return new IntPtr(0x2000); },
            uninstallKeyboardHook: _ => { Interlocked.Increment(ref syncKbUninstalls); },
            postThreadMessage: (tid, msg) => { postedMessages.Add((tid, msg)); return true; }))
        {
            hookMonitor.ConfigureStateMachineForTest(ActiveConfig());
            hookMonitor.SetHookThreadIdForTest(4321u);

            const int wmRButtonDown = 0x0204;
            const int wmRButtonUp = 0x0205;
            const uint wmAppSyncKeyboardHook = 0x8002;

            var down = hookMonitor.ProcessMouseHookForTest(wmRButtonDown, new MouseGestureHookMonitor.MsLlHookStruct
            {
                Pt = new MouseGestureHookMonitor.NativePoint { X = 300, Y = 300 }
            });
            Assert(down.Swallow && hookMonitor.IsGesturePendingOrActiveForTest, "right-down enters Pending");
            Assert(Volatile.Read(ref syncKbInstalls) == 0 && !hookMonitor.IsKeyboardHookInstalledForTest,
                "WH_MOUSE_LL callback must not synchronously install WH_KEYBOARD_LL");
            Assert(postedMessages.Count == 1 && postedMessages[0] == (4321u, wmAppSyncKeyboardHook),
                $"WH_MOUSE_LL callback must post WmAppSyncKeyboardHook to hook thread, posted={postedMessages.Count}");

            var up = hookMonitor.ProcessMouseHookForTest(wmRButtonUp, new MouseGestureHookMonitor.MsLlHookStruct
            {
                Pt = new MouseGestureHookMonitor.NativePoint { X = 300, Y = 300 }
            });
            Assert(up.ReplayTriggerClick && !hookMonitor.IsGesturePendingOrActiveForTest, "short right-up replays cleanly");
            Assert(Volatile.Read(ref syncKbInstalls) == 0 && Volatile.Read(ref syncKbUninstalls) == 0,
                "short right-click inside WH_MOUSE_LL callback performs zero synchronous keyboard hook installs/uninstalls");
        }
    }

    [System.Runtime.InteropServices.DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW", SetLastError = true)]
    private static extern IntPtr NativeOverlayGetWindowLongPtrW(IntPtr hWnd, int nIndex);

    [System.Runtime.InteropServices.DllImport("user32.dll", EntryPoint = "IsWindowVisible")]
    [return: System.Runtime.InteropServices.MarshalAs(System.Runtime.InteropServices.UnmanagedType.Bool)]
    private static extern bool NativeOverlayIsWindowVisible(IntPtr hWnd);

    private static void Assert(bool condition, string message)
    {
        if (!condition)
        {
            throw new InvalidOperationException($"MouseGestureTests assertion failed: {message}");
        }
    }
}
