using System.Diagnostics;
using NxTools.PlatformHost.Diagnostics;

namespace NxTools.PlatformHost.Windows.DesktopManagement;

// Watches direct shortcut children (.lnk/.url/.website) on User and Public Desktop folders
// and emits a single path-free coalesced invalidation event after installer writes settle.
internal sealed class DesktopShortcutWatcher : IDisposable
{
    private static readonly TimeSpan CoalesceInterval = TimeSpan.FromMilliseconds(600);
    private readonly object gate = new();
    private readonly Func<DesktopShortcutsChangedEvent, CancellationToken, ValueTask> publish;
    private readonly IPlatformLog log;
    private readonly ITimer timer;
    private readonly CancellationTokenSource cancellation = new();
    private readonly List<FileSystemWatcher> watchers = [];
    private DesktopShortcutsChangedEvent? pending;
    private Task? publication;
    private long started;
    private bool stopped;

    internal DesktopShortcutWatcher(
        Func<DesktopShortcutsChangedEvent, CancellationToken, ValueTask> publish,
        IPlatformLog log,
        IReadOnlyList<string>? directories = null,
        TimeProvider? clock = null)
    {
        this.publish = publish;
        this.log = log;
        timer = (clock ?? TimeProvider.System).CreateTimer(
            _ => Flush(), null, Timeout.InfiniteTimeSpan, Timeout.InfiniteTimeSpan);
        foreach (var directory in directories ?? DesktopEnvironmentService.ResolveDesktopDirectories())
        {
            TryAddWatcher(directory);
        }
    }

    internal static bool IsShortcutFileName(string? name)
    {
        if (string.IsNullOrWhiteSpace(name)) return false;
        var extension = Path.GetExtension(name);
        return extension.Equals(".lnk", StringComparison.OrdinalIgnoreCase)
            || extension.Equals(".url", StringComparison.OrdinalIgnoreCase)
            || extension.Equals(".website", StringComparison.OrdinalIgnoreCase);
    }

    private void TryAddWatcher(string directory)
    {
        if (string.IsNullOrWhiteSpace(directory) || !Directory.Exists(directory)) return;
        try
        {
            var watcher = new FileSystemWatcher(directory)
            {
                IncludeSubdirectories = false,
                NotifyFilter = NotifyFilters.FileName | NotifyFilters.LastWrite,
                InternalBufferSize = 32 * 1024,
            };
            watcher.Created += OnFileChanged;
            watcher.Changed += OnFileChanged;
            watcher.Renamed += OnFileRenamed;
            watcher.Error += OnWatcherError;
            watcher.EnableRaisingEvents = true;
            watchers.Add(watcher);
        }
        catch (Exception error)
        {
            Diagnostic("watch_failed", Guid.NewGuid(), error.HResult);
        }
    }

    private void OnFileChanged(object sender, FileSystemEventArgs e)
    {
        if (IsShortcutFileName(e.Name)) Signal();
    }

    private void OnFileRenamed(object sender, RenamedEventArgs e)
    {
        if (IsShortcutFileName(e.Name) || IsShortcutFileName(e.OldName)) Signal();
    }

    private void OnWatcherError(object sender, ErrorEventArgs e)
    {
        Signal();
    }

    internal void Signal()
    {
        lock (gate)
        {
            if (stopped) return;
            if (pending is null)
            {
                pending = new(Guid.NewGuid());
                started = Stopwatch.GetTimestamp();
                Diagnostic("accepted", pending.CorrelationId, 0);
            }
            timer.Change(CoalesceInterval, Timeout.InfiniteTimeSpan);
        }
    }

    private void Flush()
    {
        lock (gate)
        {
            if (stopped || pending is not { } value) return;
            publication = PublishAsync(value);
        }
    }

    private async Task PublishAsync(DesktopShortcutsChangedEvent value)
    {
        var stage = "completed";
        try { await publish(value, cancellation.Token).ConfigureAwait(false); }
        catch (OperationCanceledException) when (cancellation.IsCancellationRequested) { stage = "cancelled"; }
        catch { stage = "failed"; }
        lock (gate)
        {
            if (!stopped) Diagnostic(stage, value.CorrelationId, 0);
            if (pending == value) pending = null;
        }
    }

    public void Dispose()
    {
        lock (gate)
        {
            if (stopped) return;
            stopped = true;
            foreach (var watcher in watchers)
            {
                try
                {
                    watcher.EnableRaisingEvents = false;
                    watcher.Dispose();
                }
                catch { /* Best-effort watcher disposal. */ }
            }
            watchers.Clear();
            if (pending is { } value) Diagnostic("cancelled", value.CorrelationId, 0);
            pending = null;
            timer.Dispose();
            cancellation.Cancel();
            if (publication is null) cancellation.Dispose();
            else _ = publication.ContinueWith(_ => cancellation.Dispose(), CancellationToken.None,
                TaskContinuationOptions.ExecuteSynchronously, TaskScheduler.Default);
        }
    }

    private void Diagnostic(string stage, Guid correlation, int nativeCode)
    {
        try
        {
            log.Write(stage is "failed" or "watch_failed" ? "warning" : "info",
                "desktop_management.shortcuts_changed." + stage, correlation,
                new Dictionary<string, object?>
                {
                    ["elapsed_ms"] = started == 0 ? 0.0 : Stopwatch.GetElapsedTime(started).TotalMilliseconds,
                    ["native_error_code"] = nativeCode,
                });
        }
        catch { /* Optional diagnostics never affect watcher delivery. */ }
    }
}
