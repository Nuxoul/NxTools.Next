using System.Diagnostics;
using NxTools.PlatformHost.Diagnostics;

namespace NxTools.PlatformHost.Windows.DesktopManagement;

// Owned by EventWindow's SystemEvents subscription. No monitor enumeration or idle polling.
internal sealed class DesktopEnvironmentNotifier : IDisposable
{
    private static readonly TimeSpan Interval = TimeSpan.FromMilliseconds(150);
    private readonly object gate = new();
    private readonly Func<DesktopEnvironmentChangedEvent, CancellationToken, ValueTask> publish;
    private readonly IPlatformLog log;
    private readonly ITimer timer;
    private readonly CancellationTokenSource cancellation = new();
    private DesktopEnvironmentChangedEvent? pending;
    private Task? publication;
    private long started;
    private bool stopped;

    internal DesktopEnvironmentNotifier(Func<DesktopEnvironmentChangedEvent, CancellationToken, ValueTask> publish,
        IPlatformLog log, TimeProvider? clock = null)
    {
        this.publish = publish;
        this.log = log;
        timer = (clock ?? TimeProvider.System).CreateTimer(_ => Flush(), null, Timeout.InfiniteTimeSpan, Timeout.InfiniteTimeSpan);
    }

    internal void Signal()
    {
        lock (gate)
        {
            if (stopped || pending is not null) return;
            pending = new(Guid.NewGuid());
            started = Stopwatch.GetTimestamp();
            Diagnostic("accepted", pending.CorrelationId);
            timer.Change(Interval, Timeout.InfiniteTimeSpan);
        }
    }

    private void Flush()
    {
        lock (gate)
        {
            if (stopped || pending is not { } value) return;
            // At most one asynchronous channel writer. Backpressure retains this invalidation
            // without dropping the last topology change, retry timers or blocking SystemEvents.
            publication = PublishAsync(value);
        }
    }

    private async Task PublishAsync(DesktopEnvironmentChangedEvent value)
    {
        var stage = "completed";
        try { await publish(value, cancellation.Token).ConfigureAwait(false); }
        catch (OperationCanceledException) when (cancellation.IsCancellationRequested) { stage = "cancelled"; }
        catch { stage = "failed"; }
        lock (gate)
        {
            if (!stopped) Diagnostic(stage, value.CorrelationId);
            pending = null;
        }
    }

    public void Dispose()
    {
        lock (gate)
        {
            if (stopped) return;
            stopped = true;
            if (pending is { } value) Diagnostic("cancelled", value.CorrelationId);
            pending = null;
            timer.Dispose();
            cancellation.Cancel();
            if (publication is null) cancellation.Dispose();
            else _ = publication.ContinueWith(_ => cancellation.Dispose(), CancellationToken.None,
                TaskContinuationOptions.ExecuteSynchronously, TaskScheduler.Default);
        }
    }

    private void Diagnostic(string stage, Guid correlation)
    {
        try
        {
            log.Write(stage == "failed" ? "warning" : "info", "desktop_management.environment_changed." + stage, correlation,
                new Dictionary<string, object?>
                {
                    ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds,
                    ["native_error_code"] = 0,
                });
        }
        catch { /* Optional diagnostics never affect event publication. */ }
    }
}
