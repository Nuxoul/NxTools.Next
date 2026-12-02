using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows.BlueLightFilter;

/// <summary>
/// Pipe-session owner for the blue-light filter; guarantees display restoration on disconnect.
/// </summary>
internal sealed class BlueLightFilterSession : IAsyncDisposable
{
    private readonly BlueLightFilterCoordinator _coordinator;
    private int _stopped;

    public BlueLightFilterSession(
        Func<ProtocolEnvelope, bool> publishEnvelope,
        IPlatformLog log)
    {
        _coordinator = new BlueLightFilterCoordinator(
            (payload, correlationId) =>
            {
                if (Volatile.Read(ref _stopped) != 0)
                {
                    return;
                }
                _ = publishEnvelope(BlueLightFilterContract.CreateEventEnvelope(payload, correlationId));
            },
            log);
    }

    public Task<WindowsCommandResult> DispatchAsync(ProtocolEnvelope request, CancellationToken cancellationToken)
    {
        BlueLightFilterApplyRequest parsed;
        try
        {
            parsed = BlueLightFilterContract.ParseCommand(request);
        }
        catch (Exception error)
        {
            return Task.FromResult(new WindowsCommandResult(false, error.Message));
        }

        if (Volatile.Read(ref _stopped) != 0 || cancellationToken.IsCancellationRequested)
        {
            return Task.FromResult(new WindowsCommandResult(false, "blue_light_filter_stopped"));
        }

        return _coordinator.ApplyAsync(parsed, request.Id, cancellationToken);
    }

    public void Stop()
    {
        if (Interlocked.Exchange(ref _stopped, 1) != 0)
        {
            return;
        }
        _coordinator.Stop("disconnect");
    }

    public ValueTask DisposeAsync()
    {
        Stop();
        _coordinator.Dispose();
        return ValueTask.CompletedTask;
    }
}
