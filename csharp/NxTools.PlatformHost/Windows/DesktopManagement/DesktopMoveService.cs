using System.Diagnostics;
using System.Runtime.InteropServices;
using static NxTools.PlatformHost.Windows.DesktopManagement.DesktopMoveNative;

namespace NxTools.PlatformHost.Windows.DesktopManagement;

internal static class DesktopMoveService
{
    private static readonly StringComparer PathComparer = StringComparer.OrdinalIgnoreCase;

    internal static DesktopMoveResult Move(DesktopMoveRequest request, CancellationToken cancellationToken,
        Action<DesktopMoveProgress>? progress = null)
    {
        var entries = request.Paths.Select(source => new MoveEntry(source)).ToArray();
        if (Thread.CurrentThread.GetApartmentState() != ApartmentState.STA)
            return Result(entries, WrongThread);
        if (entries.Length == 0 || !Path.IsPathFullyQualified(request.DestinationDirectory))
            return Result(entries, InvalidArgument);
        if (cancellationToken.IsCancellationRequested)
            return Result(entries, Cancelled);
        var owner = request.AllowUserInterface ? new IntPtr(request.OwnerWindowHandle) : IntPtr.Zero;
        if (request.AllowUserInterface && (owner == IntPtr.Zero || !IsWindow(owner)))
            return Result(entries, InvalidWindow);

        IFileOperation? operation = null;
        IShellItem? destination = null;
        ProgressSink? sink = null;
        uint? subscription = null;
        int? code = null;
        try
        {
            var destinationPath = Normalize(request.DestinationDirectory);
            if (!File.GetAttributes(destinationPath).HasFlag(FileAttributes.Directory))
                return Result(entries, DirectoryRequired);
            var ready = Prepare(entries, destinationPath, request.AllowUserInterface, cancellationToken);
            if (cancellationToken.IsCancellationRequested) return Result(entries, Cancelled);
            if (ready.Count == 0) return Result(entries, null);
            if (owner != IntPtr.Zero && !IsWindow(owner)) return Result(entries, InvalidWindow);

            operation = CreateOperation();
            uint flags = NoConnectedElements;
            if (!request.AllowUserInterface) flags |= NoUi | NoCopyHooks | RenameOnCollision;
            Check(operation.SetOperationFlags(flags));
            if (owner != IntPtr.Zero) Check(operation.SetOwnerWindow(owner));
            destination = CreateItem(destinationPath);
            sink = new ProgressSink(ready, owner, cancellationToken, progress);
            Check(operation.Advise(sink, out var cookie));
            subscription = cookie;
            var queued = false;
            var queuedTargets = new HashSet<string>(PathComparer);
            foreach (var entry in ready.Values)
            {
                if (cancellationToken.IsCancellationRequested) return Result(entries, Cancelled);
                if (!request.AllowUserInterface && queuedTargets.Contains(entry.ExpectedDestination!))
                { entry.Set("skipped", AlreadyExists); continue; }
                IShellItem? source = null;
                try
                {
                    source = CreateItem(entry.Path!);
                    Check(operation.MoveItem(source, destination, null, null));
                    queued = true;
                    if (!request.AllowUserInterface) queuedTargets.Add(entry.ExpectedDestination!);
                }
                catch (COMException exception)
                {
                    entry.Set("failed", exception.HResult);
                }
                finally
                {
                    if (source is not null) Marshal.ReleaseComObject(source);
                }
            }
            if (!queued) return Result(entries, null);
            var stopped = sink.CheckContinue();
            if (stopped < 0) return Result(entries, stopped);

            var performed = operation.PerformOperations();
            var status = operation.GetAnyOperationsAborted(out var aborted);
            code = sink.StopCode ?? NegativeCode(sink.FinishCode) ?? NegativeCode(performed) ?? NegativeCode(status);
            if (status >= 0 && aborted && code is null && ready.Values.Any(entry => !entry.HasTerminalObservation))
                code = Cancelled;
            sink.Flush();
        }
        catch (Exception exception) when (exception is COMException or IOException or UnauthorizedAccessException or ArgumentException)
        {
            code = exception.HResult;
        }
        finally
        {
            if (subscription is { } cookie) _ = operation!.Unadvise(cookie);
            if (destination is not null) Marshal.ReleaseComObject(destination);
            if (operation is not null) Marshal.ReleaseComObject(operation);
        }
        return Result(entries, code);
    }

    private static Dictionary<string, MoveEntry> Prepare(MoveEntry[] entries, string destination, bool allowUi,
        CancellationToken cancellationToken)
    {
        var ready = new Dictionary<string, MoveEntry>(PathComparer);
        foreach (var entry in entries)
        {
            if (cancellationToken.IsCancellationRequested) break;
            try
            {
                if (!Path.IsPathFullyQualified(entry.Source)) { entry.Set("failed", InvalidArgument); continue; }
                var path = Normalize(entry.Source);
                if (Path.GetFileName(path) is not { Length: > 0 } name) { entry.Set("failed", InvalidArgument); continue; }
                var target = Path.Combine(destination, name);
                if (PathComparer.Equals(path, target)) { entry.Set("failed", SameFile); continue; }
                if (PathComparer.Equals(path, destination) || IsUnder(destination, path))
                { entry.Set("failed", DestinationSubtree); continue; }
                if (ready.ContainsKey(path)) { entry.Set("skipped", InvalidArgument); continue; }
                // Shell can queue a missing parsing name and later abort the entire batch on it.
                _ = File.GetAttributes(path);
                entry.Path = path;
                entry.ExpectedDestination = target;
                entry.TargetExisted = EntryExists(target);
                if (!allowUi && entry.TargetExisted)
                { entry.Set("skipped", AlreadyExists); continue; }
                ready.Add(path, entry);
            }
            catch (Exception exception) when (exception is ArgumentException or IOException or UnauthorizedAccessException)
            {
                entry.Set("failed", exception.HResult);
            }
        }
        return ready;
    }

    private static string Normalize(string path) =>
        Path.TrimEndingDirectorySeparator(Path.GetFullPath(StripVerbatimPrefix(path)));

    internal static string StripVerbatimPrefix(string path)
    {
        if (path.StartsWith(@"\\?\UNC\", StringComparison.OrdinalIgnoreCase))
            return @"\\" + path[8..];
        if (path.StartsWith(@"\\?\", StringComparison.Ordinal))
            return path[4..];
        return path;
    }

    private static bool IsUnder(string path, string directory) => path.Length > directory.Length &&
        path[directory.Length] == Path.DirectorySeparatorChar && path.StartsWith(directory, StringComparison.OrdinalIgnoreCase);

    private static bool EntryExists(string path)
    {
        try { _ = File.GetAttributes(path); return true; }
        catch (FileNotFoundException) { return false; }
        catch (DirectoryNotFoundException) { return false; }
    }

    private static bool? ObserveEntry(string path)
    {
        try { return EntryExists(path); }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException) { return null; }
    }

    private static int? NegativeCode(int hr) => hr < 0 ? hr : null;
    private static int? NonzeroCode(int hr) => hr == 0 ? null : hr;

    private static DesktopMoveResult Result(MoveEntry[] entries, int? code)
    {
        var items = entries.Select(entry => entry.Resolve(code)).ToArray();
        var outcome = items.Length == 0 ? "failed" :
            items.All(item => item.Outcome == "moved") && (code is null || IsCancellation(code.Value)) ? "moved" :
            items.Any(item => item.Outcome is "moved" or "partial") ? "partial" :
            items.Any(item => item.Outcome == "failed") ? "failed" :
            items.Any(item => item.Outcome == "cancelled") ? "cancelled" : "skipped";
        return new(outcome, items, code ?? items.FirstOrDefault(item => item.Outcome != "moved" && item.NativeErrorCode is not null)?.NativeErrorCode);
    }

    private sealed class MoveEntry(string source)
    {
        internal string Source { get; } = source;
        internal string? Path { get; set; }
        internal string? ExpectedDestination { get; set; }
        internal bool TargetExisted { get; set; }
        internal bool Started { get; set; }
        internal int? MoveCode { get; set; }
        internal int? ChildCode { get; set; }
        internal bool ChildMoved { get; set; }
        internal string? ActualDestination { get; set; }
        private DesktopMoveItemResult? result;

        internal void Set(string outcome, int code) => result = new(Source, null, outcome, code);

        internal bool HasTerminalObservation => result is not null || MoveCode is not null;

        internal DesktopMoveItemResult Resolve(int? batchCode)
        {
            if (result is not null) return result;
            if (MoveCode is UserIgnored && !ChildMoved) return new(Source, null, "skipped", MoveCode);

            var code = ChildCode ?? (MoveCode is { } hr ? NonzeroCode(hr) : null);
            var target = ActualDestination ?? ExpectedDestination;
            // A pre-existing target alone is not evidence of any move or merge. A native post callback
            // or a newly published target supplies the evidence; a failed native result never means moved.
            if (Started && target is not null && (ChildMoved || ActualDestination is not null || !TargetExisted) &&
                ObserveEntry(target) is true)
            {
                if (ObserveEntry(Path!) is false && code is null or >= 0 && MoveCode is not UserIgnored)
                    return new(Source, target, "moved", code);
                return new(Source, target, "partial", code ?? batchCode);
            }
            var error = code ?? batchCode ?? Failed;
            return new(Source, null, IsCancellation(error) ? "cancelled" : "failed", error);
        }
    }

    [ComVisible(true), ClassInterface(ClassInterfaceType.None)]
    private sealed class ProgressSink(Dictionary<string, MoveEntry> entries, nint owner, CancellationToken cancellationToken,
        Action<DesktopMoveProgress>? report) : IProgressSink
    {
        private long lastPublish;
        private DesktopMoveProgress? last;
        private DesktopMoveProgress? pending;
        internal int? StopCode { get; private set; }
        internal int FinishCode { get; private set; }

        internal int CheckContinue()
        {
            if (StopCode is not null) return StopCode.Value;
            if (cancellationToken.IsCancellationRequested) return (StopCode = Cancelled).Value;
            if (owner != IntPtr.Zero && !IsWindow(owner)) return (StopCode = InvalidWindow).Value;
            return 0;
        }

        public int StartOperations() => CheckContinue();
        public int FinishOperations(int hr) { FinishCode = hr; return 0; }

        public int PreMoveItem(uint flags, IShellItem? item, IShellItem? folder, string? name)
        {
            var hr = CheckContinue();
            if (hr < 0) return hr;
            if (ReadPath(item) is {} path && entries.TryGetValue(path, out var entry))
            {
                if (Path.Exists(entry.ExpectedDestination))
                {
                    entry.TargetExisted = true;
                    if (owner == IntPtr.Zero)
                    {
                        entry.Set("skipped", AlreadyExists);
                        return (StopCode = AlreadyExists).Value;
                    }
                }
                entry.Started = true;
            }
            return 0;
        }

        public int PostMoveItem(uint flags, IShellItem? item, IShellItem? folder, string? name, int hr, IShellItem? created)
        {
            if (ReadPath(item) is not {} path) return 0;
            if (entries.TryGetValue(path, out var entry))
            {
                entry.Started = true;
                entry.MoveCode = hr;
                entry.ActualDestination = ReadPath(created);
                if (entry.ActualDestination is null && hr == 0 && name is { Length: > 0 } && ReadPath(folder) is {} parent)
                    entry.ActualDestination = Path.Combine(parent, name);
                // Fast native renames can commit before Shell reports any positive work units.
                if (hr >= 0 && hr != UserIgnored && report is not null && last is null)
                {
                    pending ??= new(0, 0);
                    Flush();
                }
            }
            else RecordChild(path, hr, created);
            return 0;
        }

        private void RecordChild(string path, int hr, IShellItem? created)
        {
            for (var parent = Path.GetDirectoryName(path); parent is not null; parent = Path.GetDirectoryName(parent))
            {
                if (!entries.TryGetValue(parent, out var entry)) continue;
                entry.Started = true;
                if (hr == 0 || (hr > 0 && hr != UserIgnored && created is not null)) entry.ChildMoved = true;
                else if (hr < 0 || hr == UserIgnored) entry.ChildCode ??= hr;
                break;
            }
        }

        public int UpdateProgress(uint total, uint completed)
        {
            if (report is not null)
            {
                var latest = new DesktopMoveProgress(completed, total);
                pending = latest == last ? null : latest;
                if (last is null ? completed != 0 : Stopwatch.GetElapsedTime(lastPublish).TotalMilliseconds >= 100) Flush();
            }
            return CheckContinue();
        }

        internal void Flush()
        {
            if (pending is not {} next) return;
            last = next;
            pending = null;
            lastPublish = Stopwatch.GetTimestamp();
            try { report?.Invoke(next); }
            catch { /* Progress observers are not part of the file operation. */ }
        }

        public int PreRenameItem(uint flags, IShellItem? item, string? name) => CheckContinue();
        public int PostRenameItem(uint flags, IShellItem? item, string? name, int hr, IShellItem? created) => 0;
        public int PreCopyItem(uint flags, IShellItem? item, IShellItem? folder, string? name) => CheckContinue();
        public int PostCopyItem(uint flags, IShellItem? item, IShellItem? folder, string? name, int hr, IShellItem? created)
        {
            if (ReadPath(item) is { } path) RecordChild(path, hr, created);
            return 0;
        }
        public int PreDeleteItem(uint flags, IShellItem? item) => CheckContinue();
        public int PostDeleteItem(uint flags, IShellItem? item, int hr, IShellItem? created) => 0;
        public int PreNewItem(uint flags, IShellItem? folder, string? name) => CheckContinue();
        public int PostNewItem(uint flags, IShellItem? folder, string? name, string? template, uint attributes, int hr, IShellItem? created) => 0;
        public int ResetTimer() => 0;
        public int PauseTimer() => 0;
        public int ResumeTimer() => 0;
    }
}
