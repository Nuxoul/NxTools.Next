using System.Runtime.InteropServices;
using System.Text.Json;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;

namespace NxTools.PlatformHost.Tests;

internal static class SelectedTextTests
{
    private const uint TargetPid = uint.MaxValue;
    private const uint DesktopPid = TargetPid - 1;
    private static readonly SelectedTextTarget Target = new(42, 43, TargetPid);
    private static readonly TimeSpan FixtureLimit = TimeSpan.FromSeconds(5);

    internal static async Task WireTargetAndResults()
    {
        var rootCorrelation = Guid.NewGuid();
        var request = ProtocolEnvelope.Create("platform_command", new
        {
            command = "read_selected_text",
            data = new { target_window = 42, focus_window = 43, target_process_id = TargetPid }
        }, rootCorrelation);
        Check(PlatformCommandParser.GetCommandName(request) == "read_selected_text" &&
            PlatformPipeClient.TryParseSelectedTextTarget(request, out var parsed) && parsed == Target,
            "Selection command must carry the exact captured HWNDs and an unsigned PID.");
        foreach (var malformed in new object?[]
        {
            null, new { target_window = 42, focus_window = 43 },
            new { target_window = 42, focus_window = "43", target_process_id = TargetPid },
            new { target_window = 42, focus_window = 43, target_process_id = -1 }
        })
        {
            var invalid = ProtocolEnvelope.Create("platform_command", new { command = "read_selected_text", data = malformed });
            Check(!PlatformPipeClient.TryParseSelectedTextTarget(invalid, out _), "Malformed payload must not reach a provider.");
        }

        var text = " \nhttps://synthetic.invalid/值\t";
        var starts = 0;
        var reads = 0;
        var reader = new SelectedTextReader(Inspect, (target, _) =>
        {
            Check(Thread.CurrentThread.GetApartmentState() == ApartmentState.MTA && target == Target,
                "The worker must use the captured target on an MTA.");
            reads++;
            return text;
        });
        var reply = PlatformPipeClient.CreateCommandResultEnvelope(request,
            await reader.ReadAsync(Target, DesktopPid, CancellationToken.None, () => starts++));
        Check(starts == 1 && reads == 1 && reply.CorrelationId == request.Id &&
            PlatformPipeClient.ResolveDiagnosticCorrelationId(request) == rootCorrelation &&
            reply.Payload.GetProperty("success").GetBoolean(), "Original reply and diagnostic IDs must remain distinct.");
        using (var data = JsonDocument.Parse(reply.Payload.GetProperty("data").GetString()!))
        {
            Check(data.RootElement.GetProperty("text").GetString() == text &&
                data.RootElement.GetProperty("source_url").ValueKind == JsonValueKind.Null,
                "Preserve selection verbatim and do not infer URL provenance.");
        }

        foreach (var invalid in new[]
        {
            Target with { TargetWindow = 0 }, Target with { FocusWindow = 0 },
            Target with { TargetProcessId = DesktopPid }, Target with { TargetProcessId = (uint)Environment.ProcessId },
            Target with { TargetProcessId = 10 }, Target with { FocusWindow = 44 }
        })
        {
            AssertFailure(await reader.ReadAsync(invalid, DesktopPid, CancellationToken.None), "target_unavailable");
        }
        AssertFailure(await reader.ReadAsync(Target with { FocusWindow = 42 }, DesktopPid, CancellationToken.None),
            "selection_unsupported");
        Check(reads == 1, "Invalid or root-only identity must never reach a provider.");

        var stale = false;
        var race = new SelectedTextReader(hwnd => stale ? new(0, 0, 1400) : Inspect(hwnd),
            (_, _) => { stale = true; return "retired selection"; });
        AssertFailure(await race.ReadAsync(Target, DesktopPid, CancellationToken.None), "target_unavailable", 1400);
        AssertFailure(await ReadResult(() => null), "selection_unsupported");
        AssertFailure(await ReadResult(() => ""), "selection_empty");
        AssertFailure(await ReadResult(() => new string('界', 65_537)), "selection_failed");
        var max = await ReadResult(() => new string('界', 65_536));
        Check(max.Success && JsonSerializer.SerializeToUtf8Bytes(PlatformPipeClient.CreateCommandResultEnvelope(request, max)).Length
            < ProtocolConstants.MaxFrameBytes, "Maximum selection must fit even with nested JSON escaping.");
        const int accessDenied = unchecked((int)0x80070005);
        foreach (var (code, reason) in new[]
        {
            (accessDenied, "selection_failed"), (NativeUiaCom.NotSupported, "selection_unsupported"),
            (NativeUiaCom.ElementNotAvailable, "target_unavailable"), (unchecked((int)0x80131505), "selection_timed_out")
        })
        {
            AssertFailure(await ReadResult(() => throw new COMException("synthetic private text", code)), reason, code);
        }
        CheckNativeSelectionBounds();
    }

    private static void CheckNativeSelectionBounds()
    {
        var parts = new[] { "a😀", "bc" };
        var requests = new List<int>();
        var rangeIndex = 0;
        var supported = 0;
        var getSelectionCalls = 0;
        using var range = new SyntheticCom((12, (NativeUiaCom.IntInPtrOut)((nint _, int max, out nint bstr) =>
        {
            requests.Add(max);
            bstr = Marshal.StringToBSTR(parts[rangeIndex][..Math.Min(max, parts[rangeIndex].Length)]);
            return 0;
        })));
        using var array = new SyntheticCom(
            (3, (NativeUiaCom.IntOut)((nint _, out int length) => { length = parts.Length; return 0; })),
            (4, (NativeUiaCom.IntInPtrOut)((nint _, int index, out nint element) =>
            { rangeIndex = index; element = range.Pointer; return 0; })));
        using var pattern = new SyntheticCom(
            (5, (NativeUiaCom.NoArgOut)((nint _, out nint selected) =>
            { getSelectionCalls++; selected = array.Pointer; return 0; })),
            (8, (NativeUiaCom.IntOut)((nint _, out int mode) => { mode = supported; return 0; })));
        using (var selection = new NativeUiaTextPattern(pattern.Pointer))
        {
            Check(selection.ReadSelection(5, () => { }) is null && getSelectionCalls == 0,
                "A provider with no selection support must not be asked for text.");
            supported = 2; // SupportedTextSelection_Multiple
            Check(selection.ReadSelection(5, () => { }) == "a😀bc" && requests.SequenceEqual(new[] { 6, 3 }),
                "GetSelection must preserve provider order and bound every GetText call by remaining UTF-16 units.");
            requests.Clear();
            var rejected = false;
            try { _ = selection.ReadSelection(4, () => { }); }
            catch (InvalidDataException) { rejected = true; }
            Check(rejected && requests.SequenceEqual(new[] { 5, 2 }), "Over-budget selection must fail, not truncate.");
        }
        Check(pattern.Releases == 1 && array.Releases == 2 && range.Releases == 4,
            "Every owned COM reference must be released on success and excess output.");
    }

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate uint ReleaseReference(nint pointer);

    private sealed class SyntheticCom : IDisposable
    {
        private readonly nint _table;
        private readonly (int Slot, Delegate Method)[] _methods;
        public nint Pointer { get; }
        public int Releases { get; private set; }

        public SyntheticCom(params (int Slot, Delegate Method)[] methods)
        {
            _methods = [.. methods, (2, (ReleaseReference)(_ => { Releases++; return 0; }))];
            var slots = _methods.Max(method => method.Slot) + 1;
            _table = Marshal.AllocHGlobal(slots * IntPtr.Size);
            for (var slot = 0; slot < slots; slot++) Marshal.WriteIntPtr(_table, slot * IntPtr.Size, 0);
            foreach (var (slot, method) in _methods)
                Marshal.WriteIntPtr(_table, slot * IntPtr.Size, Marshal.GetFunctionPointerForDelegate(method));
            Pointer = Marshal.AllocHGlobal(IntPtr.Size);
            Marshal.WriteIntPtr(Pointer, _table);
        }

        public void Dispose()
        {
            Marshal.FreeHGlobal(Pointer);
            Marshal.FreeHGlobal(_table);
            GC.KeepAlive(_methods);
        }
    }

    internal static async Task DetachedTimeoutAndCancellationRetainOccupancy()
    {
        var dispatcher = new PlatformCommandSequenceDispatcher();
        var dispatchGate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var enteredDispatch = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var dispatched = dispatcher.DispatchAsync("read_selected_text", async () =>
        {
            enteredDispatch.SetResult();
            await dispatchGate.Task;
        });
        try
        {
            Check(dispatched.IsCompletedSuccessfully, "Selection must not block the original platform reader.");
            await enteredDispatch.Task.WaitAsync(FixtureLimit);
        }
        finally
        {
            dispatchGate.TrySetResult();
            await dispatcher.DrainAsync();
        }

        await AssertRetainedSlot(cancel: false);
        await AssertRetainedSlot(cancel: true);
    }

    private static async Task AssertRetainedSlot(bool cancel)
    {
        using var source = new CancellationTokenSource();
        using var release = new ManualResetEventSlim();
        var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var calls = 0;
        var reader = new SelectedTextReader(Inspect, (_, _) =>
        {
            if (Interlocked.Increment(ref calls) == 1)
            {
                entered.SetResult();
                Check(release.Wait(FixtureLimit), "Fixture failed to release the provider.");
            }
            return "synthetic selection";
        }, cancel ? FixtureLimit : TimeSpan.FromMilliseconds(500));
        var pending = reader.ReadAsync(Target, DesktopPid, source.Token);
        try
        {
            await entered.Task.WaitAsync(FixtureLimit);
            if (cancel) source.Cancel();
            AssertFailure(await pending.WaitAsync(FixtureLimit), cancel ? "cancelled" : "selection_timed_out");
            AssertFailure(await reader.ReadAsync(Target, DesktopPid, CancellationToken.None), "selection_busy");
            Check(calls == 1, "Logical retirement must not create a replacement native worker.");
            if (cancel)
                AssertFailure(await reader.ReadAsync(Target, DesktopPid, source.Token), "cancelled");
        }
        finally { release.Set(); }

        using var reopenDeadline = new CancellationTokenSource(FixtureLimit);
        while (true)
        {
            var reopened = await reader.ReadAsync(Target, DesktopPid, reopenDeadline.Token);
            if (reopened.Error != "selection_busy")
            {
                Check(reopened.Success && calls == 2, "A new read is admitted only after actual native return.");
                break;
            }
            await Task.Delay(10, reopenDeadline.Token);
        }
    }

    private static SelectedTextWindow Inspect(nint hwnd) => new(hwnd == 44 ? 41 : 42, TargetPid);

    private static Task<WindowsCommandResult> ReadResult(Func<string?> select) =>
        new SelectedTextReader(Inspect, (_, _) => select()).ReadAsync(Target, DesktopPid, CancellationToken.None);

    private static void AssertFailure(WindowsCommandResult result, string error, int? nativeCode = null) =>
        Check(!result.Success && result.Error == error && result.Data is null && result.NativeErrorCode == nativeCode,
            $"Expected fixed failure {error} and no payload.");

    private static void Check(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }
}
