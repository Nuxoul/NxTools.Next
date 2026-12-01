using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text.Json;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows;

internal readonly record struct SelectedTextTarget(long TargetWindow, long FocusWindow, uint TargetProcessId);
internal readonly record struct SelectedTextWindow(nint Root, uint ProcessId, int? NativeErrorCode = null);

internal sealed class SelectedTextReader(
    Func<nint, SelectedTextWindow> inspectWindow,
    Func<SelectedTextTarget, Action, string?> readSelection,
    TimeSpan? timeout = null)
{
    private const int MaximumTextLength = 64 * 1024; // UTF-16 code units
    private readonly TimeSpan _timeout = timeout ?? TimeSpan.FromSeconds(2);
    private int _occupied;

    internal SelectedTextReader() : this(InspectWindow, ReadSelection) { }

    internal async Task<WindowsCommandResult> ReadAsync(SelectedTextTarget target, uint desktopProcessId,
        CancellationToken cancellation, Action? onStarted = null)
    {
        if (cancellation.IsCancellationRequested) return new(false, "cancelled");
        if (target.TargetWindow == 0 || target.FocusWindow == 0 || target.TargetProcessId == 0 ||
            target.TargetProcessId == desktopProcessId || target.TargetProcessId == (uint)Environment.ProcessId)
            return new(false, "target_unavailable");
        if (Interlocked.CompareExchange(ref _occupied, 1, 0) != 0) return new(false, "selection_busy");

        var started = Stopwatch.GetTimestamp();
        var completion = new TaskCompletionSource<WindowsCommandResult>(TaskCreationOptions.RunContinuationsAsynchronously);
        try
        {
            var worker = new Thread(() =>
            {
                WindowsCommandResult result;
                try
                {
                    Checkpoint();
                    onStarted?.Invoke();
                    result = Read(target, Checkpoint);
                    Checkpoint();
                }
                catch (OperationCanceledException) when (cancellation.IsCancellationRequested)
                {
                    result = new(false, "cancelled");
                }
                catch (OperationCanceledException) when (Stopwatch.GetElapsedTime(started) >= _timeout)
                {
                    result = new(false, "selection_timed_out");
                }
                catch (Exception error) { result = Failure(error); }
                finally
                {
                    // Only the actual native return and COM cleanup release the slot.
                    Volatile.Write(ref _occupied, 0);
                }
                completion.SetResult(result);
            }) { IsBackground = true, Name = "NxTools selected text" };
            worker.SetApartmentState(ApartmentState.MTA);
            worker.Start();
        }
        catch (Exception error)
        {
            Volatile.Write(ref _occupied, 0);
            return Failure(error);
        }

        try
        {
            return await completion.Task.WaitAsync(_timeout, cancellation).ConfigureAwait(false);
        }
        catch (OperationCanceledException) when (cancellation.IsCancellationRequested) { return new(false, "cancelled"); }
        catch (TimeoutException) { return new(false, "selection_timed_out"); }

        void Checkpoint()
        {
            cancellation.ThrowIfCancellationRequested();
            if (Stopwatch.GetElapsedTime(started) >= _timeout) throw new OperationCanceledException();
        }
    }

    private WindowsCommandResult Read(SelectedTextTarget target, Action checkpoint)
    {
        if (ValidateWindows(target) is { } invalid) return invalid;
        if (target.FocusWindow == target.TargetWindow) return new(false, "selection_unsupported");

        checkpoint();
        var text = readSelection(target, checkpoint);
        checkpoint();
        if (ValidateWindows(target) is { } stale) return stale;
        return text switch
        {
            null => new(false, "selection_unsupported"),
            "" => new(false, "selection_empty"),
            { Length: > MaximumTextLength } => new(false, "selection_failed"),
            _ => new(true, Data: JsonSerializer.Serialize(new { Text = text, SourceUrl = (string?)null }, JsonDefaults.Options))
        };
    }

    private WindowsCommandResult? ValidateWindows(SelectedTextTarget target)
    {
        var root = inspectWindow(new nint(target.TargetWindow));
        if (root.ProcessId != target.TargetProcessId || root.Root.ToInt64() != target.TargetWindow)
            return new(false, "target_unavailable", NativeErrorCode: root.NativeErrorCode);
        if (target.FocusWindow == target.TargetWindow) return null;
        var focus = inspectWindow(new nint(target.FocusWindow));
        return focus.ProcessId == target.TargetProcessId && focus.Root.ToInt64() == target.TargetWindow
            ? null
            : new(false, "target_unavailable", NativeErrorCode: focus.NativeErrorCode);
    }

    private static string? ReadSelection(SelectedTextTarget target, Action checkpoint)
    {
        using var automation = new NativeUiAutomation();
        checkpoint();
        automation.SetTimeouts(1_500, disableAutoSetFocus: true);
        checkpoint();
        using var element = automation.ElementFromHandle(target.FocusWindow);
        checkpoint();
        if (unchecked((uint)element.ProcessId) != target.TargetProcessId || element.NativeWindowHandle != target.FocusWindow)
            return null;
        checkpoint();
        if (element.IsPassword) return null;
        checkpoint();
        using var pattern = element.TextPattern();
        checkpoint();
        return pattern?.ReadSelection(MaximumTextLength, checkpoint);
    }

    internal static WindowsCommandResult Failure(Exception error) => error switch
    {
        InvalidDataException => new(false, "selection_failed"),
        Win32Exception native => new(false, "selection_failed", NativeErrorCode: native.NativeErrorCode),
        { HResult: NativeUiaCom.ElementNotAvailable } => new(false, "target_unavailable", NativeErrorCode: error.HResult),
        { HResult: NativeUiaCom.NotSupported or NativeUiaCom.NoInterface or NativeUiaCom.NotImplemented } =>
            new(false, "selection_unsupported", NativeErrorCode: error.HResult),
        { HResult: NativeUiaCom.TimedOut } => new(false, "selection_timed_out", NativeErrorCode: error.HResult),
        _ => new(false, "selection_failed", NativeErrorCode: error.HResult)
    };

    private static SelectedTextWindow InspectWindow(nint window)
    {
        if (GetWindowThreadProcessId(window, out var processId) == 0)
        {
            var error = Marshal.GetLastPInvokeError();
            return new(0, 0, error == 0 ? null : error);
        }
        return new(GetAncestor(window, 2 /* GA_ROOT */), processId);
    }

    [DllImport("user32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern uint GetWindowThreadProcessId(nint window, out uint processId);

    [DllImport("user32.dll", ExactSpelling = true)]
    private static extern nint GetAncestor(nint window, uint flags);
}

internal sealed partial class WindowsPlatformAdapter
{
    private readonly SelectedTextReader _selectedTextReader = new();

    public Task<WindowsCommandResult> ReadSelectedTextAsync(SelectedTextTarget target, uint desktopProcessId,
        CancellationToken cancellation, Action onStarted)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        return _selectedTextReader.ReadAsync(target, desktopProcessId, cancellation, onStarted);
    }
}
