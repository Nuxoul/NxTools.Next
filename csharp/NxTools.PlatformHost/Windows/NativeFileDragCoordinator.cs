using System.Diagnostics;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows;

internal delegate void NativeFileDragDiagnostic(
    string stage,
    IReadOnlyDictionary<string, object?>? fields = null);

internal delegate WindowsCommandResult NativeFileDragOperation(
    BeginFileDragCommand command,
    Guid correlationId,
    NativeFileDragDiagnostic reportDiagnostic);

internal sealed class NativeFileDragCoordinator
{
    private readonly IPlatformLog _log;
    private readonly NativeFileDragOperation? _operation;
    private readonly object _activeGate = new();
    private Guid? _activeCorrelationId;
    private long _activeStartedTimestamp;

    public NativeFileDragCoordinator(
        IPlatformLog? log = null,
        NativeFileDragOperation? operation = null)
    {
        _log = log ?? NullPlatformLog.Instance;
        _operation = operation;
    }

    public Task<WindowsCommandResult> BeginAsync(
        BeginFileDragCommand command,
        Guid correlationId,
        CancellationToken cancellationToken)
    {
        if (command.Paths is { } paths) command = command with { Paths = paths.ToArray() };
        return StartAsync(
            new DragSource(command.SourceWindowHandle, command.PreferMove, command.Paths?.Length ?? 1),
            report => _operation is null
                ? ExecuteNativeDrag(command, cancellationToken, report)
                : _operation(command, correlationId, report),
            correlationId,
            cancellationToken);
    }

    public Task<WindowsCommandResult> BeginClipboardAsync(
        BeginClipboardDragCommand command,
        Guid correlationId,
        CancellationToken cancellationToken) =>
        StartAsync(
            new DragSource(command.SourceWindowHandle, PreferMove: false, command.Content.Paths?.Length ?? 1),
            report => NativeFileDragService.TryDragClipboard(
                command.Content, command.SourceWindowHandle, cancellationToken, report),
            correlationId,
            cancellationToken);

    private sealed record DragSource(long WindowHandle, bool PreferMove, int ItemCount);

    private Task<WindowsCommandResult> StartAsync(
        DragSource source,
        Func<NativeFileDragDiagnostic, WindowsCommandResult> operation,
        Guid correlationId,
        CancellationToken cancellationToken)
    {
        if (cancellationToken.IsCancellationRequested)
        {
            return Task.FromCanceled<WindowsCommandResult>(cancellationToken);
        }

        Guid? activeCorrelationId = null;
        double activeElapsedMilliseconds = 0;
        var startedTimestamp = Stopwatch.GetTimestamp();
        lock (_activeGate)
        {
            if (_activeCorrelationId is Guid active)
            {
                activeCorrelationId = active;
                activeElapsedMilliseconds = Stopwatch
                    .GetElapsedTime(_activeStartedTimestamp)
                    .TotalMilliseconds;
            }
            else
            {
                _activeCorrelationId = correlationId;
                _activeStartedTimestamp = startedTimestamp;
            }
        }
        if (activeCorrelationId is not null)
        {
            WriteStage(
                source,
                correlationId,
                "request_rejected_active",
                new Dictionary<string, object?>
                {
                    ["active_correlation_id"] = activeCorrelationId.Value,
                    ["active_elapsed_ms"] = activeElapsedMilliseconds
                });
            return Task.FromResult(NativeFileDragService.DragResult("failed", 0, "A native file drag operation is already active."));
        }

        var completion = new TaskCompletionSource<WindowsCommandResult>(TaskCreationOptions.RunContinuationsAsynchronously);
        var thread = new Thread(() =>
        {
            WindowsCommandResult? result = null;
            try
            {
                WriteStage(source, correlationId, "worker_started", new Dictionary<string, object?>
                {
                    ["managed_thread_id"] = Environment.CurrentManagedThreadId,
                    ["apartment_state"] = Thread.CurrentThread.GetApartmentState().ToString(),
                    ["is_thread_pool_thread"] = Thread.CurrentThread.IsThreadPoolThread
                });
                if (cancellationToken.IsCancellationRequested)
                {
                    WriteStage(source, correlationId, "worker_cancelled_before_operation");
                    return;
                }
                void Report(string stage, IReadOnlyDictionary<string, object?>? fields) =>
                    WriteStage(source, correlationId, stage, fields);
                result = operation(Report);
            }
            catch (Exception exception)
            {
                result = ReportFault("worker_faulted", exception);
            }
            finally
            {
                NativeFileDragService.ReleaseOleForCurrentThread();
                WriteStage(source, correlationId, "worker_exited", new Dictionary<string, object?>
                {
                    ["elapsed_ms"] = Stopwatch.GetElapsedTime(startedTimestamp).TotalMilliseconds
                });
                lock (_activeGate)
                {
                    _activeCorrelationId = null;
                    _activeStartedTimestamp = 0;
                    if (result is not null) completion.TrySetResult(result);
                    else completion.TrySetCanceled(cancellationToken);
                }
            }
        }) { IsBackground = true, Name = "NxTools.NativeFileDrag" };
        try
        {
            thread.SetApartmentState(ApartmentState.STA);
            thread.Start();
        }
        catch (Exception exception)
        {
            var failure = ReportFault("worker_start_failed", exception);
            lock (_activeGate)
            {
                _activeCorrelationId = null;
                _activeStartedTimestamp = 0;
                completion.TrySetResult(failure);
            }
        }
        return completion.Task;

        WindowsCommandResult ReportFault(string stage, Exception exception)
        {
            WriteStage(source, correlationId, stage, new Dictionary<string, object?>
            {
                ["exception_type"] = exception.GetType().FullName,
                ["native_error_code"] = exception.HResult,
            });
            return NativeFileDragService.DragResult("failed", 0, "The native file drag worker failed.", exception.HResult);
        }
    }

    private void WriteStage(
        DragSource source,
        Guid correlationId,
        string stage,
        IReadOnlyDictionary<string, object?>? details = null)
    {
        try
        {
            var fields = new Dictionary<string, object?>
            {
                ["stage"] = stage,
                ["source_window_handle"] = source.WindowHandle,
                ["prefer_move"] = source.PreferMove,
                ["item_count"] = source.ItemCount,
            };
            if (details is not null)
            {
                foreach (var detail in details)
                {
                    fields[detail.Key] = detail.Value;
                }
            }
            _log.Write(
                "info",
                "file_drag.stage",
                correlationId,
                fields);
        }
        catch
        {
            // Diagnostics must not terminate the native drag worker.
        }
    }

    private static WindowsCommandResult ExecuteNativeDrag(
        BeginFileDragCommand command,
        CancellationToken cancellationToken,
        NativeFileDragDiagnostic reportDiagnostic)
    {
        var paths = command.PreferMove ? command.Paths ?? [] : [command.Path];
        var result = NativeFileDragService.TryDragFiles(paths, command.PreferMove, command.SourceWindowHandle,
            cancellationToken, reportDiagnostic);
        reportDiagnostic("operation_completed", new Dictionary<string, object?>
        {
            ["success"] = result.Success,
            ["native_error_code"] = result.NativeErrorCode,
        });
        return result;
    }
}
