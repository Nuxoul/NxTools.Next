using System.Runtime.InteropServices;
using System.Text.Json;
using NxTools.PlatformHost.Protocol;
using static NxTools.PlatformHost.Windows.DesktopManagement.DesktopMoveNative;

namespace NxTools.PlatformHost.Windows.DesktopManagement;

internal sealed record DesktopRenameItemReply(
    ushort Version,
    Guid OperationId,
    string Outcome,
    string? NewPath,
    int? NativeErrorCode);

internal sealed record DesktopDeleteItemsReply(
    ushort Version,
    Guid OperationId,
    string Outcome,
    uint DeletedCount,
    uint FailedCount,
    int? NativeErrorCode);

internal static class DesktopItemActionService
{
    private const uint FofAllowUndo = 0x0040;
    private const uint FofXRecycleOnDelete = 0x00080000;
    private const int AccessDeniedHr = unchecked((int)0x80070005);
    private const int SharingViolationHr = unchecked((int)0x80070020);
    private const int LockViolationHr = unchecked((int)0x80070021);
    private const int FileNotFoundHr = unchecked((int)0x80070002);
    private const int PathNotFoundHr = unchecked((int)0x80070003);

    private static readonly HashSet<string> ReservedDeviceNames = new(StringComparer.OrdinalIgnoreCase)
    {
        "CON", "PRN", "AUX", "NUL",
        "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
        "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    };

    internal static bool IsValidItemName(string? name)
    {
        if (string.IsNullOrEmpty(name)) return false;
        var trimmed = name.Trim();
        if (trimmed.Length == 0 || trimmed.Length != name.Length || trimmed.Length > 255) return false;
        if (trimmed is "." or ".." || trimmed.EndsWith('.')) return false;
        foreach (var ch in trimmed)
        {
            if (char.IsControl(ch) || ch is '\\' or '/' or ':' or '*' or '?' or '"' or '<' or '>' or '|')
                return false;
        }
        var dot = trimmed.IndexOf('.');
        var stem = dot >= 0 ? trimmed[..dot] : trimmed;
        return !ReservedDeviceNames.Contains(stem);
    }

    internal static WindowsCommandResult RenameItem(DesktopManagementCommand.RenameItem command) =>
        RunSta(() =>
        {
            if (!IsValidItemName(command.NewName))
                return BuildRenameResult(command, "invalid_name", null, InvalidArgument);
            var sourcePath = NormalizeFullPath(command.Path);
            if (!EntryExists(sourcePath))
                return BuildRenameResult(command, "not_found", null, FileNotFoundHr);
            var parent = Path.GetDirectoryName(sourcePath);
            if (string.IsNullOrEmpty(parent))
                return BuildRenameResult(command, "invalid_name", null, InvalidArgument);
            var currentName = Path.GetFileName(sourcePath);
            var destinationPath = Path.Combine(parent, command.NewName);
            if (string.Equals(currentName, command.NewName, StringComparison.Ordinal))
                return BuildRenameResult(command, "completed", sourcePath, null);
            var caseOnly = string.Equals(currentName, command.NewName, StringComparison.OrdinalIgnoreCase);
            if (!caseOnly && EntryExists(destinationPath))
                return BuildRenameResult(command, "already_exists", null, AlreadyExists);

            IFileOperation? operation = null;
            IShellItem? item = null;
            try
            {
                operation = CreateOperation();
                uint flags = NoConnectedElements | NoUi | NoCopyHooks | FofAllowUndo;
                Check(operation.SetOperationFlags(flags));
                item = CreateItem(sourcePath);
                Check(operation.RenameItem(item, command.NewName, null));
                var hr = operation.PerformOperations();
                _ = operation.GetAnyOperationsAborted(out var aborted);
                if (hr < 0)
                    return BuildRenameResult(command, MapOutcome(hr, EntryExists(sourcePath)), null, hr);
                if (aborted)
                    return BuildRenameResult(command, "cancelled", null, Cancelled);
                if (!EntryExists(destinationPath))
                    return BuildRenameResult(command, "failed", null, Failed);
                return BuildRenameResult(command, "completed", destinationPath, null);
            }
            catch (COMException error)
            {
                return BuildRenameResult(command, MapOutcome(error.HResult, EntryExists(sourcePath)), null, error.HResult);
            }
            catch (UnauthorizedAccessException error)
            {
                var hr = error.HResult != 0 ? error.HResult : AccessDeniedHr;
                return BuildRenameResult(command, "access_denied", null, hr);
            }
            catch (IOException error)
            {
                var hr = error.HResult != 0 ? error.HResult : Failed;
                return BuildRenameResult(command, MapOutcome(hr, EntryExists(sourcePath)), null, hr);
            }
            finally
            {
                if (item is not null) Marshal.ReleaseComObject(item);
                if (operation is not null) Marshal.ReleaseComObject(operation);
            }
        });

    internal static WindowsCommandResult DeleteItems(DesktopManagementCommand.DeleteItems command) =>
        RunSta(() =>
        {
            var targets = new List<string>(command.Paths.Length);
            var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            uint missingCount = 0;
            foreach (var raw in command.Paths)
            {
                var normalized = NormalizeFullPath(raw);
                if (!seen.Add(normalized)) continue;
                if (EntryExists(normalized))
                    targets.Add(normalized);
                else
                    missingCount++;
            }

            if (targets.Count == 0)
                return BuildDeleteResult(command, "not_found", 0, missingCount, FileNotFoundHr);

            IFileOperation? operation = null;
            var shellItems = new List<IShellItem>(targets.Count);
            int? firstError = null;
            var aborted = false;
            try
            {
                operation = CreateOperation();
                uint flags = NoConnectedElements | NoUi | NoCopyHooks;
                if (command.Recycle) flags |= FofAllowUndo | FofXRecycleOnDelete;
                Check(operation.SetOperationFlags(flags));
                foreach (var path in targets)
                {
                    try
                    {
                        var shellItem = CreateItem(path);
                        shellItems.Add(shellItem);
                        Check(operation.DeleteItem(shellItem, null));
                    }
                    catch (COMException error)
                    {
                        firstError ??= error.HResult;
                    }
                }

                if (shellItems.Count > 0)
                {
                    var hr = operation.PerformOperations();
                    if (hr < 0) firstError ??= hr;
                    _ = operation.GetAnyOperationsAborted(out aborted);
                }
            }
            catch (COMException error)
            {
                firstError ??= error.HResult;
            }
            catch (UnauthorizedAccessException error)
            {
                firstError ??= error.HResult != 0 ? error.HResult : AccessDeniedHr;
            }
            catch (IOException error)
            {
                firstError ??= error.HResult != 0 ? error.HResult : Failed;
            }
            finally
            {
                foreach (var shellItem in shellItems) Marshal.ReleaseComObject(shellItem);
                if (operation is not null) Marshal.ReleaseComObject(operation);
            }

            uint deletedCount = 0;
            uint remainingCount = 0;
            foreach (var path in targets)
            {
                if (!EntryExists(path))
                    deletedCount++;
                else
                    remainingCount++;
            }

            var failedCount = remainingCount + missingCount;
            if (deletedCount > 0 && failedCount == 0)
                return BuildDeleteResult(command, "completed", deletedCount, 0, null);
            if (deletedCount > 0 && failedCount > 0)
                return BuildDeleteResult(command, "partial", deletedCount, failedCount, firstError);
            if (aborted)
                return BuildDeleteResult(command, "cancelled", 0, failedCount, firstError ?? Cancelled);
            var outcome = firstError is { } hrCode ? MapOutcome(hrCode, true) : "failed";
            return BuildDeleteResult(command, outcome, 0, failedCount, firstError ?? Failed);
        });

    private static WindowsCommandResult BuildRenameResult(
        DesktopManagementCommand.RenameItem command,
        string outcome,
        string? newPath,
        int? nativeErrorCode)
    {
        var reply = new DesktopRenameItemReply(
            command.Version, command.OperationId, outcome, newPath, nativeErrorCode);
        return new WindowsCommandResult(true,
            Data: JsonSerializer.Serialize(reply, JsonDefaults.Options),
            NativeErrorCode: nativeErrorCode);
    }

    private static WindowsCommandResult BuildDeleteResult(
        DesktopManagementCommand.DeleteItems command,
        string outcome,
        uint deletedCount,
        uint failedCount,
        int? nativeErrorCode)
    {
        var reply = new DesktopDeleteItemsReply(
            command.Version, command.OperationId, outcome, deletedCount, failedCount, nativeErrorCode);
        return new WindowsCommandResult(true,
            Data: JsonSerializer.Serialize(reply, JsonDefaults.Options),
            NativeErrorCode: nativeErrorCode);
    }

    private static string MapOutcome(int hr, bool sourceStillExists)
    {
        if (IsCancellation(hr)) return "cancelled";
        if (hr == AlreadyExists) return "already_exists";
        if (hr == AccessDeniedHr) return "access_denied";
        if (hr is SharingViolationHr or LockViolationHr) return "locked";
        if (hr is FileNotFoundHr or PathNotFoundHr || !sourceStillExists) return "not_found";
        return "failed";
    }

    private static bool EntryExists(string path) => File.Exists(path) || Directory.Exists(path);

    private static string NormalizeFullPath(string path)
    {
        var stripped = DesktopMoveService.StripVerbatimPrefix(path);
        try { return Path.TrimEndingDirectorySeparator(Path.GetFullPath(stripped)); }
        catch { return stripped; }
    }

    private static WindowsCommandResult RunSta(Func<WindowsCommandResult> work)
    {
        if (Thread.CurrentThread.GetApartmentState() == ApartmentState.STA)
            return work();
        WindowsCommandResult? result = null;
        Exception? failure = null;
        var thread = new Thread(() =>
        {
            try { result = work(); }
            catch (Exception error) { failure = error; }
        })
        {
            IsBackground = true,
            Name = "NxTools.DesktopItemAction",
        };
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        thread.Join();
        if (failure is not null)
            return new WindowsCommandResult(false, "desktop_management_item_action_failed", NativeErrorCode: failure.HResult);
        return result ?? new WindowsCommandResult(false, "desktop_management_item_action_failed");
    }
}
