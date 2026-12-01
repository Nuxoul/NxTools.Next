using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;
using NxTools.PlatformHost.Windows.MouseGestures;

namespace NxTools.PlatformHost.Tests;

internal static class MouseGestureTests
{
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
        return Task.CompletedTask;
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

    private static void Assert(bool condition, string message)
    {
        if (!condition)
        {
            throw new InvalidOperationException($"MouseGestureTests assertion failed: {message}");
        }
    }
}
