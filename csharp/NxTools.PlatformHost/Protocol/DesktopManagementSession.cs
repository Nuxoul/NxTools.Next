using System.Diagnostics;
using System.Text.Json;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Windows;
using NxTools.PlatformHost.Windows.DesktopManagement;

namespace NxTools.PlatformHost.Protocol;

internal sealed class DesktopManagementSession(
    uint peerProcessId,
    DesktopMoveCoordinator coordinator,
    IPlatformLog log,
    Func<ProtocolEnvelope, bool>? tryPublish = null,
    Func<long, uint, int>? validateWindow = null,
    Func<WindowsCommandResult>? queryEnvironment = null,
    TimeProvider? timeProvider = null) : IAsyncDisposable
{
    private static readonly TimeSpan ProgressInterval = TimeSpan.FromMilliseconds(250);
    private readonly Func<long, uint, int> validateOwner = validateWindow ?? new WindowMaterialNative().ValidateWindow;
    private readonly TimeProvider clock = timeProvider ?? TimeProvider.System;
    private readonly object gate = new();
    private ActiveMove? active;
    private Task<WindowsCommandResult>? environmentQuery;
    private Task<WindowsCommandResult>? boundsApply;
    private Task<WindowsCommandResult>? shortcutWork;
    private Task<WindowsCommandResult>? itemActionWork;
    private readonly Dictionary<long, DesktopMoveIdentity> drawerWindows = new();
    private Task? drawerRetirement;
    private bool stopped;

    internal Task<WindowsCommandResult> Dispatch(ProtocolEnvelope envelope)
    {
        var started = Stopwatch.GetTimestamp();
        var command = DesktopManagementContract.Parse(envelope);
        lock (gate)
        {
            if (stopped) return Task.FromResult(new WindowsCommandResult(false, "desktop_management_session_retired"));
            return command switch
            {
                DesktopManagementCommand.Move move => StartMove(move, started),
                DesktopManagementCommand.Cancel cancel => Task.FromResult(CancelMove(cancel.Identity, started)),
                DesktopManagementCommand.QueryEnvironment => StartEnvironmentQuery(envelope.CorrelationId ?? envelope.Id),
                DesktopManagementCommand.ApplyClientBounds bounds => StartBoundsApply(bounds, started),
                DesktopManagementCommand.InspectShortcuts inspect => StartInspectShortcuts(inspect, envelope.CorrelationId ?? envelope.Id, started),
                DesktopManagementCommand.SyncDuplicateShortcut sync => StartSyncDuplicateShortcut(sync, started),
                DesktopManagementCommand.RenameItem rename => StartRenameItem(rename, started),
                DesktopManagementCommand.DeleteItems delete => StartDeleteItems(delete, started),
                _ => Task.FromResult(Failure("desktop_management_invalid_request", envelope.CorrelationId ?? envelope.Id, null, started)),
            };
        }
    }

    private Task<WindowsCommandResult> StartMove(DesktopManagementCommand.Move move, long started)
    {
        var identity = move.Identity;
        Task<WindowsCommandResult> Reject(string reason, int? nativeCode = null) =>
            Task.FromResult(Failure(reason, identity.OperationId, identity, started, nativeCode, move.Paths.Length));
        if (peerProcessId == 0 || move.SourceProcessId != peerProcessId)
            return Reject("desktop_management_peer_mismatch", 5);
        if (!DesktopManagementContract.TerminalFits(move))
            return Reject("desktop_management_batch_too_large");
        if (validateOwner(move.SourceWindowHandle, peerProcessId) is var ownerError && ownerError != 0)
            return Reject("desktop_management_invalid_owner", ownerError);
        if (active is not null) return Reject("desktop_management_busy");
        var run = new ActiveMove(identity, started);
        var request = new DesktopMoveRequest(identity.OperationId, identity.SessionId, identity.Generation,
            move.SourceWindowHandle, move.Paths, move.DestinationDirectory);
        if (!coordinator.TryStart(request, out var completion, tryPublish is null ? null : value => ObserveProgress(run, value)))
            return Reject("desktop_management_busy");
        // The input reader does not advance until this exact move is installed. A fast native
        // progress callback cannot acquire the gate before this state is visible.
        active = run;
        run.Completion = CompleteMoveAsync(run, completion);
        return run.Completion;
    }

    private WindowsCommandResult CancelMove(DesktopMoveIdentity identity, long started)
    {
        if (active is not { } run || run.Identity != identity ||
            !coordinator.Cancel(identity.OperationId, identity.SessionId, identity.Generation))
            return Failure("desktop_management_stale_operation", identity.OperationId, identity, started);
        if (!run.CancelRequested)
        {
            run.CancelRequested = true;
            Diagnostic("move.cancel_requested", identity.OperationId, identity, run.Started);
        }
        // A receipt says only that the current worker was asked to cancel.
        return new WindowsCommandResult(true);
    }

    internal void Stop()
    {
        lock (gate)
        {
            if (stopped) return;
            stopped = true;
            // Stop closes admission synchronously. The single cleanup waits for the real
            // apply before its final hide, so a delayed native call cannot outlive cleanup.
            var applying = boundsApply;
            drawerRetirement = Task.Run(() => RetireDrawersAsync(applying));
            if (active is not { } run) return;
            var id = run.Identity;
            coordinator.Cancel(id.OperationId, id.SessionId, id.Generation);
            Diagnostic("native.disconnected", id.OperationId, id, run.Started);
        }
    }

    public ValueTask DisposeAsync()
    {
        Stop();
        lock (gate) return new ValueTask(Task.WhenAll(active?.Completion ?? Task.CompletedTask,
            boundsApply ?? Task.CompletedTask, environmentQuery ?? Task.CompletedTask,
            shortcutWork ?? Task.CompletedTask, itemActionWork ?? Task.CompletedTask,
            drawerRetirement ?? Task.CompletedTask));
    }

    private async Task<WindowsCommandResult> CompleteMoveAsync(ActiveMove run, Task<DesktopMoveResult> completion)
    {
        var terminal = await completion.ConfigureAwait(false);
        lock (gate)
        {
            if (!stopped && run.LatestProgress is { } latest) PublishProgress(run, latest);
            active = null;
        }
        var identity = run.Identity;
        var reply = new DesktopMoveReply(identity.Version, identity.OperationId, identity.SessionId, identity.Generation,
            terminal.Outcome, terminal.Items, terminal.NativeErrorCode);
        // The transport completed even when the typed Shell outcome is failed/partial/cancelled.
        return new WindowsCommandResult(true, Data: JsonSerializer.Serialize(reply, JsonDefaults.Options),
            NativeErrorCode: terminal.NativeErrorCode);
    }

    private void ObserveProgress(ActiveMove run, DesktopMoveProgress value)
    {
        lock (gate)
        {
            if (stopped || active != run) return;
            run.LatestProgress = value;
            var firstKnownTotal = !run.KnownTotalObserved && value.Total != 0;
            run.KnownTotalObserved |= value.Total != 0;
            if (run.PublishedProgress == value) return;
            var now = clock.GetTimestamp();
            if (!firstKnownTotal && run.LastProgressAttempt is { } last && clock.GetElapsedTime(last, now) < ProgressInterval) return;
            run.LastProgressAttempt = now;
            PublishProgress(run, value);
        }
    }

    private void PublishProgress(ActiveMove run, DesktopMoveProgress value)
    {
        if (tryPublish is null || run.PublishedProgress == value) return;
        try
        {
            if (tryPublish(DesktopManagementContract.Progress(run.Identity, value))) run.PublishedProgress = value;
        }
        catch { /* Optional progress cannot change the native outcome. */ }
    }

    private Task<WindowsCommandResult> StartBoundsApply(DesktopManagementCommand.ApplyClientBounds command, long started)
    {
        var id = command.Identity;
        if (peerProcessId == 0 || command.SourceProcessId != peerProcessId)
            return Task.FromResult(Failure("desktop_management_peer_mismatch", id.OperationId, id, started, 5));
        if (boundsApply is { IsCompleted: false })
            return Task.FromResult(Failure("desktop_management_bounds_busy", id.OperationId, id, started));
        Diagnostic("bounds.accepted", id.OperationId, id, started);
        // One occupied slot per original pipe, drained before reconnect. No reader/EventWindow
        // call into the foreign HWND, and no replacement worker on a logical timeout.
        return boundsApply = Task.Run(() =>
        {
            Diagnostic("bounds.started", id.OperationId, id, started);
            WindowsCommandResult result;
            try
            {
                result = DesktopClientBoundsService.Apply(command, peerProcessId, () => RegisterDrawer(command),
                    (stage, category) => Diagnostic(stage, id.OperationId, id, started, category));
            }
            catch (Exception error) { result = new(false, "desktop_management_bounds_failed", NativeErrorCode: error.HResult); }
            Diagnostic(result.Success ? "bounds.completed" : "bounds.failed", id.OperationId, id, started,
                result.Error, result.NativeErrorCode);
            return result;
        });
    }

    private void RegisterDrawer(DesktopManagementCommand.ApplyClientBounds command)
    {
        lock (gate)
        {
            foreach (var window in drawerWindows.Keys.ToArray())
                if (!DesktopClientBoundsService.IsOwned(window, peerProcessId)) drawerWindows.Remove(window);
            // An already-running apply can validate after Stop. Retirement awaits that apply,
            // so its HWND must still join the same connection's final cleanup.
            drawerWindows[command.SourceWindowHandle] = command.Identity;
        }
    }

    private async Task RetireDrawersAsync(Task<WindowsCommandResult>? applying)
    {
        if (applying is not null) await applying.ConfigureAwait(false);
        KeyValuePair<long, DesktopMoveIdentity>[] windows;
        lock (gate)
        {
            windows = drawerWindows.ToArray();
            drawerWindows.Clear();
        }
        foreach (var (window, identity) in windows)
        {
            var started = Stopwatch.GetTimestamp();
            Diagnostic("drawer.hide_started", identity.OperationId, identity, started);
            WindowsCommandResult result;
            try { result = DesktopClientBoundsService.HideOwned(window, peerProcessId); }
            catch (Exception error) { result = new(false, "desktop_management_hide_failed", NativeErrorCode: error.HResult); }
            Diagnostic(result.Success ? "drawer.hidden" : "drawer.hide_failed", identity.OperationId, identity, started,
                result.Error, result.NativeErrorCode);
        }
    }

    private Task<WindowsCommandResult> StartEnvironmentQuery(Guid correlation)
    {
        if (environmentQuery is { IsCompleted: false })
            return Task.FromResult(Failure("desktop_management_environment_busy", correlation, null, Stopwatch.GetTimestamp()));
        // Redirected known folders may need filesystem verification. Do not do it on the pipe reader.
        return environmentQuery = Task.Run(() =>
        {
            var started = Stopwatch.GetTimestamp();
            Diagnostic("environment.started", correlation, null, started);
            WindowsCommandResult result;
            try { result = queryEnvironment is null ? DesktopEnvironmentService.Query() : queryEnvironment(); }
            catch (Exception error) { result = new(false, "desktop_management_environment_failed", NativeErrorCode: error.HResult); }
            Diagnostic(result.Success ? "environment.completed" : "environment.failed", correlation, null, started,
                result.Error, result.NativeErrorCode);
            return result;
        });
    }

    private Task<WindowsCommandResult> StartInspectShortcuts(
        DesktopManagementCommand.InspectShortcuts inspect,
        Guid correlation,
        long started)
    {
        if (shortcutWork is { IsCompleted: false })
            return Task.FromResult(Failure("desktop_management_shortcut_busy", correlation, null, started, itemCount: inspect.Paths.Length));
        return shortcutWork = Task.Run(() =>
        {
            Diagnostic("shortcuts.inspect.started", correlation, null, started, itemCount: inspect.Paths.Length);
            WindowsCommandResult result;
            try { result = DesktopShortcutService.Inspect(inspect.Paths); }
            catch (Exception error) { result = new(false, "desktop_management_shortcut_inspect_failed", NativeErrorCode: error.HResult); }
            Diagnostic(result.Success ? "shortcuts.inspect.completed" : "shortcuts.inspect.failed", correlation, null, started,
                result.Error, result.NativeErrorCode, inspect.Paths.Length);
            return result;
        });
    }

    private Task<WindowsCommandResult> StartSyncDuplicateShortcut(
        DesktopManagementCommand.SyncDuplicateShortcut sync,
        long started)
    {
        if (shortcutWork is { IsCompleted: false })
            return Task.FromResult(Failure("desktop_management_shortcut_busy", sync.OperationId, null, started, itemCount: 1));
        return shortcutWork = Task.Run(() =>
        {
            Diagnostic("shortcuts.sync.started", sync.OperationId, null, started, itemCount: 1);
            WindowsCommandResult result;
            try { result = DesktopShortcutService.SyncDuplicate(sync); }
            catch (Exception error) { result = new(false, "desktop_management_shortcut_sync_failed", NativeErrorCode: error.HResult); }
            Diagnostic(result.Success ? "shortcuts.sync.completed" : "shortcuts.sync.failed", sync.OperationId, null, started,
                result.Error, result.NativeErrorCode, 1);
            return result;
        });
    }

    private Task<WindowsCommandResult> StartRenameItem(
        DesktopManagementCommand.RenameItem rename,
        long started)
    {
        if (peerProcessId == 0 || rename.SourceProcessId != peerProcessId)
            return Task.FromResult(Failure("desktop_management_peer_mismatch", rename.OperationId, null, started, 5, 1));
        if (validateOwner(rename.SourceWindowHandle, peerProcessId) is var ownerError && ownerError != 0)
            return Task.FromResult(Failure("desktop_management_invalid_owner", rename.OperationId, null, started, ownerError, 1));
        if (active is not null || itemActionWork is { IsCompleted: false })
            return Task.FromResult(Failure("desktop_management_busy", rename.OperationId, null, started, itemCount: 1));
        return itemActionWork = Task.Run(() =>
        {
            Diagnostic("item_rename.started", rename.OperationId, null, started, itemCount: 1);
            WindowsCommandResult result;
            try { result = DesktopItemActionService.RenameItem(rename); }
            catch (Exception error) { result = new(false, "desktop_management_item_rename_failed", NativeErrorCode: error.HResult); }
            Diagnostic(result.Success ? "item_rename.completed" : "item_rename.failed", rename.OperationId, null, started,
                result.Error, result.NativeErrorCode, 1);
            return result;
        });
    }

    private Task<WindowsCommandResult> StartDeleteItems(
        DesktopManagementCommand.DeleteItems delete,
        long started)
    {
        if (peerProcessId == 0 || delete.SourceProcessId != peerProcessId)
            return Task.FromResult(Failure("desktop_management_peer_mismatch", delete.OperationId, null, started, 5, delete.Paths.Length));
        if (validateOwner(delete.SourceWindowHandle, peerProcessId) is var ownerError && ownerError != 0)
            return Task.FromResult(Failure("desktop_management_invalid_owner", delete.OperationId, null, started, ownerError, delete.Paths.Length));
        if (active is not null || itemActionWork is { IsCompleted: false })
            return Task.FromResult(Failure("desktop_management_busy", delete.OperationId, null, started, itemCount: delete.Paths.Length));
        return itemActionWork = Task.Run(() =>
        {
            Diagnostic("item_delete.started", delete.OperationId, null, started, itemCount: delete.Paths.Length);
            WindowsCommandResult result;
            try { result = DesktopItemActionService.DeleteItems(delete); }
            catch (Exception error) { result = new(false, "desktop_management_item_delete_failed", NativeErrorCode: error.HResult); }
            Diagnostic(result.Success ? "item_delete.completed" : "item_delete.failed", delete.OperationId, null, started,
                result.Error, result.NativeErrorCode, delete.Paths.Length);
            return result;
        });
    }

    private WindowsCommandResult Failure(string reason, Guid correlation, DesktopMoveIdentity? identity, long started,
        int? nativeCode = null, int? itemCount = null)
    {
        Diagnostic("command.rejected", correlation, identity, started, reason, nativeCode, itemCount);
        return new WindowsCommandResult(false, reason, NativeErrorCode: nativeCode);
    }

    private void Diagnostic(string stage, Guid correlation, DesktopMoveIdentity? identity, long started,
        string? category = null, int? nativeCode = null, int? itemCount = null)
    {
        try
        {
            log.Write(category is null ? "info" : "warning", "desktop_management." + stage, correlation,
                new Dictionary<string, object?>
                {
                    ["session_id"] = identity?.SessionId,
                    ["generation"] = identity?.Generation,
                    ["item_count"] = itemCount,
                    ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds,
                    ["category"] = category,
                    ["native_error_code"] = nativeCode,
                });
        }
        catch { /* Diagnostics cannot affect command or native worker results. */ }
    }

    private sealed class ActiveMove(DesktopMoveIdentity identity, long started)
    {
        internal DesktopMoveIdentity Identity { get; } = identity;
        internal long Started { get; } = started;
        internal Task<WindowsCommandResult> Completion { get; set; } = null!;
        internal bool CancelRequested { get; set; }
        internal bool KnownTotalObserved { get; set; }
        internal long? LastProgressAttempt { get; set; }
        internal DesktopMoveProgress? LatestProgress { get; set; }
        internal DesktopMoveProgress? PublishedProgress { get; set; }
    }
}
