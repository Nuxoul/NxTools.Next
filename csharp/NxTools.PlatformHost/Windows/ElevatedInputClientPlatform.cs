using System.ComponentModel;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace NxTools.PlatformHost.Windows;

internal interface IElevatedInputClientPlatform
{
    bool VerifyHelper(NamedPipeServerStream pipe, int processId);
    bool RequiresElevatedInput(long window);
    Task WaitForExitAsync(int processId, CancellationToken cancellationToken);
}

internal sealed class ElevatedInputClientPlatform : IElevatedInputClientPlatform
{
    private const uint ProcessSynchronize = 0x00100000;
    private const int ErrorInvalidParameter = 87;

    public bool VerifyHelper(NamedPipeServerStream pipe, int processId) =>
        ElevatedDirectoryHelperPeerVerifier.IsPackagedHelper(pipe, processId);

    internal static uint WindowProcessId(long window)
    {
        _ = GetWindowThreadProcessId(new IntPtr(window), out var processId);
        return processId;
    }

    internal static long ForegroundWindow() => GetForegroundWindow().ToInt64();

    [DllImport("user32.dll")]
    private static extern IntPtr GetForegroundWindow();
    public bool RequiresElevatedInput(long window)
    {
        _ = GetWindowThreadProcessId(new IntPtr(window), out var processId);
        return processId != 0 && ElevatedDirectoryHelperPeerVerifier.IsProcessElevated(processId);
    }

    public async Task WaitForExitAsync(int processId, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        if (processId <= 0)
        {
            throw new ArgumentException($"Process with an Id of {processId} is not running.", nameof(processId));
        }

        var handle = OpenProcess(ProcessSynchronize, false, processId);
        if (handle.IsInvalid)
        {
            var error = Marshal.GetLastWin32Error();
            handle.Dispose();
            if (error == ErrorInvalidParameter)
            {
                throw new ArgumentException($"Process with an Id of {processId} is not running.", nameof(processId));
            }
            throw new Win32Exception(error);
        }

        using var waitHandle = new ProcessWaitHandle(handle);
        await WaitForHandleAsync(waitHandle, cancellationToken).ConfigureAwait(false);
    }

    internal static async Task WaitForHandleAsync(WaitHandle waitHandle, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        if (waitHandle.WaitOne(0))
        {
            return;
        }

        var completion = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        RegisteredWaitHandle? registration = null;
        CancellationTokenRegistration cancelRegistration = default;
        try
        {
            registration = ThreadPool.RegisterWaitForSingleObject(
                waitHandle,
                static (state, _) => ((TaskCompletionSource)state!).TrySetResult(),
                completion,
                Timeout.Infinite,
                executeOnlyOnce: true);
            cancelRegistration = cancellationToken.Register(
                static state =>
                {
                    var (source, token) = ((TaskCompletionSource, CancellationToken))state!;
                    source.TrySetCanceled(token);
                },
                (completion, cancellationToken));
            await completion.Task.ConfigureAwait(false);
        }
        finally
        {
            cancelRegistration.Dispose();
            registration?.Unregister(null);
        }
    }

    private sealed class ProcessWaitHandle : WaitHandle
    {
        public ProcessWaitHandle(SafeWaitHandle handle) => SafeWaitHandle = handle;
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern SafeWaitHandle OpenProcess(
        uint desiredAccess,
        [MarshalAs(UnmanagedType.Bool)] bool inheritHandle,
        int processId);

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);
}
