using System.Collections.Concurrent;
using System.Text.Json;
using System.Threading.Channels;
using System.Windows.Forms;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;

namespace NxTools.PlatformHost.Tests;

internal static class IdleResourceConvergenceTests
{
    private static void Assert(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }

    private sealed class RecordingLog : IPlatformLog
    {
        public readonly ConcurrentQueue<(string Level, string EventName, Guid? CorrelationId, IReadOnlyDictionary<string, object?>? Fields)> Entries = new();
        public void Write(string level, string eventName, Guid? correlationId = null, IReadOnlyDictionary<string, object?>? fields = null)
            => Entries.Enqueue((level, eventName, correlationId, fields));
    }

    internal static async Task MonitorParentInvalidAndExitedCancelsShutdown()
    {
        var log = new RecordingLog();
        using var shutdown = new CancellationTokenSource();
        await global::NxTools.PlatformHost.Program.MonitorParentAsync(int.MaxValue, shutdown, log);
        Assert(shutdown.IsCancellationRequested, "invalid parent PID must cancel shutdown immediately");
        Assert(log.Entries.Any(e => e.EventName == "process.parent_monitor_ended"),
            "invalid parent PID must emit process.parent_monitor_ended structured log");

        var canceledLog = new RecordingLog();
        using var alreadyCanceled = new CancellationTokenSource();
        alreadyCanceled.Cancel();
        await global::NxTools.PlatformHost.Program.MonitorParentAsync(Environment.ProcessId, alreadyCanceled, canceledLog);
        Assert(!canceledLog.Entries.Any(e => e.Level == "warning"),
            "normal shutdown cancellation must not log a monitor failure warning");
    }

    internal static async Task ArchiveEntryAuthorizationTimerTracksActiveGrants()
    {
        var now = new DateTimeOffset(2026, 12, 6, 12, 0, 0, TimeSpan.Zero);
        var root = Path.Combine(Path.GetTempPath(), $"archive-product-{Guid.NewGuid():D}");
        Directory.CreateDirectory(root);
        try
        {
            await using var session = ArchiveEntrySession.ForOwnedTestPackage(root, NullPlatformLog.Instance, () => now);
            Assert(!session.IsAuthorizationTimerRunningForFixture,
                "archive authorization timer must be stopped initially when authorizations is empty");

            var op1 = Guid.NewGuid();
            var op2 = Guid.NewGuid();
            var sharedSession = Guid.NewGuid();
            var source = new ArchiveBrowserSource("v1:test", new uint[32], 12, 1);
            var browser = new ArchiveBrowserContext(Guid.NewGuid(), "Zip", "", source);
            var cmd1 = new ArchiveEntryCommand
            {
                Version = 1, OperationId = op1, SessionId = sharedSession, Generation = 1,
                Action = "authorize", Path = "secret.txt", Browser = browser
            };
            var cmd2 = new ArchiveEntryCommand
            {
                Version = 1, OperationId = op2, SessionId = sharedSession, Generation = 1,
                Action = "authorize", Path = "other.txt", Browser = browser
            };
            var secret = "pw"u8.ToArray();

            session.GrantAuthorizationForFixture(cmd1, secret, TimeSpan.FromSeconds(10));
            Assert(session.AuthorizationCountForFixture == 1 && session.IsAuthorizationTimerRunningForFixture,
                "authorization timer must start when first authorization is granted");

            session.GrantAuthorizationForFixture(cmd2, secret, TimeSpan.FromSeconds(2));
            Assert(session.AuthorizationCountForFixture == 2 && session.IsAuthorizationTimerRunningForFixture,
                "authorization timer remains active while multiple grants exist");

            Assert(session.RevokeAuthorizationForFixture(cmd1), "first grant revokes cleanly");
            Assert(session.AuthorizationCountForFixture == 1 && session.IsAuthorizationTimerRunningForFixture,
                "authorization timer stays active while one grant remains");

            now = now.AddSeconds(5);
            session.ExpireAuthorizationsForFixture();
            Assert(session.AuthorizationCountForFixture == 0 && !session.IsAuthorizationTimerRunningForFixture,
                "authorization timer must stop immediately once last authorization expires or is revoked");
        }
        finally
        {
            if (Directory.Exists(root)) Directory.Delete(root, recursive: true);
        }
    }

    internal static async Task ProcessWindowPickExitsOnIdleAndRelaunches()
    {
        var native = new FakePickNative();
        var controller = new ProcessWindowPickController(native, _ => true, NullPlatformLog.Instance);
        using var coordinator = new ProcessWindowPickCoordinator(controller);
        Assert(!coordinator.IsLoopRunningForTest,
            "window pick STA loop must not exist before first ExecuteAsync");

        var sessionId = Guid.NewGuid();
        var first = await coordinator.ExecuteAsync(new ProcessWindowPickCommand("cancel", sessionId), 42, CancellationToken.None);
        Assert(first.Success, "first cancel command executes cleanly");

        await WaitUntil(() => !coordinator.IsLoopRunningForTest, TimeSpan.FromSeconds(3),
            "window pick STA loop must exit once pending queue is empty and controller is unoccupied");

        var second = await coordinator.ExecuteAsync(new ProcessWindowPickCommand("cancel", Guid.NewGuid()), 42, CancellationToken.None);
        Assert(second.Success, "window pick coordinator must lazily relaunch on subsequent ExecuteAsync");

        await WaitUntil(() => !coordinator.IsLoopRunningForTest, TimeSpan.FromSeconds(3),
            "relaunched window pick STA loop must retire cleanly when idle again");
    }

    internal static async Task FloatingAssistantStartsLazilyAndRetiresOnRetire()
    {
        var peer = (uint)Environment.ProcessId;
        using var coordinator = new FloatingAssistantCoordinator(peer, _ => true, NullPlatformLog.Instance);
        Assert(!coordinator.IsLoopRunningForTest,
            "floating assistant STA thread must not start during idle construction");

        using var forms = new PumpedFloatingForms();
        var sourceHandle = forms.Source;
        var rendererHandle = forms.Renderer;

        var sessionId = Guid.NewGuid();
        ProtocolEnvelope Envelope(string op) => ProtocolEnvelope.Create("platform_command", new
        {
            command = "floating_assistant",
            data = new FloatingAssistantCommand(1, sessionId, 1, rendererHandle.ToInt64(), sourceHandle.ToInt64(),
                peer, op, 100, 100, 80, 90, false, false, null)
        });

        var prepare = await coordinator.Dispatch(Envelope("prepare"));
        Assert(prepare.Success, $"floating prepare should succeed on owned forms (error={prepare.Error}, native={prepare.NativeErrorCode})");
        Assert(coordinator.IsLoopRunningForTest, "floating assistant STA thread runs while session lease is active");

        var retire = await coordinator.Dispatch(Envelope("retire"));
        Assert(retire.Success, "floating retire should succeed");
        await WaitUntil(() => !coordinator.IsLoopRunningForTest, TimeSpan.FromSeconds(3),
            "floating assistant STA thread must retire cleanly after lease ends and drops are empty");

        sessionId = Guid.NewGuid();
        var prepareAgain = await coordinator.Dispatch(Envelope("prepare"));
        Assert(prepareAgain.Success, "floating assistant STA thread must relaunch lazily for a new session");
        Assert((await coordinator.Dispatch(Envelope("retire"))).Success, "second session retires cleanly");
        await WaitUntil(() => !coordinator.IsLoopRunningForTest, TimeSpan.FromSeconds(3),
            "floating assistant STA thread must retire again after second session");
    }

    internal static Task EventWindowPointerMonitorAndHooksActivateOnDemand()
    {
        var events = Channel.CreateUnbounded<WindowsPlatformEvent>();
        var timerStarts = 0;
        var timerKills = 0;
        var hookInstalls = new Dictionary<uint, IntPtr>();
        var nextHook = 100;
        var unhookCalls = 0;
        var visibleWindows = new HashSet<long> { 2002 };

        var window = new WindowsPlatformAdapter.EventWindow(
            events.Writer,
            NullPlatformLog.Instance,
            _ => null,
            a => a(),
            a => a(),
            _ => true);
        window.ConfigureOnDemandSeamsForTest(
            installHook: eventType =>
            {
                var handle = new IntPtr(++nextHook);
                hookInstalls[eventType] = handle;
                return handle;
            },
            uninstallHook: _ => unhookCalls++,
            setTimer: (_, _) => { timerStarts++; return true; },
            killTimer: _ => { timerKills++; return true; },
            isWindowVisible: handle => visibleWindows.Contains(handle));

        Assert(window.ActiveOptionalWindowHookCountForTest == 0 && !window.IsPointerMonitorTimerActiveForTest,
            "idle EventWindow must have zero optional WinEvent hooks and inactive pointer monitor timer");

        // Non-popup windows (main/notification) must not activate pointer monitoring.
        window.RegisterNonPointerMonitoredWindow(1001);
        window.SetPointerMonitorSurface(1001, true);
        Assert(!window.IsPointerMonitorTimerActiveForTest && timerStarts == 0,
            "showing main or notification window must not start PointerMonitorTimerId");

        // Popup visibility starts PointerMonitorTimerId and hiding/closing stops it immediately.
        window.SetPointerMonitorSurface(2002, true);
        Assert(window.IsPointerMonitorTimerActiveForTest && timerStarts == 1,
            "showing popup surface must start PointerMonitorTimerId");

        // Simulated OS window destruction/hide without explicit SetWindowVisibility(false).
        visibleWindows.Remove(2002);
        window.MonitorPointerPressForTest();
        Assert(!window.IsPointerMonitorTimerActiveForTest && timerKills == 1,
            "hidden/destroyed popup must prune surface and stop PointerMonitorTimerId immediately");

        // Context menu session activates and releases PointerMonitorTimerId.
        var menuId = Guid.NewGuid();
        window.SetContextMenuPointerMonitor(menuId, true);
        Assert(window.IsPointerMonitorTimerActiveForTest && timerStarts == 2,
            "active native context menu must start PointerMonitorTimerId");
        window.SetContextMenuPointerMonitor(menuId, false);
        Assert(!window.IsPointerMonitorTimerActiveForTest && timerKills == 2,
            "closing native context menu must stop PointerMonitorTimerId");

        // Optional WinEvent hooks install for file-dialog search/auto-switch and unhook on disable.
        window.SetFileDialogAndSwitchEnabledForTest(true, false);
        Assert(window.ActiveOptionalWindowHookCountForTest == 8,
            $"file dialog search should install 8 window/object hooks (got {window.ActiveOptionalWindowHookCountForTest})");
        window.SetFileDialogAndSwitchEnabledForTest(false, false);
        Assert(window.ActiveOptionalWindowHookCountForTest == 0 && unhookCalls == 8,
            "disabling file dialog search and auto-switch must unhook all 8 optional hooks");

        // Taskbar overlay placement activates window + MoveSizeEnd hooks and cleans up on forget.
        window.TrackTaskbarOverlayPlacement(
            new PlaceTaskbarProgressOverlayCommand(3003, true, true, "bottom_right", 1, 1, 200, 40),
            Guid.NewGuid(),
            null);
        Assert(window.ActiveOptionalWindowHookCountForTest == 7,
            $"taskbar overlay should install 7 hooks (got {window.ActiveOptionalWindowHookCountForTest})");
        window.SetPointerMonitorSurface(3003, true);
        Assert(!window.IsPointerMonitorTimerActiveForTest,
            "taskbar overlay window must remain excluded from pointer click-away monitoring");
        window.ForgetTaskbarOverlayPlacement(3003);
        Assert(window.ActiveOptionalWindowHookCountForTest == 0,
            "forgetting taskbar overlay must unhook all optional hooks when no other consumer is active");

        return Task.CompletedTask;
    }

    internal static Task ElevatedNavigationRemainsIdleUntilDemand()
    {
        var requests = new BlockingCollection<ElevatedDirectoryHelperRequestedEvent>();
        var platform = new ElevatedInputClientPlatform();
        using var client = new ElevatedDirectoryNavigationClient(requests.Add, NullPlatformLog.Instance, platform);
        Assert(requests.Count == 0 && !client.HasPendingOrConnectedRendezvousForTest,
            "ElevatedDirectoryNavigationClient must not launch elevated helper during construction");

        client.ConfigureInput(new ElevatedInputConfiguration(99, new(true, false, QuickLaunchTriggerKind.DoubleControl, 1), Guid.NewGuid()));
        Assert(requests.Count == 0 && !client.HasPendingOrConnectedRendezvousForTest,
            "idle ConfigureInput must not eagerly launch elevated helper");

        var events = Channel.CreateUnbounded<WindowsPlatformEvent>();
        var demandCount = 0;
        var window = new WindowsPlatformAdapter.EventWindow(
            events.Writer,
            NullPlatformLog.Instance,
            _ => null,
            a => a(),
            a => a(),
            _ => true,
            elevatedDirectoryNavigation: client);
        window.ConfigureOnDemandSeamsForTest(elevatedDemand: () => demandCount++);

        // Non-elevated or idle foreground change must not request elevated helper.
        window.ProcessForegroundForTest(new ForegroundContext(100, 200, (uint)Environment.ProcessId, "explorer.exe", "Explorer"));
        Assert(demandCount == 0 && requests.Count == 0,
            "ordinary non-elevated foreground change must never trigger elevated helper demand");

        client.EnsureElevatedDemand();
        Assert(requests.Count == 1, "explicit elevated demand triggers rendezvous once");
        return Task.CompletedTask;
    }

    private static async Task WaitUntil(Func<bool> predicate, TimeSpan timeout, string message)
    {
        var deadline = DateTime.UtcNow + timeout;
        while (!predicate())
        {
            if (DateTime.UtcNow >= deadline) throw new InvalidOperationException(message);
            await Task.Delay(15);
        }
    }

    private sealed class PumpedFloatingForms : IDisposable
    {
        private readonly Thread _thread;
        private readonly TaskCompletionSource<(IntPtr Source, IntPtr Renderer)> _ready = new(TaskCreationOptions.RunContinuationsAsynchronously);
        private ApplicationContext? _context;
        internal IntPtr Source { get; }
        internal IntPtr Renderer { get; }

        private sealed class NativePopupHost : NativeWindow, IDisposable
        {
            internal NativePopupHost(int x, int y, int width, int height)
            {
                CreateHandle(new CreateParams
                {
                    Caption = "NxTools.Tests.FloatingHost",
                    Style = unchecked((int)0x80000000),
                    ExStyle = 0x08000080,
                    X = x,
                    Y = y,
                    Width = width,
                    Height = height,
                });
            }
            public void Dispose() => DestroyHandle();
        }

        internal PumpedFloatingForms()
        {
            _thread = new Thread(() =>
            {
                using var source = new NativePopupHost(50, 50, 40, 40);
                using var renderer = new NativePopupHost(100, 100, 80, 80);
                using var context = new ApplicationContext();
                _context = context;
                _ready.TrySetResult((source.Handle, renderer.Handle));
                Application.Run(context);
            }) { IsBackground = true, Name = "NxTools.Tests.FloatingForms" };
            _thread.SetApartmentState(ApartmentState.STA);
            _thread.Start();
            (Source, Renderer) = _ready.Task.WaitAsync(TimeSpan.FromSeconds(5)).GetAwaiter().GetResult();
        }

        public void Dispose()
        {
            var context = _context;
            if (context is not null)
            {
                try { context.ExitThread(); } catch { }
            }
            _thread.Join(TimeSpan.FromSeconds(2));
        }
    }

    private sealed class FakePickNative : IProcessWindowPickNative
    {
        public long ElapsedMilliseconds => 0;
        public bool ValidateOwners(long source, long overlay, uint peer) => true;
        public ProcessPickViewport GetViewport() => new(0, 0, 800, 600);
        public void PrepareOverlay(long overlay, ProcessPickViewport viewport) { }
        public void ShowOverlay(long overlay) { }
        public void HideOverlay(long overlay) { }
        public void InstallHooks(Func<ProcessPickInput, long, bool> input, long source, long overlay) { }
        public void HideSourceWindows(long source, long overlay, uint peer) { }
        public void RestoreSourceWindows() { }
        public void RemoveHooks() { }
        public bool IsPressed(ProcessPickInput input) => false;
        public ProcessPickWindow? HitTest(long source, long overlay) => null;
        public ProcessPickWindow? ReadWindow(long handle, long source, long overlay) => null;
        public string? ResolveProcess(uint pid, out int error) { error = 0; return null; }
    }
}
