using System.Diagnostics;
using System.Text.Json;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows.DesktopManagement;

internal sealed class DesktopTabMoveCoordinator(
    IPlatformLog log,
    Func<DesktopTabMoveCommand, CancellationToken, DesktopTabMoveResult>? operation = null) : IAsyncDisposable
{
    private readonly object gate = new();
    private ActiveMove? active;
    private bool stopped;

    internal Task<WindowsCommandResult> BeginAsync(DesktopTabMoveCommand command, uint peerProcessId, CancellationToken token)
    {
        lock (gate)
        {
            string? rejection = !command.IsValid ? "desktop_tab_move_invalid_request" :
                peerProcessId == 0 || peerProcessId != command.SourceProcessId ? "desktop_tab_move_peer_mismatch" :
                stopped ? "desktop_tab_move_session_retired" : active is not null ? "desktop_tab_move_busy" : null;
            if (rejection is not null)
            {
                Diagnostic(command, "rejected", Stopwatch.GetTimestamp(), rejection);
                return Task.FromResult(new WindowsCommandResult(false, rejection));
            }
            var run = new ActiveMove(command, token);
            active = run;
            Diagnostic(command, "accepted", run.Started);
            try
            {
                var worker = new Thread(() => Run(run)) { IsBackground = true, Name = "NxTools.DesktopTabMove" };
                worker.SetApartmentState(ApartmentState.STA);
                worker.Start();
            }
            catch (Exception error) { Finish(run, new("failed", null, null, error.HResult)); }
            return run.Completion.Task;
        }
    }

    internal void Stop()
    {
        lock (gate)
        {
            if (stopped) return;
            stopped = true;
            active?.RequestCancellation();
        }
    }

    public ValueTask DisposeAsync()
    {
        lock (gate)
        {
            Stop();
            return new ValueTask(active?.Completion.Task ?? Task.CompletedTask);
        }
    }

    private void Run(ActiveMove run)
    {
        DesktopTabMoveResult result;
        try
        {
            Diagnostic(run.Command, "started", run.Started);
            result = operation is null ? DesktopTabMoveService.Move(run.Command, run.Cancellation.Token) :
                operation(run.Command, run.Cancellation.Token);
        }
        catch (OperationCanceledException) when (run.Cancellation.IsCancellationRequested) { result = new("cancelled", null, null, null); }
        catch (Exception error) { result = new("failed", null, null, error.HResult); }
        Finish(run, result);
    }

    private void Finish(ActiveMove run, DesktopTabMoveResult result)
    {
        var command = run.Command;
        Diagnostic(command, "completed", run.Started, result.Outcome, result.NativeErrorCode);
        var reply = new DesktopTabMoveReply(command.Version, command.OperationId, command.SessionId, command.Generation,
            result.Outcome, result.InitialBounds, result.FinalBounds, result.NativeErrorCode);
        lock (gate)
        {
            active = null;
            run.DisposeCancellation();
            run.Completion.SetResult(new WindowsCommandResult(true, Data: JsonSerializer.Serialize(reply, JsonDefaults.Options),
                NativeErrorCode: result.NativeErrorCode));
        }
    }

    private void Diagnostic(DesktopTabMoveCommand command, string stage, long started, string? outcome = null, int? nativeCode = null)
    {
        try
        {
            log.Write("info", "desktop_management.tab_move." + stage, command.OperationId, new Dictionary<string, object?>
            {
                ["session_id"] = command.SessionId,
                ["generation"] = command.Generation,
                ["outcome"] = outcome,
                ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds,
                ["native_error_code"] = nativeCode,
            });
        }
        catch { /* Observation cannot alter the gesture's actual terminal result. */ }
    }

    private sealed class ActiveMove(DesktopTabMoveCommand command, CancellationToken token)
    {
        internal DesktopTabMoveCommand Command { get; } = command;
        internal CancellationTokenSource Cancellation { get; } = CancellationTokenSource.CreateLinkedTokenSource(token);
        internal TaskCompletionSource<WindowsCommandResult> Completion { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        internal long Started { get; } = Stopwatch.GetTimestamp();
        private Task? cancellationCallbacks;
        internal void RequestCancellation() => cancellationCallbacks ??= Cancellation.CancelAsync();
        internal void DisposeCancellation()
        {
            if (cancellationCallbacks is null) Cancellation.Dispose();
            else _ = cancellationCallbacks.ContinueWith(task =>
            {
                _ = task.Exception;
                Cancellation.Dispose();
            }, CancellationToken.None, TaskContinuationOptions.ExecuteSynchronously, TaskScheduler.Default);
        }
    }
}
