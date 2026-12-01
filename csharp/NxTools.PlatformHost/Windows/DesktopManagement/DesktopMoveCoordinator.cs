using System.Diagnostics;
using System.Diagnostics.CodeAnalysis;
using NxTools.PlatformHost.Diagnostics;

namespace NxTools.PlatformHost.Windows.DesktopManagement;

internal sealed class DesktopMoveCoordinator(
    Func<DesktopMoveRequest, CancellationToken, Action<DesktopMoveProgress>?, DesktopMoveResult>? operation = null,
    IPlatformLog? log = null) : IAsyncDisposable
{
    private readonly object gate = new();
    private ActiveMove? active;
    private bool stopped;

    internal bool TryStart(DesktopMoveRequest request,
        [NotNullWhen(true)] out Task<DesktopMoveResult>? completion, Action<DesktopMoveProgress>? progress = null)
    {
        lock (gate)
        {
            completion = null;
            if (stopped || active is not null) return false;
            var run = new ActiveMove(request with { Paths = Array.AsReadOnly(request.Paths.ToArray()) });
            active = run;
            completion = run.Completion.Task;
            try
            {
                var worker = new Thread(() => Run(run, progress)) { IsBackground = true, Name = "NxTools.DesktopMove" };
                worker.SetApartmentState(ApartmentState.STA);
                worker.Start();
            }
            catch (Exception exception)
            {
                Finish(run, Failed(run.Request, exception.HResult));
            }
            return true;
        }
    }

    internal bool Cancel(Guid operationId, Guid sessionId, ulong generation)
    {
        lock (gate)
        {
            if (active is not {} run || run.Request.OperationId != operationId || run.Request.SessionId != sessionId ||
                run.Request.Generation != generation) return false;
            run.RequestCancellation();
            return true;
        }
    }

    internal void Stop()
    {
        lock (gate)
        {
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

    private void Run(ActiveMove run, Action<DesktopMoveProgress>? progress)
    {
        DesktopMoveResult? terminal = null;
        try
        {
            Diagnostic(run, "intent.accepted");
            Diagnostic(run, "move.started");
            terminal = (operation ?? DesktopMoveService.Move)(run.Request, run.Cancellation.Token, progress);
        }
        catch (OperationCanceledException exception) when (run.Cancellation.IsCancellationRequested)
        {
            terminal = new DesktopMoveResult("cancelled",
                run.Request.Paths.Select(path => new DesktopMoveItemResult(path, null, "cancelled", exception.HResult)).ToArray(),
                exception.HResult);
        }
        catch (Exception exception)
        {
            terminal = Failed(run.Request, exception.HResult);
        }
        finally
        {
            Finish(run, terminal!);
        }
    }

    private static DesktopMoveResult Failed(DesktopMoveRequest request, int code) => new("failed",
        request.Paths.Select(path => new DesktopMoveItemResult(path, null, "failed", code)).ToArray(), code);

    private void Finish(ActiveMove run, DesktopMoveResult result)
    {
        Diagnostic(run, result.Outcome switch
        {
            "cancelled" => "move.cancelled",
            "failed" => "move.failed",
            _ => "move.completed",
        }, result);
        lock (gate)
        {
            run.DisposeCancellation();
            active = null;
            run.Completion.SetResult(result);
        }
    }

    private void Diagnostic(ActiveMove run, string stage, DesktopMoveResult? result = null)
    {
        try
        {
            log?.Write("info", "desktop_management." + stage, run.Request.OperationId, new Dictionary<string, object?>
            {
                ["session_id"] = run.Request.SessionId,
                ["generation"] = run.Request.Generation,
                ["item_count"] = run.Request.Paths.Count,
                ["elapsed_ms"] = run.Elapsed.ElapsedMilliseconds,
                ["outcome"] = result?.Outcome,
                ["native_error_code"] = result?.NativeErrorCode,
            });
        }
        catch { /* Observation cannot change the Shell result. */ }
    }

    private sealed class ActiveMove(DesktopMoveRequest request)
    {
        internal DesktopMoveRequest Request { get; } = request;
        internal CancellationTokenSource Cancellation { get; } = new();
        internal TaskCompletionSource<DesktopMoveResult> Completion { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        internal Stopwatch Elapsed { get; } = Stopwatch.StartNew();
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
