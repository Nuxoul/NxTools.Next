using System.IO.Pipes;
using NxTools.PlatformHost.Windows;

namespace NxTools.PlatformHost.Tests;

internal static class TrustedUpdatePeerTests
{
    internal static async Task OwnedPipeBindsRunningOwnServiceWithoutProcessAccess()
    {
        var name = "NxTools.PeerFixture." + Guid.NewGuid().ToString("N");
        using var server = new NamedPipeServerStream(name, PipeDirection.InOut, 1,
            PipeTransmissionMode.Byte, PipeOptions.Asynchronous);
        using var client = new NamedPipeClientStream(".", name, PipeDirection.InOut, PipeOptions.Asynchronous);
        using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        var connected = server.WaitForConnectionAsync(deadline.Token);
        await client.ConnectAsync(deadline.Token);
        await connected;
        var reads = 0;
        TrustedUpdatePeer.Verify(client.SafePipeHandle, () =>
        {
            reads++;
            return new((uint)Environment.ProcessId, 4, 0x10);
        });
        Require(reads == 1, "actual pipe PID must be checked against read-only SCM, not process image access");
        foreach (var status in new[]
        {
            new TrustedUpdatePeer.ServiceIdentity((uint)Environment.ProcessId + 1, 4, 0x10),
            new((uint)Environment.ProcessId, 1, 0x10),
            new((uint)Environment.ProcessId, 4, 0x20),
            new(0, 4, 0x10),
        })
        {
            try
            {
                TrustedUpdatePeer.Verify(client.SafePipeHandle, () => status);
                throw new InvalidOperationException("unapproved peer accepted");
            }
            catch (InvalidDataException) { }
        }
        using var closed = new Microsoft.Win32.SafeHandles.SafePipeHandle(IntPtr.Zero, true);
        try
        {
            TrustedUpdatePeer.Verify(closed, () => throw new InvalidOperationException("SCM queried for invalid pipe"));
            throw new InvalidOperationException("invalid pipe accepted");
        }
        catch (System.ComponentModel.Win32Exception) { }
    }

    internal static async Task StartPendingSameOwnServiceSettlesToRunning()
    {
        var name = "NxTools.PeerStartPending." + Guid.NewGuid().ToString("N");
        using var server = new NamedPipeServerStream(name, PipeDirection.InOut, 1,
            PipeTransmissionMode.Byte, PipeOptions.Asynchronous);
        using var client = new NamedPipeClientStream(".", name, PipeDirection.InOut, PipeOptions.Asynchronous);
        using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        var connected = server.WaitForConnectionAsync(deadline.Token);
        await client.ConnectAsync(deadline.Token);
        await connected;
        var pid = (uint)Environment.ProcessId;

        var settleReads = 0;
        TrustedUpdatePeer.Verify(client.SafePipeHandle, () =>
        {
            settleReads++;
            return settleReads < 3 ? new(pid, 2, 0x10) : new(pid, 4, 0x10);
        });
        Require(settleReads == 3, "same-PID own-process StartPending must re-query until Running");

        foreach (var unapprovedStartPending in new[]
        {
            new TrustedUpdatePeer.ServiceIdentity(pid + 1, 2, 0x10),
            new(0, 2, 0x10),
            new(pid, 2, 0x20),
            new(pid, 3, 0x10),
        })
        {
            var reads = 0;
            try
            {
                TrustedUpdatePeer.Verify(client.SafePipeHandle, () =>
                {
                    reads++;
                    return unapprovedStartPending;
                });
                throw new InvalidOperationException("unapproved non-running peer accepted");
            }
            catch (InvalidDataException) { }
            Require(reads == 1, "mismatched PID, shared process or StopPending must reject without retry");
        }

        var failedReads = 0;
        try
        {
            TrustedUpdatePeer.Verify(client.SafePipeHandle, () =>
            {
                failedReads++;
                return failedReads == 1 ? new(pid, 2, 0x10) : new(pid, 1, 0x10);
            });
            throw new InvalidOperationException("StartPending followed by Stopped was accepted");
        }
        catch (InvalidDataException) { }
        Require(failedReads == 2, "StartPending transitioning to Stopped must reject immediately");

        var timeoutReads = 0;
        try
        {
            TrustedUpdatePeer.Verify(client.SafePipeHandle, () =>
            {
                timeoutReads++;
                return new(pid, 2, 0x10);
            }, startPendingTimeout: TimeSpan.FromMilliseconds(40), pollIntervalMs: 5);
            throw new InvalidOperationException("unsettled StartPending was accepted");
        }
        catch (InvalidDataException) { }
        Require(timeoutReads >= 2, "StartPending must remain bounded and reject once timeout expires");

        using var cancelled = new CancellationTokenSource();
        var cancelReads = 0;
        try
        {
            TrustedUpdatePeer.Verify(client.SafePipeHandle, () =>
            {
                cancelReads++;
                cancelled.Cancel();
                return new(pid, 2, 0x10);
            }, cancellationToken: cancelled.Token, startPendingTimeout: TimeSpan.FromSeconds(5), pollIntervalMs: 500);
            throw new InvalidOperationException("cancelled StartPending wait was accepted");
        }
        catch (OperationCanceledException) { }
        Require(cancelReads == 1, "cancellation must interrupt StartPending wait without extra SCM reads");
    }

    private static void Require(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }
}
