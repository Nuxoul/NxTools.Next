using System.Collections.Concurrent;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Threading.Channels;
using System.Windows.Forms;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;
using NxTools.PlatformHost.Windows.DesktopManagement;

namespace NxTools.PlatformHost.Tests;

internal static class DesktopDrawerPrerequisiteTests
{
    private static readonly TimeSpan Deadline = TimeSpan.FromSeconds(10);
    private const BindingFlags PrivateInstance = BindingFlags.Instance | BindingFlags.NonPublic;

    internal static async Task StrictClientWire()
    {
        await using var moves = new DesktopMoveCoordinator((_, _, _) => throw new InvalidOperationException());
        await using var session = new DesktopManagementSession((uint)Environment.ProcessId, moves, NullPlatformLog.Instance);
        var good = Data(71, new(-300, -200, -100, -150));
        Check(DesktopManagementContract.Parse(Command(good)) is DesktopManagementCommand.ApplyClientBounds,
            "Exact client bounds wire was not admitted.");
        foreach (var name in good.Select(pair => pair.Key))
        {
            var missing = (JsonObject)good.DeepClone();
            missing.Remove(name);
            Check(DesktopManagementContract.Parse(Command(missing)) is null, "Missing client field was accepted.");
        }
        foreach (var (field, value) in new (string, JsonNode?)[]
        {
            ("version", 2), ("session_id", Guid.Empty.ToString()), ("operation_id", Guid.Empty.ToString()),
            ("generation", 0), ("source_window_handle", 0), ("source_process_id", 0), ("topmost", "true"), ("extra", true),
            ("bounds", new JsonObject { ["left"] = 0, ["top"] = 0, ["right"] = 0, ["bottom"] = 1 }),
            ("bounds", new JsonObject { ["left"] = int.MinValue, ["top"] = 0, ["right"] = int.MaxValue, ["bottom"] = 1 }),
            ("bounds", new JsonObject { ["left"] = 0, ["top"] = 0, ["right"] = 10, ["bottom"] = 10, ["extra"] = 0 }),
        })
        {
            var bad = (JsonObject)good.DeepClone();
            bad[field] = value;
            Check(await session.Dispatch(Command(bad)) is { Success: false, Error: "desktop_management_invalid_request" },
                "Invalid client shape reached Windows.");
        }
    }

    internal static async Task OwnedClientReadbackAndPeer()
    {
        using var window = new OwnedWindow();
        var foreground = GetForegroundWindow();
        await using var moves = new DesktopMoveCoordinator((_, _, _) => throw new InvalidOperationException());
        await using var session = new DesktopManagementSession((uint)Environment.ProcessId, moves, NullPlatformLog.Instance);
        var bounds = new DesktopRect(-470, -240, -238, -199);
        var data = Data(window.Handle.ToInt64(), bounds);
        var claimedPeer = (JsonObject)data.DeepClone();
        claimedPeer["source_process_id"] = Environment.ProcessId + 1;
        Check(await session.Dispatch(Command(claimedPeer)) is { Success: false, NativeErrorCode: 5 }, "Claimed PID bypassed real peer.");
        await using var wrongPeer = new DesktopManagementSession((uint)Environment.ProcessId + 1, moves, NullPlatformLog.Instance);
        Check(await wrongPeer.Dispatch(Command(claimedPeer)) is { Success: false, NativeErrorCode: 5 }, "Foreign HWND owner was accepted.");
        foreach (var target in new[] { bounds, new DesktopRect(70, 80, 490, 400), bounds })
        {
            var request = Data(window.Handle.ToInt64(), target);
            var result = await session.Dispatch(Command(request)).WaitAsync(Deadline);
            Check(result.Success, "Owned hidden client apply failed: " + result.Error);
            var reply = JsonSerializer.Deserialize<DesktopClientBoundsReply>(result.Data!, JsonDefaults.Options)!;
            Check(reply.ActualBounds == target && reply.ActualBounds == ReadClient(window.Handle) && !reply.Visible && reply.Dpi >= 48 &&
                reply.SourceWindowHandle == window.Handle.ToInt64() && reply.OperationId == request["operation_id"]!.GetValue<Guid>() &&
                reply.SessionId == request["session_id"]!.GetValue<Guid>() && reply.Generation == 7 &&
                reply.OuterBounds.Left != target.Left && reply.OuterBounds.Top != target.Top,
                "Reply was cached/requested/outer-origin geometry, or lost identity.");
            Check(!IsWindowVisible(window.Handle) && GetForegroundWindow() == foreground &&
                (GetWindowLongPtrW(window.Handle, -20).ToInt64() & 0x08000000) != 0,
                "Applying client bounds showed/activated the passive window or removed policy.");
        }
        window.ClampWidth = true;
        var mismatched = await session.Dispatch(Command(Data(window.Handle.ToInt64(), new(70, 80, 490, 400)))).WaitAsync(Deadline);
        var measured = JsonSerializer.Deserialize<DesktopClientBoundsReply>(mismatched.Data!, JsonDefaults.Options)!;
        Check(mismatched is { Success: false, Error: "desktop_management_bounds_mismatch", NativeErrorCode: 13 } &&
            measured.ActualBounds == ReadClient(window.Handle) && measured.ActualBounds.Right - measured.ActualBounds.Left != 420,
            "A native receiver that refuses the client size was reported as applied.");
    }

    internal static async Task AppliesBottomDesktopZOrderWithoutTopmost()
    {
        using var normal = new OwnedWindow(exStyle: 0x08000080);
        using var drawer = new OwnedWindow(exStyle: 0x08000088); // WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST
        _ = ShowWindow(normal.Handle, 8);
        Check((GetWindowLongPtrW(drawer.Handle, -20).ToInt64() & 0x00000008L) != 0,
            "Fixture did not start topmost.");
        await using var moves = new DesktopMoveCoordinator((_, _, _) => throw new InvalidOperationException());
        await using var session = new DesktopManagementSession((uint)Environment.ProcessId, moves, NullPlatformLog.Instance);
        var result = await session.Dispatch(Command(Data(drawer.Handle.ToInt64(), new(120, 120, 480, 440)))).WaitAsync(Deadline);
        Check(result.Success, "Bottom Z-order bounds apply failed: " + result.Error);
        _ = ShowWindow(drawer.Handle, 4); // SW_SHOWNOACTIVATE
        Check((GetWindowLongPtrW(drawer.Handle, -20).ToInt64() & 0x00000008L) == 0,
            "Drawer retained WS_EX_TOPMOST after bounds apply.");
        var belowNormal = false;
        for (var cursor = GetWindow(normal.Handle, 2); cursor != 0; cursor = GetWindow(cursor, 2))
        {
            if (cursor == drawer.Handle) { belowNormal = true; break; }
        }
        Check(belowNormal, "Drawer was not placed behind normal windows at HWND_BOTTOM.");

        // Expanding promotes the drawer panel to HWND_TOPMOST above normal windows without activation.
        var expandedResult = await session.Dispatch(Command(Data(drawer.Handle.ToInt64(), new(100, 100, 520, 480), topmost: true))).WaitAsync(Deadline);
        Check(expandedResult.Success, "Expanded topmost bounds apply failed: " + expandedResult.Error);
        Check((GetWindowLongPtrW(drawer.Handle, -20).ToInt64() & 0x00000008L) != 0,
            "Expanded drawer did not acquire WS_EX_TOPMOST.");
        var aboveNormal = false;
        for (var cursor = GetWindow(drawer.Handle, 2); cursor != 0; cursor = GetWindow(cursor, 2))
        {
            if (cursor == normal.Handle) { aboveNormal = true; break; }
        }
        Check(aboveNormal, "Expanded topmost drawer was not placed above normal windows.");

        // Collapsing back strips WS_EX_TOPMOST and returns the edge tab to HWND_BOTTOM.
        var collapsedAgain = await session.Dispatch(Command(Data(drawer.Handle.ToInt64(), new(120, 120, 152, 240), topmost: false))).WaitAsync(Deadline);
        Check(collapsedAgain.Success, "Collapsed bottom bounds apply failed: " + collapsedAgain.Error);
        Check((GetWindowLongPtrW(drawer.Handle, -20).ToInt64() & 0x00000008L) == 0,
            "Collapsed drawer retained WS_EX_TOPMOST after collapsing.");
        var belowNormalAgain = false;
        for (var cursor = GetWindow(normal.Handle, 2); cursor != 0; cursor = GetWindow(cursor, 2))
        {
            if (cursor == drawer.Handle) { belowNormalAgain = true; break; }
        }
        Check(belowNormalAgain, "Collapsed drawer did not return behind normal windows at HWND_BOTTOM.");
    }

    internal static async Task ExpandedTopmostRecoversAndDefersWhenOsBlocksTopmost()
    {
        var log = new RecordingLog();
        await using var moves = new DesktopMoveCoordinator((_, _, _) => throw new InvalidOperationException());
        await using var session = new DesktopManagementSession((uint)Environment.ProcessId, moves, log);

        // 1. Combined move+resize+HWND_TOPMOST drops Z-order, but dedicated pure Z-order HWND_TOPMOST succeeds.
        using (var drawer = new OwnedWindow(exStyle: 0x08000088))
        {
            var collapsed = await session.Dispatch(Command(Data(drawer.Handle.ToInt64(), new(120, 120, 152, 240)))).WaitAsync(Deadline);
            Check(collapsed.Success && (GetWindowLongPtrW(drawer.Handle, -20).ToInt64() & 0x00000008L) == 0,
                "Recovery must start from the collapsed bottom placement.");
            drawer.BlockCombinedTopmost = true;
            var target = new DesktopRect(120, 120, 520, 440);
            var recovered = await session.Dispatch(Command(Data(drawer.Handle.ToInt64(), target, topmost: true))).WaitAsync(Deadline);
            Check(recovered.Success, "Expanded bounds apply did not recover topmost via dedicated Z-order pass: " + recovered.Error);
            var reply = JsonSerializer.Deserialize<DesktopClientBoundsReply>(recovered.Data!, JsonDefaults.Options)!;
            Check(reply.ActualBounds == target, "Recovered apply returned mismatched client bounds.");
            Check(drawer.ReceivedZOrderRetry, "Expanded placement did not retry Z-order separately.");
            Check((GetWindowLongPtrW(drawer.Handle, -20).ToInt64() & 0x00000008L) != 0,
                "Dedicated Z-order retry did not acquire WS_EX_TOPMOST.");
            _ = ShowWindow(drawer.Handle, 4);
            Check((GetWindowLongPtrW(drawer.Handle, -20).ToInt64() & 0x00000008L) != 0,
                "Passive reveal must retain the recovered topmost style.");
        }

        // 2. When Windows persistently blocks WS_EX_TOPMOST on an expanded drawer whose client bounds match,
        // Apply succeeds instead of hiding the drawer, and logs desktop_management.bounds.topmost_deferred.
        using (var drawer = new OwnedWindow(exStyle: 0x08000080))
        {
            _ = ShowWindow(drawer.Handle, 4);
            drawer.BlockAllTopmost = true;
            var target = new DesktopRect(140, 140, 560, 460);
            var request = Data(drawer.Handle.ToInt64(), target, topmost: true);
            var deferred = await session.Dispatch(Command(request)).WaitAsync(Deadline);
            Check(deferred.Success, "Expanded bounds apply failed even though client bounds matched: " + deferred.Error);
            var reply = JsonSerializer.Deserialize<DesktopClientBoundsReply>(deferred.Data!, JsonDefaults.Options)!;
            Check(reply.ActualBounds == target && reply.ActualBounds == ReadClient(drawer.Handle),
                "Deferred-topmost reply did not confirm actual client bounds.");
            var opId = request["operation_id"]!.GetValue<Guid>();
            Check(log.Entries.Any(entry => entry.Name == "desktop_management.bounds.topmost_deferred" && entry.Correlation == opId),
                "Deferred topmost did not emit correlated diagnostic warning.");

            // Genuine client geometry mismatch must still fail even when topmost is requested.
            drawer.ClampWidth = true;
            var badSize = await session.Dispatch(Command(Data(drawer.Handle.ToInt64(), new(140, 140, 560, 460), topmost: true))).WaitAsync(Deadline);
            Check(badSize is { Success: false, Error: "desktop_management_bounds_mismatch", NativeErrorCode: 13 },
                "Geometry mismatch was silently accepted when topmost=true.");
        }

        // 3. Collapsed tabs must still strictly fail if WS_EX_TOPMOST cannot be stripped.
        using (var stuckTopmost = new OwnedWindow(exStyle: 0x08000088))
        {
            _ = ShowWindow(stuckTopmost.Handle, 4);
            stuckTopmost.BlockStripTopmost = true;
            var stuck = await session.Dispatch(Command(Data(stuckTopmost.Handle.ToInt64(), new(120, 120, 220, 160), topmost: false))).WaitAsync(Deadline);
            Check(stuck is { Success: false, Error: "desktop_management_bounds_mismatch", NativeErrorCode: 13 },
                "Collapsed tab retained WS_EX_TOPMOST without reporting mismatch.");
        }
    }

    internal static async Task SerialReaderAndRetainedApply()
    {
        using var window = new OwnedWindow();
        var log = new RecordingLog();
        await using var moves = new DesktopMoveCoordinator((_, _, _) => throw new InvalidOperationException());
        await using var session = new DesktopManagementSession((uint)Environment.ProcessId, moves, log);
        await using var pipe = await DesktopManagementSessionTests.ReaderFixture.Connect(session, (uint)Environment.ProcessId, log);
        window.Block = true;
        var request = Command(Data(window.Handle.ToInt64(), new(-350, -150, -120, -110)));
        try
        {
            await pipe.Write(request);
            await window.Entered.Task.WaitAsync(Deadline);
            var later = ProtocolEnvelope.Create("platform_command", new { Command = "read_clipboard_file_drop", Data = new { } });
            await pipe.Write(later);
            var reply = await pipe.Receive();
            Check(reply.CorrelationId == later.Id && reply.Payload.GetProperty("error").GetString() == "invalid_clipboard_data",
                "Native client application blocked the real serial reader.");
            var next = Command(Data(window.Handle.ToInt64(), new(20, 30, 300, 200)));
            await pipe.Write(next);
            reply = await pipe.Receive();
            Check(reply.CorrelationId == next.Id && reply.Payload.GetProperty("error").GetString() == "desktop_management_bounds_busy",
                "A pending apply did not retain its bounded slot.");
            session.Stop();
            var draining = session.DisposeAsync().AsTask();
            Check(!draining.IsCompleted, "Disconnect released an executing native apply.");
            window.Release.TrySetResult();
            await draining.WaitAsync(Deadline);
            reply = await pipe.Receive();
            Check(reply.CorrelationId == request.Id && reply.Payload.GetProperty("success").GetBoolean(), "Original apply lost its actual terminal.");
            Check(await session.Dispatch(next) is { Success: false, Error: "desktop_management_session_retired" }, "Retired session admitted geometry.");
            var entries = log.Entries.ToArray();
            Check(entries.Count(entry => entry.Name == "desktop_management.bounds.started") == 1 &&
                entries.Count(entry => entry.Name == "desktop_management.bounds.completed") == 1 &&
                entries.Where(entry => entry.Name.StartsWith("desktop_management.bounds.", StringComparison.Ordinal))
                    .All(entry => entry.Correlation == request.Payload.GetProperty("data").GetProperty("data").GetProperty("operation_id").GetGuid()),
                "Bounds lifecycle did not preserve operation correlation.");
        }
        finally { window.Release.TrySetResult(); }
    }

    internal static async Task DisconnectHidesOnlyRegisteredDrawers()
    {
        using var drawer = new OwnedWindow();
        using var partial = new OwnedWindow();
        using var unrelated = new OwnedWindow();
        var foreground = GetForegroundWindow();
        await using var moves = new DesktopMoveCoordinator((_, _, _) => throw new InvalidOperationException());
        await using var session = new DesktopManagementSession((uint)Environment.ProcessId, moves, NullPlatformLog.Instance);
        Check((await session.Dispatch(Command(Data(drawer.Handle.ToInt64(), new(-470, -240, -238, -199))))).Success,
            "Drawer registration apply failed.");
        partial.ClampWidth = true;
        Check(await session.Dispatch(Command(Data(partial.Handle.ToInt64(), new(-400, -200, -100, -120)))) is
            { Success: false, Error: "desktop_management_bounds_mismatch" }, "Expected a partial native application.");
        var rejected = Data(unrelated.Handle.ToInt64(), new(-400, -200, -100, -120));
        rejected["source_process_id"] = Environment.ProcessId + 1;
        Check(await session.Dispatch(Command(rejected)) is { Success: false, NativeErrorCode: 5 }, "Claimed peer was admitted.");
        await using var foreign = new DesktopManagementSession((uint)Environment.ProcessId + 1, moves, NullPlatformLog.Instance);
        Check(await foreign.Dispatch(Command(rejected)) is { Success: false, NativeErrorCode: 5 }, "Actual HWND owner was not checked.");
        foreach (var window in new[] { drawer, partial, unrelated }) _ = ShowWindow(window.Handle, 8);
        Check(IsWindowVisible(drawer.Handle) && IsWindowVisible(partial.Handle) && IsWindowVisible(unrelated.Handle),
            "Fixture did not establish visible passive windows.");
        foreign.Stop();
        await foreign.DisposeAsync();
        Check(IsWindowVisible(unrelated.Handle), "Rejected ownership enrolled an unrelated HWND for cleanup.");
        session.Stop();
        await session.DisposeAsync().AsTask().WaitAsync(Deadline);
        Check(!IsWindowVisible(drawer.Handle) && !IsWindowVisible(partial.Handle) && IsWindowVisible(unrelated.Handle) &&
            GetForegroundWindow() == foreground, "Disconnect did not hide only registered drawers without activation.");
    }

    internal static async Task DisconnectDrainsApplyBeforeFinalHide()
    {
        using var drawer = new OwnedWindow();
        using var unrelated = new OwnedWindow();
        _ = ShowWindow(unrelated.Handle, 8);
        var foreground = GetForegroundWindow();
        await using var moves = new DesktopMoveCoordinator((_, _, _) => throw new InvalidOperationException());
        await using var session = new DesktopManagementSession((uint)Environment.ProcessId, moves, NullPlatformLog.Instance);
        drawer.Block = true;
        drawer.ShowOnApply = true;
        var target = new DesktopRect(120, 120, 520, 440);
        var command = Command(Data(drawer.Handle.ToInt64(), target));
        var apply = session.Dispatch(command);
        try
        {
            await drawer.Entered.Task.WaitAsync(Deadline);
            session.Stop();
            var draining = session.DisposeAsync().AsTask();
            Check(!draining.IsCompleted, "Retirement did not retain the active HWND apply.");
            Check(await session.Dispatch(command) is { Success: false, Error: "desktop_management_session_retired" },
                "Retired session accepted another apply.");
            drawer.Release.TrySetResult();
            var result = await apply.WaitAsync(Deadline);
            var reply = result.Data is null ? null : JsonSerializer.Deserialize<DesktopClientBoundsReply>(result.Data, JsonDefaults.Options);
            Check(result.Success && reply is { Visible: true } && reply.ActualBounds == target,
                $"Delayed native apply: {result.Error}, native={result.NativeErrorCode}, visible={reply?.Visible}, client={reply?.ActualBounds}, outer={reply?.OuterBounds}, dpi={reply?.Dpi}.");
            await draining.WaitAsync(Deadline);
            Check(!IsWindowVisible(drawer.Handle) && IsWindowVisible(unrelated.Handle) && GetForegroundWindow() == foreground,
                "A late native application escaped the final disconnect hide.");
        }
        finally { drawer.Release.TrySetResult(); }
    }

    internal static async Task TopologyNotificationRoute()
    {
        var clock = new ManualClock();
        var events = Channel.CreateBounded<WindowsPlatformEvent>(1);
        var log = new RecordingLog();
        using var notifications = new DesktopEnvironmentNotifier((value, token) => events.Writer.WriteAsync(value, token), log, clock);
        var eventOwner = new WindowsPlatformAdapter.EventWindow(events.Writer, log, _ => null, _ => { }, _ => { }, _ => false);
        typeof(WindowsPlatformAdapter.EventWindow).GetField("_desktopEnvironment", PrivateInstance)!.SetValue(eventOwner, notifications);
        var displayChanged = typeof(WindowsPlatformAdapter.EventWindow).GetMethod("OnSystemDisplaySettingsChanged", PrivateInstance)!;
        var preferenceChanged = typeof(WindowsPlatformAdapter.EventWindow).GetMethod("OnSystemUserPreferenceChanged", PrivateInstance)!;
        for (var i = 0; i < 50; i++)
        {
            displayChanged.Invoke(eventOwner, [null, EventArgs.Empty]);
            preferenceChanged.Invoke(eventOwner, [null, new Microsoft.Win32.UserPreferenceChangedEventArgs(Microsoft.Win32.UserPreferenceCategory.Desktop)]);
        }
        Check(clock.Timer.Armed && clock.Timer.Changes == 1 && !events.Reader.TryRead(out _), "Topology burst was not coalesced.");
        clock.Timer.Fire();
        Check(!clock.Timer.Armed && events.Reader.TryRead(out var observed) && observed is DesktopEnvironmentChangedEvent,
            "One topology notification was not published, or a perpetual timer remains.");
        var fact = new DesktopEnvironmentChangedEvent(Guid.NewGuid());
        events.Writer.TryWrite(fact);
        notifications.Signal();
        clock.Timer.Fire();
        for (var i = 0; i < 100; i++) notifications.Signal();
        Check(!clock.Timer.Armed, "Full event queue caused timer polling or another producer.");
        events.Reader.TryRead(out _);
        var recovered = await events.Reader.ReadAsync().AsTask().WaitAsync(Deadline);
        Check(recovered is DesktopEnvironmentChangedEvent, "Queue saturation lost the topology invalidation.");
        // A waiting publication must cancel on owner stop without waiting for a queue slot.
        events.Writer.TryWrite(fact);
        using var stopped = new DesktopEnvironmentNotifier((value, token) => events.Writer.WriteAsync(value, token), log, clock);
        stopped.Signal();
        clock.Timer.Fire();
        stopped.Dispose();
        events.Reader.TryRead(out _);
        Check(!events.Reader.TryRead(out _), "Stopped topology owner published a late event.");

        async Task Forward(bool accepted)
        {
            var source = Channel.CreateBounded<WindowsPlatformEvent>(2);
            var adapter = (WindowsPlatformAdapter)RuntimeHelpers.GetUninitializedObject(typeof(WindowsPlatformAdapter));
            typeof(WindowsPlatformAdapter).GetField("_events", PrivateInstance)!.SetValue(adapter, source);
            var client = new PlatformPipeClient("owned-topology-fixture", adapter, log);
            var outgoing = Channel.CreateBounded<ProtocolEnvelope>(2);
            source.Writer.TryWrite(fact);
            source.Writer.TryWrite(new SystemThemePreferenceChangedEvent(Guid.NewGuid(), false, 0));
            source.Writer.Complete();
            var pump = (Task)typeof(PlatformPipeClient).GetMethod("ForwardEventsAsync", PrivateInstance)!.Invoke(client,
                [outgoing.Writer, new ConcurrentDictionary<Guid, ClipboardCapturedEvent>(), false, null, false, Guid.Empty, accepted, CancellationToken.None])!;
            await pump.WaitAsync(Deadline);
            var frames = new List<ProtocolEnvelope>();
            while (outgoing.Reader.TryRead(out var item)) frames.Add(item);
            Check(frames.Count == (accepted ? 2 : 1), "Actual notification pump did not gate the additive event.");
            if (!accepted) return;
            var envelope = frames[0];
            var payload = envelope.Payload;
            Check(payload.GetProperty("event").GetString() == "desktop_environment_changed" && envelope.CorrelationId == fact.CorrelationId &&
                payload.GetProperty("data").EnumerateObject().Select(field => field.Name).SequenceEqual(new[] { "correlation_id" }) &&
                payload.GetProperty("data").GetProperty("correlation_id").GetGuid() == fact.CorrelationId,
                "Topology notification contains paths/placement or lost correlation.");
        }
        Check(PlatformPipeClient.AcceptsDesktopEnvironment(ProtocolEnvelope.Create("hello_ack", new { AcceptedCapabilities = new[] { "desktop_environment_v1" } })) &&
            !PlatformPipeClient.AcceptsDesktopEnvironment(ProtocolEnvelope.Create("hello_ack", new { AcceptedCapabilities = new[] { "desktop_management_v1" } })),
            "Older desktop-management peers must not receive the new event.");
        await Forward(false);
        await Forward(true);
    }

    private static JsonObject Data(long window, DesktopRect bounds, bool topmost = false) => new()
    {
        ["version"] = 1, ["operation_id"] = Guid.NewGuid(), ["session_id"] = Guid.NewGuid(), ["generation"] = 7,
        ["source_window_handle"] = window, ["source_process_id"] = Environment.ProcessId,
        ["bounds"] = JsonSerializer.SerializeToNode(bounds, JsonDefaults.Options),
        ["topmost"] = topmost,
    };
    private static ProtocolEnvelope Command(JsonObject data) => ProtocolEnvelope.Create("platform_command",
        new { Command = "desktop_management", Data = new { Action = "apply_client_bounds", Data = data } });
    private static DesktopRect ReadClient(nint window)
    {
        Check(GetClientRect(window, out var rect), "Client read failed.");
        var point = new Point();
        Check(ClientToScreen(window, ref point), "Client origin read failed.");
        return new(point.X + rect.Left, point.Y + rect.Top, point.X + rect.Right, point.Y + rect.Bottom);
    }
    private static void Check(bool value, string message) { if (!value) throw new InvalidOperationException(message); }
    private sealed class RecordingLog : IPlatformLog
    {
        internal readonly ConcurrentQueue<(string Name, Guid? Correlation)> Entries = new();
        public void Write(string level, string eventName, Guid? correlationId = null, IReadOnlyDictionary<string, object?>? fields = null) => Entries.Enqueue((eventName, correlationId));
    }
    private sealed class ManualClock : TimeProvider
    {
        internal ManualTimer Timer = null!;
        public override ITimer CreateTimer(TimerCallback callback, object? state, TimeSpan dueTime, TimeSpan period) => Timer = new(callback, state);
    }
    private sealed class ManualTimer(TimerCallback callback, object? state) : ITimer
    {
        internal bool Armed;
        internal int Changes;
        public bool Change(TimeSpan dueTime, TimeSpan period) { Armed = dueTime != Timeout.InfiniteTimeSpan; Changes++; return true; }
        internal void Fire() { if (!Armed) return; Armed = false; callback(state); }
        public void Dispose() => Armed = false;
        public ValueTask DisposeAsync() { Dispose(); return ValueTask.CompletedTask; }
    }
    private sealed class OwnedWindow : NativeWindow, IDisposable
    {
        private readonly Thread owner;
        private int inset = 9;
        internal bool Block;
        internal bool ClampWidth;
        internal bool ShowOnApply;
        internal bool BlockCombinedTopmost;
        internal bool ReceivedZOrderRetry;
        internal bool BlockAllTopmost;
        internal bool BlockStripTopmost;
        internal readonly TaskCompletionSource Entered = new(TaskCreationOptions.RunContinuationsAsynchronously);
        internal readonly TaskCompletionSource Release = new(TaskCreationOptions.RunContinuationsAsynchronously);
        internal OwnedWindow(int exStyle = 0x08000080)
        {
            var ready = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            owner = new Thread(() =>
            {
                _ = SetThreadDpiAwarenessContext(new nint(-4));
                CreateHandle(new CreateParams { Caption = "", Style = unchecked((int)0x80040000), ExStyle = exStyle, X = 50, Y = 50, Width = 180, Height = 100 });
                ready.SetResult();
                Application.Run();
                DestroyHandle();
            }) { IsBackground = true };
            owner.SetApartmentState(ApartmentState.STA);
            owner.Start();
            ready.Task.WaitAsync(Deadline).GetAwaiter().GetResult();
        }
        protected override void WndProc(ref Message message)
        {
            if (message.Msg == 0x46)
            {
                var position = Marshal.PtrToStructure<WindowPosition>(message.LParam);
                // Only the bounds service's move/size pass owns the barrier, not a show or Z-order message.
                if ((position.Flags & 0x0023u) == 0x0020u) // SWP_FRAMECHANGED without NOSIZE or NOMOVE
                {
                    if (Block) { Block = false; Entered.TrySetResult(); Release.Task.WaitAsync(Deadline).GetAwaiter().GetResult(); }
                    if (ShowOnApply) { ShowOnApply = false; position.Flags |= 0x0040; Marshal.StructureToPtr(position, message.LParam, false); }
                    inset = position.X < 0 ? 17 : 9;
                }
                if (ClampWidth) { position.Width = 180; Marshal.StructureToPtr(position, message.LParam, false); }
                var isPureZOrder = (position.Flags & 0x0003u) == 0x0003u; // SWP_NOSIZE | SWP_NOMOVE
                if (BlockCombinedTopmost && (position.Flags & 0x0004u) == 0)
                {
                    if (isPureZOrder) ReceivedZOrderRetry = true;
                    else
                    {
                        position.After = new nint(1); // Keep the collapsed HWND_BOTTOM placement.
                        Marshal.StructureToPtr(position, message.LParam, false);
                    }
                }
                if ((BlockAllTopmost || BlockStripTopmost) && (position.Flags & 0x0004u) == 0)
                {
                    position.Flags |= 0x0004u; // SWP_NOZORDER
                    Marshal.StructureToPtr(position, message.LParam, false);
                }
            }
            if (message.Msg == 0x83)
            {
                var rect = Marshal.PtrToStructure<Rect>(message.LParam);
                rect.Left += inset; rect.Top += inset + 4; rect.Right -= inset; rect.Bottom -= inset;
                Marshal.StructureToPtr(rect, message.LParam, false);
                message.Result = 0;
                return;
            }
            if (message.Msg == 0x10) { Application.ExitThread(); return; }
            base.WndProc(ref message);
        }
        public void Dispose()
        {
            Release.TrySetResult();
            _ = PostMessageW(Handle, 0x10, 0, 0);
            Check(owner.Join(Deadline), "Owned window did not exit.");
        }
    }
    [StructLayout(LayoutKind.Sequential)] private struct Rect { internal int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] private struct Point { internal int X, Y; }
    [StructLayout(LayoutKind.Sequential)] private struct WindowPosition { internal nint Hwnd, After; internal int X, Y, Width, Height; internal uint Flags; }
    [DllImport("user32.dll", ExactSpelling = true)] private static extern nint SetThreadDpiAwarenessContext(nint context);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern nint GetForegroundWindow();
    [DllImport("user32.dll", ExactSpelling = true)] private static extern nint GetWindowLongPtrW(nint window, int index);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern nint GetWindow(nint window, uint command);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern bool IsWindowVisible(nint window);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern bool GetClientRect(nint window, out Rect rect);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern bool ClientToScreen(nint window, ref Point point);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern bool PostMessageW(nint window, uint message, nint wParam, nint lParam);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern bool ShowWindow(nint window, int command);
}
