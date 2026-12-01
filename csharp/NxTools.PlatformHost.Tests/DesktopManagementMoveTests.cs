using NxTools.PlatformHost.Windows.DesktopManagement;

namespace NxTools.PlatformHost.Tests;

internal static class DesktopManagementMoveTests
{
    private static readonly TimeSpan Deadline = TimeSpan.FromSeconds(10);

    internal static async Task RetainedStaSlotAndExactCancellation()
    {
        var paths = new[] { "first", "second" };
        var request = new DesktopMoveRequest(Guid.NewGuid(), Guid.NewGuid(), 42, 0, paths, "target", false);
        var entered = new TaskCompletionSource<ApartmentState>(TaskCreationOptions.RunContinuationsAsynchronously);
        var inspect = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var inspected = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var returned = new DesktopMoveResult("partial",
            [new("first", "moved-first", "moved"), new("second", null, "cancelled")]);
        await using var coordinator = new DesktopMoveCoordinator(operation: (frozen, token, _) =>
        {
            if (frozen.OperationId != request.OperationId)
                return new DesktopMoveResult("moved", []);
            entered.SetResult(Thread.CurrentThread.GetApartmentState());
            inspect.Task.WaitAsync(Deadline).GetAwaiter().GetResult();
            inspected.SetResult(frozen.Paths[0] == "first" && token.IsCancellationRequested);
            release.Task.WaitAsync(Deadline).GetAwaiter().GetResult();
            return returned;
        });
        var next = request with { OperationId = Guid.NewGuid() };
        try
        {
            Require(coordinator.TryStart(request, out var completion), "First move was not admitted.");
            Require(await entered.Task.WaitAsync(Deadline) == ApartmentState.STA, "Worker was not STA.");
            Require(!coordinator.Cancel(next.OperationId, request.SessionId, request.Generation), "Wrong operation cancelled.");
            Require(!coordinator.Cancel(request.OperationId, Guid.NewGuid(), request.Generation), "Wrong session cancelled.");
            Require(!coordinator.Cancel(request.OperationId, request.SessionId, request.Generation + 1), "Wrong generation cancelled.");
            Require(coordinator.Cancel(request.OperationId, request.SessionId, request.Generation), "Current cancel was not acknowledged.");
            paths[0] = "modified";
            inspect.SetResult();
            Require(await inspected.Task.WaitAsync(Deadline), "Worker did not receive frozen inputs and cancellation.");
            Require(!completion!.IsCompleted && !coordinator.TryStart(next, out var busy) && busy is null,
                "Cancel released the slot or published terminal before actual worker exit.");
            release.SetResult();
            Require(ReferenceEquals(await completion.WaitAsync(Deadline), returned), "Worker's actual terminal result was replaced.");
            Require(coordinator.TryStart(next, out var second), "Worker exit did not release the slot.");
            Require((await second!.WaitAsync(Deadline)).Outcome == "moved", "Next operation lost its own result.");
        }
        finally
        {
            inspect.TrySetResult();
            release.TrySetResult();
        }
    }

    internal static async Task ShellMovesFilesShortcutAndDirectory()
    {
        using var fixture = new MoveFixture();
        var plain = Path.Combine(fixture.Source, "plain.txt");
        var shortcut = Path.Combine(fixture.Source, "shortcut.lnk");
        var folder = Path.Combine(fixture.Source, "folder");
        Directory.CreateDirectory(Path.Combine(folder, "nested"));
        File.WriteAllText(plain, "plain contents");
        File.WriteAllBytes(shortcut, [0x4c, 0x00, 0x5a]); // Opaque file bytes; no shortcut resolver is used.
        File.WriteAllText(Path.Combine(folder, "nested", "inside.txt"), "nested contents");
        var result = await fixture.Move([plain, shortcut, folder]);
        var moved = new[] { "plain.txt", "shortcut.lnk", "folder" }
            .Select(name => Path.Combine(fixture.Destination, name)).ToArray();
        Require(result.Outcome == "moved" && result.Items.Select(item => item.Destination).SequenceEqual(moved) &&
            result.Items.All(item => item.Outcome == "moved" && item.NativeErrorCode is null or >= 0), Describe(result));
        Require(!Directory.EnumerateFileSystemEntries(fixture.Source).Any(), "Source still has moved entries.");
        Require(File.ReadAllText(moved[0]) == "plain contents", "Plain file contents changed.");
        Require(File.ReadAllBytes(moved[1]).SequenceEqual(new byte[] { 0x4c, 0x00, 0x5a }), "Shortcut bytes changed.");
        Require(File.ReadAllText(Path.Combine(moved[2], "nested", "inside.txt")) == "nested contents", "Folder is incomplete.");
    }

    internal static async Task ShellMovesVerbatimPrefixShortcutAndDirectory()
    {
        using var fixture = new MoveFixture();
        var shortcut = Path.Combine(fixture.Source, "shortcut.lnk");
        File.WriteAllBytes(shortcut, [0x4c, 0x00, 0x5a, 0x01]);
        var verbatimSource = @"\\?\" + shortcut;
        var verbatimDestination = @"\\?\" + fixture.Destination;
        await using var coordinator = new DesktopMoveCoordinator();
        var request = new DesktopMoveRequest(Guid.NewGuid(), Guid.NewGuid(), 1, 0, [verbatimSource], verbatimDestination, false);
        Require(coordinator.TryStart(request, out var task), "Verbatim-prefix Shell move was not admitted.");
        var result = await task!.WaitAsync(Deadline);
        var moved = Path.Combine(fixture.Destination, "shortcut.lnk");
        Require(result.Outcome == "moved" && result.Items.Count == 1 &&
            result.Items[0].Source == verbatimSource && result.Items[0].Outcome == "moved" &&
            result.Items[0].Destination == moved, Describe(result));
        Require(!File.Exists(shortcut) && File.ReadAllBytes(moved).SequenceEqual(new byte[] { 0x4c, 0x00, 0x5a, 0x01 }),
            "Verbatim-prefix shortcut move did not relocate the exact shortcut bytes.");
    }

    internal static async Task ShellCollisionSkipsWithoutOverwriting()
    {
        using var fixture = new MoveFixture();
        var conflict = Path.Combine(fixture.Source, "conflict.txt");
        var existing = Path.Combine(fixture.Destination, "conflict.txt");
        File.WriteAllText(conflict, "source");
        File.WriteAllText(existing, "existing");
        var missingParent = Directory.CreateDirectory(Path.Combine(fixture.Source, "empty")).FullName;
        var missing = Path.Combine(missingParent, "same-name.txt");
        var movable = Path.Combine(fixture.Source, "same-name.txt");
        File.WriteAllText(movable, "move me");
        var result = await fixture.Move([conflict, missing, movable]);
        Require(result.Outcome == "partial" && result.Items.Select(item => item.Outcome)
            .SequenceEqual(new[] { "skipped", "failed", "moved" }), Describe(result));
        Require(result.Items[0].NativeErrorCode == unchecked((int)0x800700b7) && result.Items[0].Destination is null,
            "Conflict was not reported as an untouched source.");
        Require(File.ReadAllText(conflict) == "source" && File.ReadAllText(existing) == "existing",
            "Conflict changed an owned file.");
        Require(!File.Exists(movable) && File.ReadAllText(Path.Combine(fixture.Destination, "same-name.txt")) == "move me",
            "A missing member blocked a valid member with the same name.");
    }

    internal static async Task ShellHeldFileReportsActualPartial()
    {
        using var fixture = new MoveFixture();
        var movable = Path.Combine(fixture.Source, "first.txt");
        var heldPath = Path.Combine(fixture.Source, "held.txt");
        File.WriteAllText(movable, "committed");
        File.WriteAllText(heldPath, "held");
        using var held = new FileStream(heldPath, FileMode.Open, FileAccess.Read, FileShare.Read);
        var reports = 0;
        var result = await fixture.Move([movable, heldPath], _ =>
        {
            reports++;
            throw new InvalidOperationException("Synthetic progress observer failure.");
        });
        Require(reports > 0 && result.Outcome == "partial" && result.Items[0].Outcome == "moved" &&
            result.Items[1] is { Outcome: "failed", NativeErrorCode: unchecked((int)0x80070020) or unchecked((int)0x80270027) },
            Describe(result));
        Require(!File.Exists(movable) && File.ReadAllText(Path.Combine(fixture.Destination, "first.txt")) == "committed",
            "Committed source/target entries do not match the result.");
        Require(File.Exists(heldPath) && !File.Exists(Path.Combine(fixture.Destination, "held.txt")),
            "Held source/target entries do not match the result.");
    }

    internal static async Task ShellCancelsRemainingAfterCommit()
    {
        using var fixture = new MoveFixture();
        var first = Path.Combine(fixture.Source, "first.txt");
        var second = Path.Combine(fixture.Source, "second.txt");
        var moved = Path.Combine(fixture.Destination, "first.txt");
        File.WriteAllText(first, "first");
        File.WriteAllText(second, "second");
        await using var coordinator = new DesktopMoveCoordinator(DesktopMoveService.Move);
        var request = new DesktopMoveRequest(Guid.NewGuid(), Guid.NewGuid(), 1, 0, [first, second], fixture.Destination, false);
        var accepted = false;
        Require(coordinator.TryStart(request, out var task, _ =>
        {
            if (!accepted && File.Exists(moved) && !File.Exists(first))
                accepted = coordinator.Cancel(request.OperationId, request.SessionId, request.Generation);
        }), "Shell move was not admitted.");
        var result = await task!.WaitAsync(Deadline);
        Require(accepted && result.Outcome == "partial" && result.Items[0] is { Outcome: "moved" } &&
            result.Items[1] is { Outcome: "cancelled", Destination: null, NativeErrorCode: not null }, Describe(result));
        Require(File.ReadAllText(moved) == "first" && !File.Exists(first), "First commit was undone or misreported.");
        Require(File.ReadAllText(second) == "second" && !File.Exists(Path.Combine(fixture.Destination, "second.txt")),
            "Cancellation did not leave remaining source in place.");
    }

    internal static async Task ShellLateCollisionPreservesBothEntries()
    {
        using var fixture = new MoveFixture();
        var first = Path.Combine(fixture.Source, "first.txt");
        var second = Path.Combine(fixture.Source, "second.txt");
        var firstTarget = Path.Combine(fixture.Destination, "first.txt");
        var secondTarget = Path.Combine(fixture.Destination, "second.txt");
        File.WriteAllText(first, "first");
        File.WriteAllText(second, "second");
        var placed = false;
        var result = await fixture.Move([first, second], _ =>
        {
            if (placed || !File.Exists(firstTarget)) return;
            File.WriteAllText(secondTarget, "new conflict");
            placed = true;
        });
        Require(placed && result.Outcome == "partial" && result.Items[0].Outcome == "moved" &&
            result.Items[1] is { Outcome: "skipped", NativeErrorCode: unchecked((int)0x800700b7) }, Describe(result));
        Require(File.ReadAllText(second) == "second" && File.ReadAllText(secondTarget) == "new conflict" &&
            Directory.GetFiles(fixture.Destination).Length == 2, "Late conflict caused replacement or automatic rename.");
    }

    private static string Describe(DesktopMoveResult result) => $"Unexpected terminal: {result.Outcome}/{result.NativeErrorCode}; " +
        string.Join(", ", result.Items.Select(item => $"{item.Outcome}/{item.NativeErrorCode}/{item.Destination is not null}"));

    private sealed class MoveFixture : IDisposable
    {
        private readonly string root;
        internal string Source { get; }
        internal string Destination { get; }

        internal MoveFixture()
        {
            var scratch = Environment.GetEnvironmentVariable("PI_SCRATCH_DIR");
            if (string.IsNullOrWhiteSpace(scratch) || !Path.IsPathFullyQualified(scratch) || !Directory.Exists(scratch))
                throw new TestSkippedException("An existing PI_SCRATCH_DIR is required for the move fixture.");
            root = Path.Combine(scratch, $"desktop-move-{Guid.NewGuid():N}");
            Source = Directory.CreateDirectory(Path.Combine(root, "source")).FullName;
            Destination = Directory.CreateDirectory(Path.Combine(root, "destination")).FullName;
        }

        internal async Task<DesktopMoveResult> Move(IReadOnlyList<string> paths, Action<DesktopMoveProgress>? progress = null)
        {
            await using var coordinator = new DesktopMoveCoordinator();
            var request = new DesktopMoveRequest(Guid.NewGuid(), Guid.NewGuid(), 1, 0, paths, Destination, false);
            Require(coordinator.TryStart(request, out var task, progress), "Shell move was not admitted.");
            return await task!.WaitAsync(Deadline);
        }

        public void Dispose() => Directory.Delete(root, recursive: true);
    }

    private static void Require(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }
}
