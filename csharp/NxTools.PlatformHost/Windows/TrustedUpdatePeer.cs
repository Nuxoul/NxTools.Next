using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace NxTools.PlatformHost.Windows;

// Called only after protected registration/bootstrap validation. SCM is the authority for
// the live own-process service PID; a medium-integrity client need not open a SYSTEM process.
internal static class TrustedUpdatePeer
{
    private const uint ServiceStartPending = 2;
    private const uint ServiceRunning = 4;
    private const uint ServiceWin32OwnProcess = 0x10;
    private static readonly TimeSpan DefaultStartPendingTimeout = TimeSpan.FromSeconds(5);
    private const int DefaultPollIntervalMs = 20;

    internal readonly record struct ServiceIdentity(uint ProcessId, uint State, uint Type);

    internal static void Verify(SafePipeHandle pipe, Func<ServiceIdentity>? readService = null,
        CancellationToken cancellationToken = default, TimeSpan? startPendingTimeout = null,
        int pollIntervalMs = DefaultPollIntervalMs)
    {
        if (!GetNamedPipeServerProcessId(pipe, out var serverId))
            throw new Win32Exception(Marshal.GetLastWin32Error());
        var query = readService ?? ReadServiceIdentity;
        var timeout = startPendingTimeout ?? DefaultStartPendingTimeout;
        if (timeout < TimeSpan.Zero) timeout = TimeSpan.Zero;
        var pollMs = Math.Max(0, pollIntervalMs);
        var started = Stopwatch.GetTimestamp();
        while (true)
        {
            cancellationToken.ThrowIfCancellationRequested();
            var service = query();
            if (serverId != 0 && service.ProcessId == serverId && service.Type == ServiceWin32OwnProcess)
            {
                if (service.State == ServiceRunning) return;
                // OnStart launches the pipe loop before ServiceBase reports SERVICE_RUNNING to SCM;
                // wait only while SCM already binds this exact own-process PID in SERVICE_START_PENDING.
                if (service.State == ServiceStartPending)
                {
                    var remaining = timeout - Stopwatch.GetElapsedTime(started);
                    if (remaining > TimeSpan.Zero)
                    {
                        var delayMs = (int)Math.Min(pollMs, Math.Ceiling(remaining.TotalMilliseconds));
                        if (delayMs > 0)
                        {
                            if (cancellationToken.CanBeCanceled)
                            {
                                if (cancellationToken.WaitHandle.WaitOne(delayMs))
                                    cancellationToken.ThrowIfCancellationRequested();
                            }
                            else
                            {
                                Thread.Sleep(delayMs);
                            }
                        }
                        continue;
                    }
                }
            }
            throw new InvalidDataException("Updater pipe is not the approved running own-process service.");
        }
    }

    private static ServiceIdentity ReadServiceIdentity()
    {
        using var manager = OpenSCManagerW(null, null, 1); // SC_MANAGER_CONNECT only.
        if (manager.IsInvalid) throw new Win32Exception(Marshal.GetLastWin32Error());
        using var service = OpenServiceW(manager, TrustedUpdateBroker.ServiceName, 4); // SERVICE_QUERY_STATUS only.
        if (service.IsInvalid) throw new Win32Exception(Marshal.GetLastWin32Error());
        if (!QueryServiceStatusEx(service, 0, out var status, (uint)Marshal.SizeOf<ServiceStatusProcess>(), out _))
            throw new Win32Exception(Marshal.GetLastWin32Error());
        return new(status.ProcessId, status.CurrentState, status.ServiceType);
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ServiceStatusProcess
    {
        internal uint ServiceType;
        internal uint CurrentState;
        internal uint ControlsAccepted;
        internal uint Win32ExitCode;
        internal uint ServiceSpecificExitCode;
        internal uint CheckPoint;
        internal uint WaitHint;
        internal uint ProcessId;
        internal uint ServiceFlags;
    }

    private sealed class ServiceHandle : SafeHandleZeroOrMinusOneIsInvalid
    {
        private ServiceHandle() : base(true) { }
        protected override bool ReleaseHandle() => CloseServiceHandle(handle);
    }

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true, ExactSpelling = true)]
    private static extern ServiceHandle OpenSCManagerW(string? machineName, string? databaseName, uint access);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true, ExactSpelling = true)]
    private static extern ServiceHandle OpenServiceW(ServiceHandle manager, string name, uint access);
    [DllImport("advapi32.dll", SetLastError = true, ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool QueryServiceStatusEx(ServiceHandle service, uint level,
        out ServiceStatusProcess status, uint size, out uint needed);
    [DllImport("advapi32.dll", SetLastError = true, ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseServiceHandle(IntPtr handle);
    [DllImport("kernel32.dll", SetLastError = true, ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetNamedPipeServerProcessId(SafePipeHandle pipe, out uint processId);
}
