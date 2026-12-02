using System.Collections.Concurrent;
using System.IO.Pipes;
using System.Reflection;
using System.Text;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Threading.Channels;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;
using NxTools.PlatformHost.Windows.DesktopManagement;

namespace NxTools.PlatformHost.Tests;

internal static class DesktopManagementSessionTests
{
    private static readonly TimeSpan Deadline = TimeSpan.FromSeconds(10);
    private const uint Peer = 42;
    private const long FixtureWindow = 71;
    private static readonly string[] Sources = [@"C:\fixture\first.txt", @"C:\fixture\第二.txt"];
    private const string Destination = @"D:\fixture\basket";

    internal static async Task StrictWire()
    {
        var identity = new Identity();
        var checkedWindows = 0;
        await using var coordinator = new DesktopMoveCoordinator((_, _, _) => throw new InvalidOperationException());
        await using var session = new DesktopManagementSession(Peer, coordinator, NullPlatformLog.Instance,
            validateWindow: (_, _) => { checkedWindows++; return 0; });
        var move = MoveData(identity);
        var cancel = CancelData(identity);
        var malformed = new List<ProtocolEnvelope>
        {
            Command("MOVE", move), Command("move"), Command("move", new JsonArray()),
            Command("cancel"), Command("cancel", move), Command("query_environment", new JsonObject()),
            ParsePayload("""{"command":"desktop_management","data":{"action":"query_environment","data":null}}"""),
            ParsePayload("""{"command":"desktop_management","data":{"action":"query_environment","extra":0}}"""),
            ParsePayload("""{"command":"desktop_management","data":{"action":"cancel","action":"query_environment"}}"""),
            ParsePayload("{\"command\":\"desktop_management\",\"data\":{\"action\":\"move\",\"data\":" + move.ToJsonString()[..^1] + ",\"version\":1}}}"),
        };
        foreach (var field in move.Select(pair => pair.Key))
        {
            var missing = (JsonObject)move.DeepClone();
            missing.Remove(field);
            malformed.Add(Command("move", missing));
        }
        foreach (var field in cancel.Select(pair => pair.Key))
        {
            var missing = (JsonObject)cancel.DeepClone();
            missing.Remove(field);
            malformed.Add(Command("cancel", missing));
        }
        foreach (var (field, value) in new (string, JsonNode?)[]
        {
            ("version", 2), ("version", "1"), ("operation_id", Guid.Empty.ToString()), ("session_id", "not-a-guid"),
            ("generation", 0), ("generation", -1), ("generation", "1"), ("source_window_handle", 0),
            ("source_process_id", 0), ("source_process_id", -1), ("paths", null), ("paths", new JsonArray()),
            ("paths", new JsonArray("C:relative")), ("paths", new JsonArray("/posix/path")),
            ("paths", new JsonArray("C:/nul\0.txt")), ("paths", new JsonArray(3)),
            ("destination_directory", "relative"), ("destination_directory", "C:/" + new string('a', 32765)),
            ("extra", true), ("Version", 1),
        })
        {
            var bad = (JsonObject)move.DeepClone();
            bad[field] = value;
            malformed.Add(Command("move", bad));
        }
        foreach (var invalid in malformed)
            Check(await session.Dispatch(invalid) is { Success: false, Error: "desktop_management_invalid_request" },
                "Malformed desktop management command reached admission.");
        Check(checkedWindows == 0, "Malformed move invoked native ownership validation.");
        Check(await session.Dispatch(Command("cancel", cancel)) is { Success: false, Error: "desktop_management_stale_operation" },
            "A valid cancel against no operation did not reach exact session matching.");
    }

    internal static async Task NativePeerAndResponsiveRoute()
    {
        using var window = new OwnedWindow();
        var actualPeer = (uint)Environment.ProcessId;
        var identity = new Identity();
        var entered = Barrier<DesktopMoveRequest>();
        var inspect = Barrier<bool>();
        var release = Barrier<bool>();
        var cancellationSeen = Barrier<bool>();
        var log = new RecordingLog();
        var nativeCode = unchecked((int)0x80070020);
        var movedPath = Path.Combine(Destination, "first.txt");
        await using var coordinator = new DesktopMoveCoordinator((request, token, _) =>
        {
            entered.SetResult(request);
            inspect.Task.WaitAsync(Deadline).GetAwaiter().GetResult();
            cancellationSeen.SetResult(token.IsCancellationRequested);
            release.Task.WaitAsync(Deadline).GetAwaiter().GetResult();
            return new("partial", [new(Sources[0], movedPath, "moved"), new(Sources[1], null, "failed", nativeCode)], nativeCode);
        }, log);
        await using var session = new DesktopManagementSession(actualPeer, coordinator, log);
        await using var wrongPeer = new DesktopManagementSession(actualPeer + 1, coordinator, log);
        var move = Command("move", MoveData(identity, window.Handle, actualPeer));
        await using var pipe = await ReaderFixture.Connect(session, actualPeer, log);
        var outgoing = pipe.Outgoing;
        async Task<JsonElement> Send(ProtocolEnvelope request)
        {
            await pipe.Write(request);
            var reply = await pipe.Receive();
            Check(reply.Type == "platform_command_result" && reply.CorrelationId == request.Id,
                "Reply did not preserve its original command correlation.");
            return reply.Payload;
        }
        try
        {
            Check(await session.Dispatch(Command("move", MoveData(identity, window.Handle, actualPeer + 1))) is
                { Success: false, Error: "desktop_management_peer_mismatch", NativeErrorCode: 5 }, "Claimed PID bypassed pipe-peer validation.");
            Check(await wrongPeer.Dispatch(Command("move", MoveData(identity, window.Handle, actualPeer + 1))) is
                { Success: false, Error: "desktop_management_invalid_owner", NativeErrorCode: 5 }, "Real HWND owner was not checked.");
            Check(!entered.Task.IsCompleted, "A rejected peer reached the move coordinator.");

            await pipe.Write(move);
            var observed = await entered.Task.WaitAsync(Deadline);
            Check(observed is { AllowUserInterface: true } && observed.OwnerWindowHandle == window.Handle &&
                observed.DestinationDirectory == Destination && observed.Paths.SequenceEqual(Sources), "Move admission lost the authenticated request.");
            var later = ProtocolEnvelope.Create("platform_command", new { Command = "read_clipboard_file_drop", Data = new { } });
            var laterReply = await Send(later);
            Check(laterReply.GetProperty("error").GetString() == "invalid_clipboard_data" && !outgoing.Reader.TryRead(out _),
                "A running move blocked the serial reader or returned terminal early.");

            foreach (var stale in new[] { identity with { Operation = Guid.NewGuid() }, identity with { Session = Guid.NewGuid() },
                identity with { Generation = identity.Generation - 1 } })
            {
                var rejection = await Send(Command("cancel", CancelData(stale)));
                Check(!rejection.GetProperty("success").GetBoolean() &&
                    rejection.GetProperty("error").GetString() == "desktop_management_stale_operation", "A wrong identity cancelled the active move.");
            }
            var ack = await Send(Command("cancel", CancelData(identity)));
            Check(ack.GetProperty("success").GetBoolean() && ack.GetProperty("data").ValueKind == JsonValueKind.Null,
                "Cancel acknowledgement was not distinct from move terminal.");
            inspect.SetResult(true);
            Check(await cancellationSeen.Task.WaitAsync(Deadline), "Exact cancel never reached the native token.");
            var busy = await Send(Command("move", MoveData(new Identity(), window.Handle, actualPeer)));
            Check(busy.GetProperty("error").GetString() == "desktop_management_busy", "Cancel freed a still-running slot.");
            release.SetResult(true);
            var terminal = await pipe.Receive();
            Check(terminal.CorrelationId == move.Id && terminal.Payload.GetProperty("success").GetBoolean() &&
                terminal.Payload.GetProperty("native_error_code").GetInt32() == nativeCode,
                "The typed native outcome was replaced by transport failure or lost its correlation/code.");
            using var reply = JsonDocument.Parse(terminal.Payload.GetProperty("data").GetString()!);
            var data = reply.RootElement;
            ExactFields(data, "version", "operation_id", "session_id", "generation", "outcome", "items", "native_error_code");
            CheckIdentity(data, identity);
            Check(data.GetProperty("outcome").GetString() == "partial" && data.GetProperty("native_error_code").GetInt32() == nativeCode,
                "The native partial batch/code did not survive serialization.");
            var items = data.GetProperty("items");
            Check(items.GetArrayLength() == 2, "Partial batch lost item outcomes.");
            foreach (var item in items.EnumerateArray()) ExactFields(item, "source", "destination", "outcome", "native_error_code");
            Check(items[0].GetProperty("source").GetString() == Sources[0] &&
                items[0].GetProperty("destination").GetString() == movedPath && items[0].GetProperty("outcome").GetString() == "moved" &&
                items[0].GetProperty("native_error_code").ValueKind == JsonValueKind.Null &&
                items[1].GetProperty("source").GetString() == Sources[1] && items[1].GetProperty("outcome").GetString() == "failed" &&
                items[1].GetProperty("destination").ValueKind == JsonValueKind.Null && items[1].GetProperty("native_error_code").GetInt32() == nativeCode,
                "Native commit or untouched source facts did not survive the wire.");
            await pipe.Dispatcher.DrainAsync(Deadline);
            Check(!outgoing.Reader.TryRead(out _), "Operation produced an extra terminal.");
            var lifecycle = log.Entries.Where(entry => entry.Correlation == identity.Operation).ToArray();
            Check(lifecycle.Count(entry => entry.Event == "desktop_management.move.started") == 1 &&
                lifecycle.Single(entry => entry.Event == "desktop_management.move.completed").Fields?["native_error_code"] is int code && code == nativeCode &&
                !JsonSerializer.Serialize(lifecycle).Contains("fixture", StringComparison.OrdinalIgnoreCase), "Operation diagnostics lost native facts or exposed paths.");
        }
        finally
        {
            inspect.TrySetResult(true);
            release.TrySetResult(true);
        }
    }

    internal static async Task TerminalFrameBudget()
    {
        const string directory = @"\\fileserver\share\季度 & Results 📦";
        const string aliasDirectory = @"D:\BASKET~1";
        var extendedDirectory = @"\\?\UNC\" + directory[2..] + @"\";
        var largestLeaf = new string('界', 253) + "📄";
        string ResultDirectory(string requestDirectory) => requestDirectory == aliasDirectory
            ? @"\\?\D:\" + new string('藏', 255) + @"\" : extendedDirectory;
        var oversized = new Identity();
        var admitted = new Identity();
        var invocations = 0;
        var validations = 0;
        var log = new RecordingLog();
        await using var coordinator = new DesktopMoveCoordinator((request, _, _) =>
        {
            Interlocked.Increment(ref invocations);
            return LargestTerminal(request.Paths, request.DestinationDirectory);
        }, log);
        await using var session = new DesktopManagementSession(Peer, coordinator, log,
            validateWindow: (window, peer) => { validations++; return ValidateWindow(window, peer); });
        await using var pipe = await ReaderFixture.Connect(session, Peer, log);

        DesktopMoveResult LargestTerminal(IEnumerable<string> sources, string requestDirectory) => new("cancelled", sources.Select(source =>
            new DesktopMoveItemResult(source, ResultDirectory(requestDirectory) + largestLeaf, "cancelled", int.MinValue)).ToArray(), int.MinValue);

        async Task<(ProtocolEnvelope Reply, int WorstBytes)> Send(Identity identity, string[] paths, string target, bool shouldFit)
        {
            var data = MoveData(identity);
            data["paths"] = new JsonArray(paths.Select(path => (JsonNode?)JsonValue.Create(path)).ToArray());
            data["destination_directory"] = target;
            var request = Command("move", data);
            var worst = LargestTerminal(paths, target);
            var typed = new DesktopMoveReply(1, identity.Operation, identity.Session, identity.Generation,
                worst.Outcome, worst.Items, worst.NativeErrorCode);
            var envelope = PlatformPipeClient.CreateCommandResultEnvelope(request, new WindowsCommandResult(true,
                Data: JsonSerializer.Serialize(typed, JsonDefaults.Options), NativeErrorCode: worst.NativeErrorCode));
            var worstBytes = FrameBytes(envelope);
            Check(FrameBytes(request) < ProtocolConstants.MaxFrameBytes &&
                (worstBytes <= ProtocolConstants.MaxFrameBytes) == shouldFit, "Fixture did not straddle the real writer limit.");
            await pipe.Write(request);
            var reply = await pipe.Receive();
            Check(reply.Type == "platform_command_result" && reply.CorrelationId == request.Id, "Wrong command result correlation.");
            return (reply, worstBytes);
        }

        var sources = Enumerable.Range(0, 650)
            .Select(index => $@"C:\待移动 📁\Archives & notes\Item {index:D3} + สวัสดี.txt").ToArray();
        var (rejected, _) = await Send(oversized, sources, directory, shouldFit: false);
        Check(!rejected.Payload.GetProperty("success").GetBoolean() &&
            rejected.Payload.GetProperty("error").GetString() == "desktop_management_batch_too_large" &&
            invocations == 0 && validations == 0, "An oversized terminal was not rejected before Windows validation and native dispatch.");
        var diagnostic = log.Entries.Single(entry => entry.Correlation == oversized.Operation);
        Check(diagnostic.Event == "desktop_management.command.rejected" &&
            Equals(diagnostic.Fields?["session_id"], oversized.Session) && Equals(diagnostic.Fields?["generation"], oversized.Generation) &&
            Equals(diagnostic.Fields?["item_count"], sources.Length) &&
            !JsonSerializer.Serialize(diagnostic).Contains("fileserver", StringComparison.Ordinal) &&
            !JsonSerializer.Serialize(diagnostic).Contains("Archives", StringComparison.Ordinal), "Wrong or path-bearing admission diagnostic.");

        var normal = sources[..300];
        var (aliasRejected, _) = await Send(new Identity(), normal, aliasDirectory, shouldFit: false);
        Check(aliasRejected.Payload.GetProperty("error").GetString() == "desktop_management_batch_too_large" &&
            invocations == 0 && validations == 0, "A DOS directory alias was budgeted at its short spelling rather than its possible native result.");
        var (terminal, expectedBytes) = await Send(admitted, normal, directory, shouldFit: true);
        Check(terminal.Payload.GetProperty("success").GetBoolean() && invocations == 1 && validations == 1 &&
            FrameBytes(terminal) == expectedBytes, "The sizable mixed-Unicode batch lost its worst-case terminal or was not admitted once.");
        using var result = JsonDocument.Parse(terminal.Payload.GetProperty("data").GetString()!);
        CheckIdentity(result.RootElement, admitted);
        Check(result.RootElement.GetProperty("items").EnumerateArray().Select(item => item.GetProperty("source").GetString()).SequenceEqual(normal),
            "Terminal paths were altered to fit the frame.");
        using var writer = new StreamWriter(Stream.Null, new UTF8Encoding(false));
        var write = typeof(PlatformPipeClient).GetMethod("WriteAsync", BindingFlags.NonPublic | BindingFlags.Static)!;
        await ((Task)write.Invoke(null, [writer, terminal, CancellationToken.None])!).WaitAsync(Deadline);
    }

    private static int FrameBytes(ProtocolEnvelope frame) => JsonSerializer.SerializeToUtf8Bytes(frame, JsonDefaults.Options).Length;

    internal static async Task StopDrainsRealWorker()
    {
        var identity = new Identity();
        var entered = Barrier<bool>();
        var inspect = Barrier<bool>();
        var cancelled = Barrier<bool>();
        var release = Barrier<bool>();
        var publications = new ConcurrentQueue<ProtocolEnvelope>();
        var registrations = 0;
        await using var coordinator = new DesktopMoveCoordinator((request, token, progress) =>
        {
            Interlocked.Increment(ref registrations);
            if (request.OperationId != identity.Operation) return new("skipped", []);
            progress!(new(1, 0));
            entered.SetResult(true);
            inspect.Task.WaitAsync(Deadline).GetAwaiter().GetResult();
            cancelled.SetResult(token.IsCancellationRequested);
            progress!(new(9, 10));
            release.Task.WaitAsync(Deadline).GetAwaiter().GetResult();
            return new("cancelled", []);
        });
        await using var current = new DesktopManagementSession(Peer, coordinator, NullPlatformLog.Instance,
            envelope => { publications.Enqueue(envelope); return true; }, ValidateWindow);
        await using var replacement = new DesktopManagementSession(Peer, coordinator, NullPlatformLog.Instance,
            validateWindow: ValidateWindow);
        var next = Command("move", MoveData(new Identity()));
        try
        {
            var move = current.Dispatch(Command("move", MoveData(identity)));
            await entered.Task.WaitAsync(Deadline);
            Check(await replacement.Dispatch(Command("cancel", CancelData(identity))) is { Success: false },
                "A different pipe session cancelled the original session's move.");
            current.Stop();
            var draining = current.DisposeAsync().AsTask();
            inspect.SetResult(true);
            Check(await cancelled.Task.WaitAsync(Deadline) && !draining.IsCompleted && !move.IsCompleted,
                "Retirement failed to request native cancellation or disposal did not await actual work.");
            Check(await current.Dispatch(next) is { Success: false, Error: "desktop_management_session_retired" },
                "A retired session admitted new work.");
            Check(await replacement.Dispatch(next) is { Success: false, Error: "desktop_management_busy" },
                "Reconnect replaced an active native worker.");
            release.SetResult(true);
            await draining.WaitAsync(Deadline);
            Check((await move.WaitAsync(Deadline)).Success && publications.Count == 1,
                "Retiring a session changed the actual terminal or published late progress.");
            Check((await replacement.Dispatch(next).WaitAsync(Deadline)).Success && registrations == 2,
                "Retirement poisoned the shared coordinator or replayed a move.");
        }
        finally
        {
            inspect.TrySetResult(true);
            release.TrySetResult(true);
        }
    }

    internal static async Task ProgressNegotiationAndCoalescing()
    {
        static ProtocolEnvelope Ack(params string[] caps) => ProtocolEnvelope.Create("hello_ack", new { AcceptedCapabilities = caps });
        var accepted = PlatformPipeClient.AcceptsDesktopManagement(Ack("desktop_management_v1"));
        var unaccepted = PlatformPipeClient.AcceptsDesktopManagement(Ack("desktop_management_v2", "Desktop_Management_v1"));
        Check(accepted && !unaccepted && !PlatformPipeClient.AcceptsDesktopManagement(Ack()) &&
            PlatformCapabilities.Create(false).Contains("desktop_management_v1", StringComparer.Ordinal),
            "Desktop management progress capability was not negotiated exactly.");
        var identity = new Identity();
        var queue = Channel.CreateBounded<ProtocolEnvelope>(1);
        var sent = new List<ProtocolEnvelope>();
        var clock = new TestClock();
        var unavailable = new List<ProtocolEnvelope>();
        await using var coordinator = new DesktopMoveCoordinator((_, _, report) =>
        {
            report?.Invoke(new(1, 0));
            for (uint i = 2; i < 20; i++) report?.Invoke(new(i, 0));
            // Queue is full: the first known total is a milestone, and cannot wait for the pipe.
            report?.Invoke(new(20, 100));
            if (queue.Reader.TryRead(out var first)) sent.Add(first);
            clock.Advance(249);
            report?.Invoke(new(21, 100));
            clock.Advance(1);
            report?.Invoke(new(22, 100));
            if (queue.Reader.TryRead(out var latest)) sent.Add(latest);
            report?.Invoke(new(22, 100));
            report?.Invoke(new(23, 100));
            return new("skipped", []);
        });
        await using (var legacy = new DesktopManagementSession(Peer, coordinator, NullPlatformLog.Instance,
            unaccepted ? envelope => { unavailable.Add(envelope); return true; } : null, ValidateWindow, timeProvider: clock))
            Check((await legacy.Dispatch(Command("move", MoveData(new Identity()))).WaitAsync(Deadline)).Success && unavailable.Count == 0,
                "An unnegotiated peer received running progress.");
        await using (var negotiated = new DesktopManagementSession(Peer, coordinator, NullPlatformLog.Instance,
            accepted ? queue.Writer.TryWrite : null, ValidateWindow, timeProvider: clock))
            Check((await negotiated.Dispatch(Command("move", MoveData(identity))).WaitAsync(Deadline)).Success,
                "A full progress queue prevented the actual move terminal.");
        if (queue.Reader.TryRead(out var final)) sent.Add(final);
        Check(sent.Count == 3, "Progress burst was not coalesced to the first, latest interval and final observations.");
        var expected = new (uint Completed, uint Total)[] { (1, 0), (22, 100), (23, 100) };
        for (var index = 0; index < sent.Count; index++)
        {
            var envelope = sent[index];
            ExactFields(envelope.Payload, "event", "data");
            Check(envelope.Type == "platform_event" && envelope.CorrelationId == identity.Operation &&
                envelope.Payload.GetProperty("event").GetString() == "desktop_management_progress", "Wrong progress wire variant/correlation.");
            var data = envelope.Payload.GetProperty("data");
            ExactFields(data, "version", "operation_id", "session_id", "generation", "completed", "total");
            CheckIdentity(data, identity);
            Check(data.GetProperty("completed").GetUInt32() == expected[index].Completed &&
                data.GetProperty("total").GetUInt32() == expected[index].Total, "Wrong coalesced progress/unknown-total facts.");
        }
    }

    internal static async Task ReadOnlyEnvironmentQuery()
    {
        if (SetThreadDpiAwarenessContext(new IntPtr(-4)) is var previous && previous == IntPtr.Zero)
            throw new InvalidOperationException("Unable to enter the production PerMonitorV2 DPI context.");
        try { WindowsCommandEnvironmentCheck(); }
        finally { SetThreadDpiAwarenessContext(previous); }

        var scratch = Environment.GetEnvironmentVariable("PI_SCRATCH_DIR") ?? Path.GetTempPath();
        var missing = Path.Combine(scratch, Guid.NewGuid().ToString("N"));
        var missingDesktop = Path.Combine(missing, "desktop");
        await using var coordinator = new DesktopMoveCoordinator((_, _, _) => throw new InvalidOperationException());
        var knownFolders = new List<Guid>();
        await using var session = new DesktopManagementSession(Peer, coordinator, NullPlatformLog.Instance,
            queryEnvironment: () => DesktopEnvironmentService.Query((folder, flags) =>
            {
                Check((flags & 0x8000) == 0, "A read-only query requested KF_FLAG_CREATE.");
                knownFolders.Add(folder);
                return folder == new Guid("B4BFCC3A-DB2C-424C-B029-7FE99A87C641") ? (0, missingDesktop) : (3, null);
            }));
        var request = Command("query_environment");
        var queue = Channel.CreateBounded<ProtocolEnvelope>(1);
        await PlatformPipeClient.DispatchDesktopManagementAsync(request, session,
            new PlatformCommandSequenceDispatcher(), queue.Writer, CancellationToken.None).WaitAsync(Deadline);
        var response = await queue.Reader.ReadAsync().AsTask().WaitAsync(Deadline);
        var snapshot = ParseEnvironment(
            response.Payload.GetProperty("success").GetBoolean(),
            response.Payload.GetProperty("data").GetString(),
            response.Payload.TryGetProperty("error", out var err) ? err.GetString() : null);
        Check(response.CorrelationId == request.Id && snapshot.GetProperty("desktop_directory").GetString() == missingDesktop &&
            snapshot.GetProperty("documents_directory").ValueKind == JsonValueKind.Null &&
            snapshot.GetProperty("public_desktop_directory").ValueKind == JsonValueKind.Null &&
            knownFolders.Count == 3 && !Directory.Exists(missing),
            "Query redirected an absent Documents/Desktop path, created storage or lost correlation.");
        var missingDesktopResult = DesktopEnvironmentService.Query((_, _) => (unchecked((int)0x80070003), null));
        Check(!missingDesktopResult.Success && missingDesktopResult.Data is null && missingDesktopResult.NativeErrorCode == unchecked((int)0x80070003),
            "Missing required Desktop facts produced a fallback success or lost native failure.");
    }

    private static void WindowsCommandEnvironmentCheck()
    {
        var first = DesktopEnvironmentService.Query();
        var firstSnapshot = ParseEnvironment(first.Success, first.Data, first.Error);
        var second = DesktopEnvironmentService.Query();
        var secondSnapshot = ParseEnvironment(second.Success, second.Data, second.Error);
        Check(Path.IsPathFullyQualified(firstSnapshot.GetProperty("desktop_directory").GetString()!) &&
            (firstSnapshot.GetProperty("documents_directory").ValueKind == JsonValueKind.Null ||
                Path.IsPathFullyQualified(firstSnapshot.GetProperty("documents_directory").GetString()!)), "Known-folder paths were not absolute.");
        var displays = Displays(firstSnapshot);
        Check(displays.SetEquals(Displays(secondSnapshot)), "Device names changed between observations without a display topology change.");
    }

    private static HashSet<string> Displays(JsonElement snapshot) => snapshot.GetProperty("displays").EnumerateArray()
        .Select(display => display.GetProperty("device_name").GetString()!).ToHashSet(StringComparer.Ordinal);

    private static JsonElement ParseEnvironment(bool success, string? data, string? error = null)
    {
        Check(success && data is not null, $"The desktop environment query did not return native facts ({error ?? "none"}).");
        using var document = JsonDocument.Parse(data!);
        var root = document.RootElement;
        ExactFields(root, "documents_directory", "desktop_directory", "public_desktop_directory", "cursor_device_name", "displays");
        var cursor = root.GetProperty("cursor_device_name").GetString();
        var displays = root.GetProperty("displays").EnumerateArray().ToArray();
        Check(displays.Count(display => display.GetProperty("is_primary").GetBoolean()) == 1 &&
            displays.Count(display => display.GetProperty("device_name").GetString() == cursor) == 1 && Displays(root).Count == displays.Length,
            "Native primary/cursor topology is invalid.");
        foreach (var display in displays)
        {
            ExactFields(display, "device_name", "is_primary", "dpi", "bounds", "work_area");
            Check(display.GetProperty("device_name").GetString()!.StartsWith(@"\\.\DISPLAY", StringComparison.OrdinalIgnoreCase) &&
                display.GetProperty("dpi").GetUInt32() is >= 48 and <= 960, "Expected a stable MONITORINFOEX device name and actual DPI.");
            var bounds = Rect(display.GetProperty("bounds"));
            var area = Rect(display.GetProperty("work_area"));
            Check(area.Left >= bounds.Left && area.Top >= bounds.Top && area.Right <= bounds.Right && area.Bottom <= bounds.Bottom,
                "Work area is not expressed in absolute device pixels within display bounds.");
        }
        return root.Clone();
    }

    private static (int Left, int Top, int Right, int Bottom) Rect(JsonElement rect)
    {
        ExactFields(rect, "left", "top", "right", "bottom");
        var result = (rect.GetProperty("left").GetInt32(), rect.GetProperty("top").GetInt32(),
            rect.GetProperty("right").GetInt32(), rect.GetProperty("bottom").GetInt32());
        Check(result.Item3 > result.Item1 && result.Item4 > result.Item2, "A native rectangle is empty or inverted.");
        return result;
    }

    private static int ValidateWindow(long window, uint peer) => window == FixtureWindow && peer == Peer ? 0 : 5;
    private static TaskCompletionSource<T> Barrier<T>() => new(TaskCreationOptions.RunContinuationsAsynchronously);
    private sealed record Identity
    {
        internal Guid Operation { get; init; } = Guid.NewGuid();
        internal Guid Session { get; init; } = Guid.NewGuid();
        internal ulong Generation { get; init; } = ulong.MaxValue;
    }

    private static JsonObject CancelData(Identity identity) => new()
    {
        ["version"] = 1, ["operation_id"] = identity.Operation.ToString(),
        ["session_id"] = identity.Session.ToString(), ["generation"] = identity.Generation,
    };

    private static JsonObject MoveData(Identity identity, long window = FixtureWindow, uint peer = Peer)
    {
        var data = CancelData(identity);
        data["source_window_handle"] = window;
        data["source_process_id"] = peer;
        data["paths"] = new JsonArray(Sources.Select(path => (JsonNode?)JsonValue.Create(path)).ToArray());
        data["destination_directory"] = Destination;
        return data;
    }

    private static ProtocolEnvelope Command(string action, JsonNode? data = null)
    {
        var body = new JsonObject { ["action"] = action };
        if (data is not null) body["data"] = data.DeepClone();
        return ProtocolEnvelope.Create("platform_command", new { Command = "desktop_management", Data = body });
    }

    private static ProtocolEnvelope ParsePayload(string json)
    {
        using var document = JsonDocument.Parse(json);
        return ProtocolEnvelope.Create("platform_command", document.RootElement);
    }

    private static void ExactFields(JsonElement value, params string[] names) =>
        Check(value.EnumerateObject().Select(field => field.Name).Order(StringComparer.Ordinal).SequenceEqual(names.Order(StringComparer.Ordinal)),
            "Typed wire shape has missing or additional fields.");

    private static void CheckIdentity(JsonElement value, Identity identity) => Check(value.GetProperty("version").GetUInt16() == 1 &&
        value.GetProperty("operation_id").GetGuid() == identity.Operation && value.GetProperty("session_id").GetGuid() == identity.Session &&
        value.GetProperty("generation").GetUInt64() == identity.Generation, "Typed wire lost its operation identity.");

    private static void Check(bool valid, string failure)
    {
        if (!valid) throw new InvalidOperationException(failure);
    }

    private sealed class TestClock : TimeProvider
    {
        private long ticks;
        public override long TimestampFrequency => 1_000;
        public override long GetTimestamp() => ticks;
        internal void Advance(long milliseconds) => ticks += milliseconds;
    }

    private sealed class RecordingLog : IPlatformLog
    {
        internal readonly ConcurrentQueue<Entry> Entries = new();
        public void Write(string level, string eventName, Guid? correlationId = null, IReadOnlyDictionary<string, object?>? fields = null) =>
            Entries.Enqueue(new(eventName, correlationId, fields));
        internal sealed record Entry(string Event, Guid? Correlation, IReadOnlyDictionary<string, object?>? Fields);
    }

    internal sealed class ReaderFixture : IAsyncDisposable
    {
        private readonly CancellationTokenSource stop = new();
        private readonly NamedPipeServerStream server;
        private readonly NamedPipeClientStream client;
        private StreamWriter? writer;
        private Task? reader;
        internal Channel<ProtocolEnvelope> Outgoing { get; } = Channel.CreateBounded<ProtocolEnvelope>(8);
        internal PlatformCommandSequenceDispatcher Dispatcher { get; } = new();

        private ReaderFixture(string name)
        {
            server = new(name, PipeDirection.Out, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);
            client = new(".", name, PipeDirection.In, PipeOptions.Asynchronous);
        }

        internal static async Task<ReaderFixture> Connect(DesktopManagementSession session, uint peer, IPlatformLog log,
            DesktopTabMoveCoordinator? tabs = null)
        {
            var name = "NxTools.DesktopManagement.Fixture." + Guid.NewGuid();
            var fixture = new ReaderFixture(name);
            try
            {
                var connection = fixture.server.WaitForConnectionAsync(fixture.stop.Token);
                await fixture.client.ConnectAsync((int)Deadline.TotalMilliseconds, fixture.stop.Token);
                await connection.WaitAsync(Deadline);
                fixture.writer = new StreamWriter(fixture.server, new UTF8Encoding(false), leaveOpen: true) { AutoFlush = true };
                // Bind the reviewed session without initializing the ordinary adapter and its hooks.
                var pipeClient = new PlatformPipeClient(name, null!, log);
                const BindingFlags privateInstance = BindingFlags.NonPublic | BindingFlags.Instance;
                typeof(PlatformPipeClient).GetField("desktopManagementSession", privateInstance)!.SetValue(pipeClient, session);
                if (tabs is not null)
                    typeof(PlatformPipeClient).GetField("desktopTabMoves", privateInstance)!.SetValue(pipeClient, tabs);
                fixture.reader = (Task)typeof(PlatformPipeClient).GetMethod("ReadLoopAsync", privateInstance)!.Invoke(pipeClient,
                    [new BoundedFrameReader(fixture.client), fixture.Outgoing.Writer, fixture.stop.Token, fixture.Dispatcher, peer,
                        null!, null!, null!, null!, null!, null!])!;
                return fixture;
            }
            catch { await fixture.DisposeAsync(); throw; }
        }

        internal Task Write(ProtocolEnvelope request) => writer!.WriteLineAsync(JsonSerializer.Serialize(request, JsonDefaults.Options)).WaitAsync(Deadline);
        internal Task<ProtocolEnvelope> Receive() => Outgoing.Reader.ReadAsync().AsTask().WaitAsync(Deadline);
        internal void StopReading() => stop.Cancel();

        public async ValueTask DisposeAsync()
        {
            stop.Cancel();
            try
            {
                if (reader is not null) await reader.WaitAsync(Deadline);
            }
            catch (OperationCanceledException) when (stop.IsCancellationRequested) { }
            finally
            {
                writer?.Dispose();
                client.Dispose();
                server.Dispose();
                stop.Dispose();
            }
            await Dispatcher.DrainAsync(Deadline);
        }
    }

    private sealed class OwnedWindow : IDisposable
    {
        private readonly ManualResetEventSlim stop = new();
        private readonly Thread owner;
        internal long Handle { get; }

        internal OwnedWindow()
        {
            var created = Barrier<nint>();
            owner = new Thread(() =>
            {
                var window = CreateWindowExW(0, "STATIC", "", 0x80000000, 0, 0, 16, 16, 0, 0, 0, 0);
                created.SetResult(window);
                if (window == IntPtr.Zero) return;
                stop.Wait();
                DestroyWindow(window);
            }) { IsBackground = true };
            owner.Start();
            try
            {
                Handle = created.Task.WaitAsync(Deadline).GetAwaiter().GetResult().ToInt64();
                Check(Handle != 0, "Cannot create an owned hidden popup fixture.");
            }
            catch { Dispose(); throw; }
        }

        public void Dispose()
        {
            stop.Set();
            Check(owner.Join(Deadline), "Owned popup thread did not exit.");
            stop.Dispose();
        }
    }

    [DllImport("user32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern nint CreateWindowExW(uint exStyle, string className, string title, uint style,
        int x, int y, int width, int height, nint parent, nint menu, nint instance, nint parameter);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern bool DestroyWindow(nint hwnd);
    [DllImport("user32.dll", ExactSpelling = true)] private static extern nint SetThreadDpiAwarenessContext(nint context);
}
