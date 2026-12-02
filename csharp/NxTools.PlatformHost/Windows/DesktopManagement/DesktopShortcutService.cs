using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
using System.Text;
using System.Text.Json;
using NxTools.PlatformHost.Protocol;
using static NxTools.PlatformHost.Windows.DesktopManagement.DesktopMoveNative;

namespace NxTools.PlatformHost.Windows.DesktopManagement;

internal sealed record DesktopShortcutMetadata(
    string Path,
    string? TargetPath,
    string? Arguments,
    string? AppUserModelId,
    string? Url,
    bool? TargetExists);

internal sealed record DesktopInspectShortcutsReply(IReadOnlyList<DesktopShortcutMetadata> Items);

internal sealed record DesktopSyncDuplicateShortcutReply(
    ushort Version,
    Guid OperationId,
    string Outcome,
    bool BasketUpdated,
    int? NativeErrorCode);

internal static class DesktopShortcutService
{
    private const uint FofAllowUndo = 0x0040;
    private const uint FofXRecycleOnDelete = 0x00080000;
    private const int AccessDeniedHr = unchecked((int)0x80070005);
    private const int SharingViolationHr = unchecked((int)0x80070020);
    private const int LockViolationHr = unchecked((int)0x80070021);
    private const int FileNotFoundHr = unchecked((int)0x80070002);
    private const int PathNotFoundHr = unchecked((int)0x80070003);
    private static readonly PropertyKey PkeyAppUserModelId = new(
        new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"), 5);

    internal static WindowsCommandResult Inspect(IReadOnlyList<string> paths) =>
        RunSta(() =>
        {
            var items = new List<DesktopShortcutMetadata>(paths.Count);
            foreach (var raw in paths)
            {
                if (!DesktopManagementContract.IsDesktopPath(raw)) continue;
                var normalized = DesktopMoveService.StripVerbatimPrefix(raw);
                if (!DesktopShortcutWatcher.IsShortcutFileName(normalized) || !File.Exists(normalized))
                    continue;
                items.Add(InspectOne(raw, normalized));
            }
            var reply = new DesktopInspectShortcutsReply(items);
            return new WindowsCommandResult(true, Data: JsonSerializer.Serialize(reply, JsonDefaults.Options));
        });

    internal static WindowsCommandResult SyncDuplicate(
        DesktopManagementCommand.SyncDuplicateShortcut command,
        bool recycle = true) =>
        RunSta(() =>
        {
            var desktopPath = NormalizeFullPath(command.DesktopPath);
            var basketPath = NormalizeFullPath(command.BasketPath);
            if (!DesktopShortcutWatcher.IsShortcutFileName(desktopPath)
                || !DesktopShortcutWatcher.IsShortcutFileName(basketPath)
                || string.Equals(desktopPath, basketPath, StringComparison.OrdinalIgnoreCase))
            {
                return BuildSyncResult(command, "failed", false, InvalidArgument);
            }
            if (!File.Exists(desktopPath) || !File.Exists(basketPath))
            {
                return BuildSyncResult(command, "not_found", false, FileNotFoundHr);
            }

            var basketUpdated = false;
            if (command.UpdateBasketCopy)
            {
                var (copied, copyHr) = TryUpdateBasketCopy(desktopPath, basketPath);
                if (!copied)
                {
                    var outcome = IsLockError(copyHr) ? "locked"
                        : copyHr == AccessDeniedHr ? "access_denied"
                        : !File.Exists(desktopPath) || !File.Exists(basketPath) ? "not_found"
                        : "failed";
                    return BuildSyncResult(command, outcome, false, copyHr);
                }
                basketUpdated = true;
            }

            var (deleted, deleteHr) = TryDeleteFile(desktopPath, recycle);
            if (deleted && !File.Exists(desktopPath))
            {
                return BuildSyncResult(command, "synced", basketUpdated, null);
            }

            if (!File.Exists(desktopPath))
            {
                return BuildSyncResult(command, "synced", basketUpdated, null);
            }

            var deleteOutcome = deleteHr == AccessDeniedHr ? "access_denied"
                : IsLockError(deleteHr) ? "locked"
                : deleteHr is FileNotFoundHr or PathNotFoundHr ? "not_found"
                : "failed";
            return BuildSyncResult(command, deleteOutcome, basketUpdated, deleteHr);
        });

    private static WindowsCommandResult BuildSyncResult(
        DesktopManagementCommand.SyncDuplicateShortcut command,
        string outcome,
        bool basketUpdated,
        int? nativeErrorCode)
    {
        var reply = new DesktopSyncDuplicateShortcutReply(
            command.Version, command.OperationId, outcome, basketUpdated, nativeErrorCode);
        return new WindowsCommandResult(true,
            Data: JsonSerializer.Serialize(reply, JsonDefaults.Options),
            NativeErrorCode: nativeErrorCode);
    }

    private static (bool Success, int ErrorCode) TryUpdateBasketCopy(string desktopPath, string basketPath)
    {
        var tempPath = basketPath + $".{Guid.NewGuid():N}.nxtools-sync.tmp";
        try
        {
            for (var attempt = 0; attempt < 3; attempt++)
            {
                try
                {
                    File.Copy(desktopPath, tempPath, overwrite: true);
                    File.Move(tempPath, basketPath, overwrite: true);
                    return (true, 0);
                }
                catch (IOException error) when (attempt < 2 && IsLockError(error.HResult))
                {
                    Thread.Sleep(150);
                }
                catch (Exception error)
                {
                    return (false, error.HResult != 0 ? error.HResult : Failed);
                }
            }
            return (false, SharingViolationHr);
        }
        finally
        {
            try { if (File.Exists(tempPath)) File.Delete(tempPath); }
            catch { /* Best-effort temp cleanup. */ }
        }
    }

    private static (bool Success, int ErrorCode) TryDeleteFile(string desktopPath, bool recycle)
    {
        for (var attempt = 0; attempt < 3; attempt++)
        {
            var (ok, hr) = TryDeleteFileOnce(desktopPath, recycle);
            if (ok) return (true, 0);
            if (attempt < 2 && IsLockError(hr))
            {
                Thread.Sleep(150);
                continue;
            }
            return (false, hr);
        }
        return (false, SharingViolationHr);
    }

    private static (bool Success, int ErrorCode) TryDeleteFileOnce(string desktopPath, bool recycle)
    {
        IFileOperation? operation = null;
        IShellItem? item = null;
        try
        {
            operation = CreateOperation();
            var flags = NoConnectedElements | NoUi | NoCopyHooks;
            if (recycle) flags |= FofAllowUndo | FofXRecycleOnDelete;
            Check(operation.SetOperationFlags(flags));
            item = CreateItem(desktopPath);
            Check(operation.DeleteItem(item, null));
            var hr = operation.PerformOperations();
            if (hr < 0) return (false, hr);
            _ = operation.GetAnyOperationsAborted(out var aborted);
            if (aborted || File.Exists(desktopPath))
            {
                // Detect non-elevated Public Desktop denial explicitly.
                try
                {
                    using var probe = File.Open(desktopPath, FileMode.Open, FileAccess.Write, FileShare.ReadWrite);
                }
                catch (UnauthorizedAccessException)
                {
                    return (false, AccessDeniedHr);
                }
                catch (IOException io)
                {
                    return (false, io.HResult != 0 ? io.HResult : Failed);
                }
                return (false, hr != 0 ? hr : Failed);
            }
            return (true, 0);
        }
        catch (COMException error)
        {
            return (false, error.HResult);
        }
        catch (UnauthorizedAccessException error)
        {
            return (false, error.HResult != 0 ? error.HResult : AccessDeniedHr);
        }
        catch (IOException error)
        {
            return (false, error.HResult != 0 ? error.HResult : Failed);
        }
        finally
        {
            if (item is not null) Marshal.ReleaseComObject(item);
            if (operation is not null) Marshal.ReleaseComObject(operation);
        }
    }

    private static DesktopShortcutMetadata InspectOne(string originalPath, string normalizedPath)
    {
        var ext = Path.GetExtension(normalizedPath);
        if (ext.Equals(".url", StringComparison.OrdinalIgnoreCase)
            || ext.Equals(".website", StringComparison.OrdinalIgnoreCase))
        {
            var url = TryReadInternetShortcutUrl(normalizedPath);
            return new(originalPath, null, null, null, url, null);
        }

        object? shellLinkObject = null;
        try
        {
            shellLinkObject = new ShellLink();
            var shellLink = (IShellLinkW)shellLinkObject;
            ((IPersistFile)shellLinkObject).Load(normalizedPath, 0);

            var targetBuilder = new StringBuilder(1024);
            shellLink.GetPath(targetBuilder, targetBuilder.Capacity, IntPtr.Zero, 0);
            var rawTarget = Environment.ExpandEnvironmentVariables(targetBuilder.ToString()).Trim();
            string? targetPath = null;
            bool? targetExists = null;
            if (!string.IsNullOrWhiteSpace(rawTarget))
            {
                try { targetPath = Path.TrimEndingDirectorySeparator(Path.GetFullPath(rawTarget)); }
                catch { targetPath = rawTarget; }
                targetExists = File.Exists(targetPath) || Directory.Exists(targetPath);
            }

            var argsBuilder = new StringBuilder(2048);
            shellLink.GetArguments(argsBuilder, argsBuilder.Capacity);
            var rawArgs = argsBuilder.ToString().Trim();
            var arguments = string.IsNullOrEmpty(rawArgs) ? null : rawArgs;

            string? aumid = null;
            if (shellLinkObject is IPropertyStore propertyStore)
            {
                aumid = TryReadStringProperty(propertyStore, PkeyAppUserModelId);
            }

            return new(originalPath, targetPath, arguments, aumid, null, targetExists);
        }
        catch
        {
            return new(originalPath, null, null, null, null, null);
        }
        finally
        {
            if (shellLinkObject is not null) _ = Marshal.FinalReleaseComObject(shellLinkObject);
        }
    }

    private static string? TryReadInternetShortcutUrl(string filePath)
    {
        try
        {
            var inSection = false;
            foreach (var rawLine in File.ReadLines(filePath))
            {
                var line = rawLine.Trim();
                if (line.Length == 0 || line.StartsWith(';')) continue;
                if (line.StartsWith('[') && line.EndsWith(']'))
                {
                    inSection = line.Equals("[InternetShortcut]", StringComparison.OrdinalIgnoreCase);
                    continue;
                }
                if (inSection && line.StartsWith("URL=", StringComparison.OrdinalIgnoreCase))
                {
                    var value = line[4..].Trim();
                    return string.IsNullOrEmpty(value) ? null : value;
                }
            }
        }
        catch { /* Unreadable .url returns null metadata. */ }
        return null;
    }

    private static string? TryReadStringProperty(IPropertyStore store, PropertyKey key)
    {
        PropVariant value = default;
        try
        {
            if (store.GetValue(ref key, out value) < 0) return null;
            if (value.Vt == 31 && value.PointerValue != IntPtr.Zero) // VT_LPWSTR
            {
                var text = Marshal.PtrToStringUni(value.PointerValue)?.Trim();
                return string.IsNullOrEmpty(text) ? null : text;
            }
            return null;
        }
        catch
        {
            return null;
        }
        finally
        {
            _ = PropVariantClear(ref value);
        }
    }

    private static string NormalizeFullPath(string path) =>
        Path.TrimEndingDirectorySeparator(Path.GetFullPath(DesktopMoveService.StripVerbatimPrefix(path)));

    private static bool IsLockError(int hr) => hr is SharingViolationHr or LockViolationHr;

    private static WindowsCommandResult RunSta(Func<WindowsCommandResult> action)
    {
        if (Thread.CurrentThread.GetApartmentState() == ApartmentState.STA)
            return action();
        WindowsCommandResult? result = null;
        Exception? failure = null;
        var thread = new Thread(() =>
        {
            try { result = action(); }
            catch (Exception error) { failure = error; }
        })
        {
            IsBackground = true,
            Name = "NxTools.DesktopShortcutSta",
        };
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        thread.Join();
        if (failure is not null)
            return new WindowsCommandResult(false, "desktop_management_shortcut_failed", NativeErrorCode: failure.HResult);
        return result ?? new WindowsCommandResult(false, "desktop_management_shortcut_failed");
    }

    [DllImport("ole32.dll", ExactSpelling = true)]
    private static extern int PropVariantClear(ref PropVariant pvar);

    [StructLayout(LayoutKind.Sequential, Pack = 4)]
    private struct PropertyKey(Guid fmtid, uint pid)
    {
        public Guid FmtId = fmtid;
        public uint Pid = pid;
    }

    [StructLayout(LayoutKind.Explicit)]
    private struct PropVariant
    {
        [FieldOffset(0)] public ushort Vt;
        [FieldOffset(8)] public IntPtr PointerValue;
        [FieldOffset(16)] public IntPtr Extra;
    }

    [ComImport, Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IPropertyStore
    {
        [PreserveSig] int GetCount(out uint count);
        [PreserveSig] int GetAt(uint index, out PropertyKey key);
        [PreserveSig] int GetValue(ref PropertyKey key, out PropVariant value);
        [PreserveSig] int SetValue(ref PropertyKey key, ref PropVariant value);
        [PreserveSig] int Commit();
    }

    [ComImport, Guid("00021401-0000-0000-C000-000000000046")]
    private sealed class ShellLink { }

    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("000214F9-0000-0000-C000-000000000046")]
    private interface IShellLinkW
    {
        void GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder file, int count, IntPtr findData, uint flags);
        void GetIDList(out IntPtr itemIdList);
        void SetIDList(IntPtr itemIdList);
        void GetDescription([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder description, int count);
        void SetDescription([MarshalAs(UnmanagedType.LPWStr)] string description);
        void GetWorkingDirectory([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder directory, int count);
        void SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string directory);
        void GetArguments([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder arguments, int count);
        void SetArguments([MarshalAs(UnmanagedType.LPWStr)] string arguments);
        void GetHotkey(out short hotkey);
        void SetHotkey(short hotkey);
        void GetShowCmd(out int showCommand);
        void SetShowCmd(int showCommand);
        void GetIconLocation([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder iconPath, int count, out int iconIndex);
        void SetIconLocation([MarshalAs(UnmanagedType.LPWStr)] string iconPath, int iconIndex);
        void SetRelativePath([MarshalAs(UnmanagedType.LPWStr)] string path, uint reserved);
        void Resolve(IntPtr window, uint flags);
        void SetPath([MarshalAs(UnmanagedType.LPWStr)] string file);
    }
}
