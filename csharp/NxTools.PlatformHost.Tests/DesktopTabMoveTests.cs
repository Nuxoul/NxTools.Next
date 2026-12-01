using System.Runtime.InteropServices;
using System.Text.Json;
using System.Windows.Forms;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;
using NxTools.PlatformHost.Windows.DesktopManagement;

namespace NxTools.PlatformHost.Tests;

internal static class DesktopTabMoveTests
{
    private static readonly TimeSpan Deadline = TimeSpan.FromSeconds(10);

    internal static Task StrictWire()
    {
        var request = Request(77);
        var envelope = Envelope(request);
        Check(DesktopTabMoveContract.Parse(envelope) == request, "Tab move wire lost identity or source.");
        foreach (var field in new[] { "version", "operation_id", "session_id", "generation", "source_window_handle", "source_process_id" })
        {
            var fields = JsonSerializer.SerializeToElement(request, JsonDefaults.Options).EnumerateObject()
                .Where(property => property.Name != field).ToDictionary(property => property.Name, property => property.Value);
            Check(DesktopTabMoveContract.Parse(ProtocolEnvelope.Create("platform_command", new { Command = "move_desktop_tab", Data = fields })) is null,
                "Missing tab identity field was admitted.");
        }
        Check(DesktopTabMoveContract.Parse(Envelope(request with { Generation = 0 })) is null, "Zero generation was admitted.");
        Check(DesktopTabMoveContract.Parse(Envelope(request with { SourceProcessId = 0 })) is null, "Zero source PID was admitted.");
        Check(DesktopTabMoveContract.Parse(Envelope(request with { SourceWindowHandle = 0 })) is null, "Zero source HWND was admitted.");
        var extra = JsonSerializer.Deserialize<Dictionary<string, JsonElement>>(JsonSerializer.Serialize(request, JsonDefaults.Options))!;
        extra["paths"] = JsonSerializer.SerializeToElement(new[] { "C:/fixture/unexpected" });
        Check(DesktopTabMoveContract.Parse(ProtocolEnvelope.Create("platform_command", new { Command = "move_desktop_tab", Data = extra })) is null,
            "File payload was admitted by a window-only gesture.");
        var resize = request with { ResizeEdges = 1 | 8, MinWidth = 280, MinHeight = 240, MaxBounds = new(0, 0, 1920, 1040) };
        Check(DesktopTabMoveContract.Parse(Envelope(resize)) == resize, "Resize wire lost bounds or edges.");
        Check(DesktopTabMoveContract.Parse(Envelope(resize with { ResizeEdges = 1 | 2 })) is null, "Opposing resize edges were admitted.");
        Check(DesktopTabMoveContract.Parse(Envelope(resize with { MinWidth = 0 })) is null, "Zero min_width was admitted.");
        return Task.CompletedTask;
    }

    internal static async Task NativeResizeTracksPointerClampsAndRestoresOnEscape()
    {
        using var window = new OwnedMoveWindow();
        var initial = new DesktopTabRect(120, 140, 280, 172);
        var maxBounds = new DesktopTabRect(20, 40, 280, 600);
        var resize = Request(window.Handle.ToInt64()) with
        {
            ResizeEdges = 1 | 8, // Left + Bottom (Right + Top stay anchored)
            MinWidth = 100,
            MinHeight = 60,
            MaxBounds = maxBounds,
        };
        var step = 0;
        var positions = new (int X, int Y)[] { (120, 172), (80, 320), (80, 320) };
        await using var coordinator = new DesktopTabMoveCoordinator(NullPlatformLog.Instance, (command, token) =>
            DesktopTabMoveService.Move(
                command,
                token,
                leftButtonDown: () => Interlocked.Increment(ref step) <= 4,
                cursorPosition: () => positions[Math.Min(Math.Max(0, step - 3), positions.Length - 1)],
                escapePressed: () => false));
        var result = await coordinator.BeginAsync(resize, resize.SourceProcessId, CancellationToken.None).WaitAsync(Deadline);
        var reply = JsonSerializer.Deserialize<DesktopTabMoveReply>(result.Data!, JsonDefaults.Options)!;
        Check(result.Success && reply.Outcome == "changed" && reply.InitialBounds == initial &&
            reply.FinalBounds == new DesktopTabRect(80, 140, 280, 320),
            $"Native resize did not preserve anchored edges or track pointer: {reply.Outcome} {reply.FinalBounds}");

        var cancelStep = 0;
        await using var cancelCoordinator = new DesktopTabMoveCoordinator(NullPlatformLog.Instance, (command, token) =>
            DesktopTabMoveService.Move(
                command,
                token,
                leftButtonDown: () => Interlocked.Increment(ref cancelStep) <= 4,
                cursorPosition: () => (40, 500),
                escapePressed: () => cancelStep >= 3));
        var cancelled = await cancelCoordinator.BeginAsync(resize with { OperationId = Guid.NewGuid() }, resize.SourceProcessId, CancellationToken.None).WaitAsync(Deadline);
        var cancelledReply = JsonSerializer.Deserialize<DesktopTabMoveReply>(cancelled.Data!, JsonDefaults.Options)!;
        Check(cancelled.Success && cancelledReply.Outcome == "cancelled" &&
            cancelledReply.FinalBounds == new DesktopTabRect(80, 140, 280, 320),
            "Escape-cancelled resize did not restore initial bounds.");
    }

    internal static async Task RetainedSlotAndCancellation()
    {
        var entered = Barrier<ApartmentState>();
        var release = Barrier<bool>();
        CancellationToken observed = default;
        var request = Request(77);
        await using var coordinator = new DesktopTabMoveCoordinator(NullPlatformLog.Instance, (command, token) =>
        {
            observed = token;
            entered.TrySetResult(Thread.CurrentThread.GetApartmentState());
            release.Task.WaitAsync(Deadline).GetAwaiter().GetResult();
            return new("cancelled", new(0, 0, 160, 32), new(0, 0, 160, 32), null);
        });
        using var stop = new CancellationTokenSource();
        try
        {
            Check(!(await coordinator.BeginAsync(request, request.SourceProcessId + 1, CancellationToken.None)).Success,
                "Wrong pipe peer admitted a move.");
            var completion = coordinator.BeginAsync(request, request.SourceProcessId, stop.Token);
            Check(await entered.Task.WaitAsync(Deadline) == ApartmentState.STA, "Move worker was not STA.");
            await stop.CancelAsync();
            Check(observed.IsCancellationRequested, "Connection cancellation did not reach active gesture.");
            Check(!completion.IsCompleted, "Cancellation receipt replaced actual worker completion.");
            Check(!(await coordinator.BeginAsync(request with { OperationId = Guid.NewGuid() }, request.SourceProcessId, CancellationToken.None)).Success,
                "A second worker overtook the still-running move.");
            var drainage = coordinator.DisposeAsync().AsTask();
            Check(!drainage.IsCompleted, "Disposal released a live native worker.");
            release.TrySetResult(true);
            var result = await completion.WaitAsync(Deadline);
            var reply = JsonSerializer.Deserialize<DesktopTabMoveReply>(result.Data!, JsonDefaults.Options)!;
            Check(result.Success && reply.OperationId == request.OperationId && reply.SessionId == request.SessionId &&
                reply.Generation == request.Generation && reply.Outcome == "cancelled", "Actual terminal identity/outcome changed.");
            await drainage.WaitAsync(Deadline);
        }
        finally { release.TrySetResult(true); }
    }

    internal static async Task NativeReceiverCompletionAndClientReadback()
    {
        using var window = new OwnedMoveWindow();
        var request = Request(window.Handle.ToInt64());
        var pressedSamples = 0;
        await using var coordinator = new DesktopTabMoveCoordinator(NullPlatformLog.Instance,
            (command, token) => DesktopTabMoveService.Move(command, token, () => Interlocked.Increment(ref pressedSamples) <= 2));
        try
        {
            var completion = coordinator.BeginAsync(request, request.SourceProcessId, CancellationToken.None);
            await window.Entered.Task.WaitAsync(Deadline);
            Check(!completion.IsCompleted, "Posted acceptance was mistaken for native move completion.");
            Check(!(await coordinator.BeginAsync(request with { OperationId = Guid.NewGuid() }, request.SourceProcessId, CancellationToken.None)).Success,
                "Delayed native message handling lost its exclusive slot.");
            window.Release.TrySetResult(true);
            var result = await completion.WaitAsync(Deadline);
            var reply = JsonSerializer.Deserialize<DesktopTabMoveReply>(result.Data!, JsonDefaults.Options)!;
            Check(result.Success && reply.Outcome == "changed" && reply.InitialBounds == new DesktopTabRect(120, 140, 280, 172) &&
                reply.FinalBounds == new DesktopTabRect(-1200, -100, -960, -52), "Native final client geometry was guessed or scaled twice.");
            Check(window.MoveCommands == 1 && !IsWindowVisible(window.Handle), "Gesture was duplicated or revealed the hidden fixture.");
        }
        finally { window.Release.TrySetResult(true); }
    }

    internal static async Task ReleasedPointerNeverStartsNativeMove()
    {
        using var window = new OwnedMoveWindow();
        var request = Request(window.Handle.ToInt64());
        await using var coordinator = new DesktopTabMoveCoordinator(NullPlatformLog.Instance,
            (command, token) => DesktopTabMoveService.Move(command, token, () => false));
        var result = await coordinator.BeginAsync(request, request.SourceProcessId, CancellationToken.None).WaitAsync(Deadline);
        var reply = JsonSerializer.Deserialize<DesktopTabMoveReply>(result.Data!, JsonDefaults.Options)!;
        Check(result.Success && reply.Outcome == "cancelled" && window.MoveCommands == 0,
            "A released pointer entered a new native move loop.");
    }

    internal static async Task CaptureLossCancelsChangedGeometry()
    {
        using var window = new OwnedMoveWindow();
        var request = Request(window.Handle.ToInt64());
        await using var coordinator = new DesktopTabMoveCoordinator(NullPlatformLog.Instance,
            (command, token) => DesktopTabMoveService.Move(command, token, () => true));
        try
        {
            var completion = coordinator.BeginAsync(request, request.SourceProcessId, CancellationToken.None);
            await window.Entered.Task.WaitAsync(Deadline);
            window.Release.TrySetResult(true);
            var result = await completion.WaitAsync(Deadline);
            var reply = JsonSerializer.Deserialize<DesktopTabMoveReply>(result.Data!, JsonDefaults.Options)!;
            Check(result.Success && reply.Outcome == "cancelled" && reply.FinalBounds != reply.InitialBounds,
                "Capture loss with a still-pressed button was committed as a new anchor.");
        }
        finally { window.Release.TrySetResult(true); }
    }

    internal static async Task SerialReaderRemainsResponsiveAndDisconnectDrains()
    {
        var entered = Barrier<bool>();
        var cancelled = Barrier<bool>();
        var release = Barrier<bool>();
        var request = Request(77);
        await using var tabs = new DesktopTabMoveCoordinator(NullPlatformLog.Instance, (_, token) =>
        {
            using var registration = token.Register(() => cancelled.TrySetResult(true));
            entered.TrySetResult(true);
            release.Task.WaitAsync(Deadline).GetAwaiter().GetResult();
            return new("cancelled", null, null, null);
        });
        await using var moves = new DesktopMoveCoordinator();
        await using var session = new DesktopManagementSession(request.SourceProcessId, moves, NullPlatformLog.Instance);
        await using var pipe = await DesktopManagementSessionTests.ReaderFixture.Connect(session, request.SourceProcessId, NullPlatformLog.Instance, tabs);
        try
        {
            await pipe.Write(Envelope(request));
            await entered.Task.WaitAsync(Deadline);
            var ping = ProtocolEnvelope.Create("ping", new { SentAtUnixMs = 123 });
            await pipe.Write(ping);
            var pong = await pipe.Receive();
            Check(pong.Type == "pong" && pong.CorrelationId == ping.Id, "Native move blocked the serial input reader.");
            var second = Envelope(request with { OperationId = Guid.NewGuid() });
            await pipe.Write(second);
            var busy = await pipe.Receive();
            Check(busy.CorrelationId == second.Id && busy.Payload.GetProperty("error").GetString() == "desktop_tab_move_busy",
                "Native completion wait lost synchronous admission or its exclusive slot.");
            pipe.StopReading();
            await cancelled.Task.WaitAsync(Deadline);
            var drainage = tabs.DisposeAsync().AsTask();
            Check(!drainage.IsCompleted, "Disconnected native worker was replaced before actual exit.");
            release.TrySetResult(true);
            await drainage.WaitAsync(Deadline);
            await pipe.Dispatcher.DrainAsync(Deadline);
            Check(!pipe.Outgoing.Reader.TryRead(out _), "Retired connection received a late gesture terminal.");
        }
        finally { release.TrySetResult(true); }
    }

    private static DesktopTabMoveCommand Request(long window) => new(1, Guid.NewGuid(), Guid.NewGuid(), 3, window, (uint)Environment.ProcessId);
    private static ProtocolEnvelope Envelope(DesktopTabMoveCommand request) => ProtocolEnvelope.Create("platform_command",
        new { Command = "move_desktop_tab", Data = request }, request.OperationId);
    private static TaskCompletionSource<T> Barrier<T>() => new(TaskCreationOptions.RunContinuationsAsynchronously);
    private static void Check(bool value, string message) { if (!value) throw new InvalidOperationException(message); }

    private sealed class OwnedMoveWindow : NativeWindow, IDisposable
    {
        private readonly Thread thread;
        private readonly TaskCompletionSource<nint> ready = Barrier<nint>();
        private readonly TaskCompletionSource<bool> closed = Barrier<bool>();
        internal readonly TaskCompletionSource<bool> Entered = Barrier<bool>();
        internal readonly TaskCompletionSource<bool> Release = Barrier<bool>();
        internal int MoveCommands;

        internal OwnedMoveWindow()
        {
            thread = new Thread(() =>
            {
                var previousDpi = SetThreadDpiAwarenessContext(new IntPtr(-4));
                try
                {
                    CreateHandle(new CreateParams { Caption = "desktop tab fixture", Style = unchecked((int)0x80000000),
                        ExStyle = 0x08000080, X = 120, Y = 140, Width = 160, Height = 32 });
                    ready.TrySetResult(Handle);
                    Application.Run();
                    DestroyHandle();
                    closed.TrySetResult(true);
                }
                catch (Exception error) { ready.TrySetException(error); closed.TrySetException(error); }
                finally { if (previousDpi != IntPtr.Zero) _ = SetThreadDpiAwarenessContext(previousDpi); }
            }) { IsBackground = true, Name = "NxTools.DesktopTabFixture" };
            thread.SetApartmentState(ApartmentState.STA);
            thread.Start();
            _ = ready.Task.WaitAsync(Deadline).GetAwaiter().GetResult();
        }

        protected override void WndProc(ref Message message)
        {
            if (message.Msg == 0x0112 && (message.WParam.ToInt64() & 0xfff0) == 0xf010)
            {
                Interlocked.Increment(ref MoveCommands);
                Entered.TrySetResult(true);
                try
                {
                    Release.Task.WaitAsync(Deadline).GetAwaiter().GetResult();
                    if (!SetWindowPos(Handle, IntPtr.Zero, -1200, -100, 240, 48, 0x0014))
                        throw new InvalidOperationException("Owned final fixture geometry failed.");
                    message.Result = IntPtr.Zero;
                }
                catch (Exception error) { closed.TrySetException(error); message.Result = IntPtr.Zero; }
                return;
            }
            if (message.Msg == 0x8001) { Application.ExitThread(); message.Result = IntPtr.Zero; return; }
            base.WndProc(ref message);
        }

        public void Dispose()
        {
            Release.TrySetResult(true);
            if (Handle != IntPtr.Zero) _ = PostMessageW(Handle, 0x8001, IntPtr.Zero, IntPtr.Zero);
            _ = closed.Task.WaitAsync(Deadline).GetAwaiter().GetResult();
            Check(thread.Join(Deadline), "Owned window thread did not exit.");
        }
    }

    [DllImport("user32.dll", ExactSpelling = true)] private static extern nint SetThreadDpiAwarenessContext(nint context);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern bool IsWindowVisible(nint window);
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)] private static extern bool SetWindowPos(nint window, nint insertAfter, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)] private static extern bool PostMessageW(nint window, uint message, nint wParam, nint lParam);
}
