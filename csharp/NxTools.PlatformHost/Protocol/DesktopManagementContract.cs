using System.Text.Json;
using NxTools.PlatformHost.Windows;
using NxTools.PlatformHost.Windows.DesktopManagement;

namespace NxTools.PlatformHost.Protocol;

internal readonly record struct DesktopMoveIdentity(ushort Version, Guid OperationId, Guid SessionId, ulong Generation);

internal abstract record DesktopManagementCommand
{
    internal sealed record Move(DesktopMoveIdentity Identity, long SourceWindowHandle, uint SourceProcessId,
        string[] Paths, string DestinationDirectory) : DesktopManagementCommand;
    internal sealed record Cancel(DesktopMoveIdentity Identity) : DesktopManagementCommand;
    internal sealed record QueryEnvironment : DesktopManagementCommand;
    internal sealed record ApplyClientBounds(DesktopMoveIdentity Identity, long SourceWindowHandle,
        uint SourceProcessId, DesktopRect Bounds, bool Topmost = false) : DesktopManagementCommand;
    internal sealed record InspectShortcuts(string[] Paths) : DesktopManagementCommand;
    internal sealed record SyncDuplicateShortcut(ushort Version, Guid OperationId, string DesktopPath,
        string BasketPath, bool UpdateBasketCopy) : DesktopManagementCommand;
    internal sealed record RenameItem(ushort Version, Guid OperationId, long SourceWindowHandle,
        uint SourceProcessId, string Path, string NewName) : DesktopManagementCommand;
    internal sealed record DeleteItems(ushort Version, Guid OperationId, long SourceWindowHandle,
        uint SourceProcessId, string[] Paths, bool Recycle) : DesktopManagementCommand;
}

internal sealed record DesktopMoveReply(ushort Version, Guid OperationId, Guid SessionId, ulong Generation,
    string Outcome, IReadOnlyList<DesktopMoveItemResult> Items, int? NativeErrorCode);

internal static class DesktopManagementContract
{
    internal const string Command = "desktop_management";
    private const ushort Version = 1;
    private const string LongestOutcome = "cancelled";
    private const int MaxWindowsPathUnits = 32767;
    private const int MaxComponentUnits = 255;
    // The default JSON encoder's longest escape is \uXXXX per UTF-16 unit;
    // serializing terminal JSON as Data escapes its backslash one more time.
    private const int MaxNestedBytesPerPathUnit = 7;
    private static readonly int DirectorySeparatorBytes = NestedPathBytes(@"\");
    private static readonly int ExtendedDriveRootBytes = NestedPathBytes(@"\\?\C:\");
    private static readonly int ExtendedUncPrefixBytes = NestedPathBytes(@"\\?\UNC\");
    private static readonly int EmptyTerminalFrameBytes = MeasureEmptyTerminalFrame();
    private static readonly int ItemAndCommaBytes = 1 + OuterEscapedBytes(JsonSerializer.Serialize(
        new DesktopMoveItemResult("", "", LongestOutcome, int.MinValue), JsonDefaults.Options));
    private static readonly string[] IdentityFields = ["version", "operation_id", "session_id", "generation"];
    private static readonly string[] MoveFields = [.. IdentityFields, "source_window_handle", "source_process_id", "paths", "destination_directory"];

    internal static DesktopManagementCommand? Parse(ProtocolEnvelope envelope)
    {
        if (envelope.Type != "platform_command" || !HasFields(envelope.Payload, "command", "data") ||
            envelope.Payload.GetProperty("command") is not { ValueKind: JsonValueKind.String } command ||
            !command.ValueEquals(Command)) return null;
        var body = envelope.Payload.GetProperty("data");
        if (body.ValueKind != JsonValueKind.Object || !body.TryGetProperty("action", out var action) ||
            action.ValueKind != JsonValueKind.String) return null;
        if (action.ValueEquals("query_environment"))
            return HasFields(body, "action") ? new DesktopManagementCommand.QueryEnvironment() : null;
        if (!HasFields(body, "action", "data")) return null;
        var data = body.GetProperty("data");
        if (action.ValueEquals("cancel"))
            return HasFields(data, IdentityFields) && TryReadIdentity(data, out var cancelled)
                ? new DesktopManagementCommand.Cancel(cancelled) : null;
        if (action.ValueEquals("apply_client_bounds"))
        {
            if (!HasFields(data, [.. IdentityFields, "source_window_handle", "source_process_id", "bounds", "topmost"]) ||
                !TryReadIdentity(data, out var boundsIdentity) ||
                !IsNumber(data, "source_window_handle", out var source) || !source.TryGetInt64(out var sourceHwnd) || sourceHwnd == 0 ||
                !IsNumber(data, "source_process_id", out var owner) || !owner.TryGetUInt32(out var ownerPid) || ownerPid == 0 ||
                !TryReadRect(data.GetProperty("bounds"), out var bounds) ||
                data.GetProperty("topmost") is not { ValueKind: JsonValueKind.True or JsonValueKind.False } topmostFlag) return null;
            return new DesktopManagementCommand.ApplyClientBounds(boundsIdentity, sourceHwnd, ownerPid, bounds, topmostFlag.GetBoolean());
        }
        if (action.ValueEquals("inspect_shortcuts"))
        {
            if (!HasFields(data, "paths")) return null;
            var inspectPaths = data.GetProperty("paths");
            if (inspectPaths.ValueKind != JsonValueKind.Array) return null;
            var count = inspectPaths.GetArrayLength();
            if (count is <= 0 or > 512) return null;
            var resolved = new string[count];
            var i = 0;
            foreach (var item in inspectPaths.EnumerateArray())
            {
                if (ReadPath(item) is not { } itemPath) return null;
                resolved[i++] = itemPath;
            }
            return new DesktopManagementCommand.InspectShortcuts(resolved);
        }
        if (action.ValueEquals("sync_duplicate_shortcut"))
        {
            if (!HasFields(data, "version", "operation_id", "desktop_path", "basket_path", "update_basket_copy") ||
                !IsNumber(data, "version", out var ver) || !ver.TryGetUInt16(out var version) || version != Version ||
                !TryReadGuid(data, "operation_id", out var opId) ||
                ReadPath(data.GetProperty("desktop_path")) is not { } desktopPath ||
                ReadPath(data.GetProperty("basket_path")) is not { } basketPath ||
                data.GetProperty("update_basket_copy") is not { ValueKind: JsonValueKind.True or JsonValueKind.False } updateFlag)
                return null;
            return new DesktopManagementCommand.SyncDuplicateShortcut(
                version, opId, desktopPath, basketPath, updateFlag.GetBoolean());
        }
        if (action.ValueEquals("rename_item"))
        {
            if (!HasFields(data, "version", "operation_id", "source_window_handle", "source_process_id", "path", "new_name") ||
                !IsNumber(data, "version", out var ver) || !ver.TryGetUInt16(out var version) || version != Version ||
                !TryReadGuid(data, "operation_id", out var opId) ||
                !IsNumber(data, "source_window_handle", out var renameWindow) || !renameWindow.TryGetInt64(out var renameHwnd) || renameHwnd == 0 ||
                !IsNumber(data, "source_process_id", out var renameProcess) || !renameProcess.TryGetUInt32(out var renamePid) || renamePid == 0 ||
                ReadPath(data.GetProperty("path")) is not { } itemPath ||
                data.GetProperty("new_name") is not { ValueKind: JsonValueKind.String } rawName ||
                rawName.GetString() is not { } newName ||
                !DesktopItemActionService.IsValidItemName(newName))
                return null;
            return new DesktopManagementCommand.RenameItem(
                version, opId, renameHwnd, renamePid, itemPath, newName);
        }
        if (action.ValueEquals("delete_items"))
        {
            if (!HasFields(data, "version", "operation_id", "source_window_handle", "source_process_id", "paths", "recycle") ||
                !IsNumber(data, "version", out var ver) || !ver.TryGetUInt16(out var version) || version != Version ||
                !TryReadGuid(data, "operation_id", out var opId) ||
                !IsNumber(data, "source_window_handle", out var deleteWindow) || !deleteWindow.TryGetInt64(out var deleteHwnd) || deleteHwnd == 0 ||
                !IsNumber(data, "source_process_id", out var deleteProcess) || !deleteProcess.TryGetUInt32(out var deletePid) || deletePid == 0 ||
                data.GetProperty("recycle") is not { ValueKind: JsonValueKind.True or JsonValueKind.False } recycleFlag)
                return null;
            var deletePaths = data.GetProperty("paths");
            if (deletePaths.ValueKind != JsonValueKind.Array) return null;
            var deleteCount = deletePaths.GetArrayLength();
            if (deleteCount is <= 0 or > 512) return null;
            var resolvedDelete = new string[deleteCount];
            var di = 0;
            foreach (var item in deletePaths.EnumerateArray())
            {
                if (ReadPath(item) is not { } deletePath) return null;
                resolvedDelete[di++] = deletePath;
            }
            return new DesktopManagementCommand.DeleteItems(
                version, opId, deleteHwnd, deletePid, resolvedDelete, recycleFlag.GetBoolean());
        }
        if (!action.ValueEquals("move") || !HasFields(data, MoveFields) || !TryReadIdentity(data, out var identity) ||
            !IsNumber(data, "source_window_handle", out var window) || !window.TryGetInt64(out var hwnd) || hwnd == 0 ||
            !IsNumber(data, "source_process_id", out var process) || !process.TryGetUInt32(out var pid) || pid == 0)
            return null;
        var sources = data.GetProperty("paths");
        if (sources.ValueKind != JsonValueKind.Array || sources.GetArrayLength() == 0 ||
            ReadPath(data.GetProperty("destination_directory")) is not { } destination) return null;
        var paths = new string[sources.GetArrayLength()];
        var index = 0;
        foreach (var source in sources.EnumerateArray())
        {
            if (ReadPath(source) is not { } path) return null;
            paths[index++] = path;
        }
        return new DesktopManagementCommand.Move(identity, hwnd, pid, paths, destination);
    }

    internal static ProtocolEnvelope Progress(DesktopMoveIdentity identity, DesktopMoveProgress value) =>
        ProtocolEnvelope.Create("platform_event", new
        {
            Event = "desktop_management_progress",
            Data = new { identity.Version, identity.OperationId, identity.SessionId, identity.Generation, value.Completed, value.Total }
        }, identity.OperationId);

    internal static bool TerminalFits(DesktopManagementCommand.Move move)
    {
        var fixedItemBytes = ItemAndCommaBytes + DestinationBytes(move.DestinationDirectory);
        // The empty terminal already includes the brackets. Count one comma per item and
        // remove one for the first entry. Reject without constructing a synthetic batch.
        var remaining = ProtocolConstants.MaxFrameBytes - EmptyTerminalFrameBytes + 1;
        if (move.Paths.Length > remaining / fixedItemBytes) return false;
        foreach (var source in move.Paths)
        {
            remaining -= fixedItemBytes + NestedPathBytes(source);
            if (remaining < 0) return false;
        }
        return true;
    }

    private static int DestinationBytes(string directory)
    {
        const int fullPathBytes = MaxWindowsPathUnits * MaxNestedBytesPerPathUnit;
        var path = directory.AsSpan();
        var extended = path.StartsWith(@"\\?\", StringComparison.Ordinal);
        var unc = extended ? path.StartsWith(@"\\?\UNC\", StringComparison.OrdinalIgnoreCase)
            : path.StartsWith(@"\\", StringComparison.Ordinal) && !path.StartsWith(@"\\.\", StringComparison.Ordinal);
        int bytes;
        if (unc)
        {
            path = path[(extended ? 8 : 2)..];
            var server = TakeComponent(ref path);
            var share = TakeComponent(ref path);
            if (server.IsEmpty || share.IsEmpty || server.SequenceEqual(".") || server.SequenceEqual("?")) return fullPathBytes;
            bytes = ExtendedUncPrefixBytes + (server.Length + share.Length) * MaxNestedBytesPerPathUnit + 2 * DirectorySeparatorBytes;
        }
        else
        {
            if (extended) path = path[4..];
            if (path.Length < 3 || !char.IsAsciiLetter(path[0]) || path[1] != ':' || path[2] is not ('\\' or '/'))
                return fullPathBytes; // Other device/volume spellings need the whole Windows path budget.
            bytes = ExtendedDriveRootBytes;
            path = path[3..];
        }

        // IFileOperation moves each selected root into the destination folder; a replacement
        // name is one filesystem component. SIGDN_FILESYSPATH can spell the parent with long
        // names even when a request uses DOS aliases. Reserve that expansion per component,
        // without asking the volume or filesystem from the serial reader.
        bytes += MaxComponentUnits * MaxNestedBytesPerPathUnit;
        while (!path.IsEmpty)
        {
            var component = TakeComponent(ref path);
            if (component.IsEmpty) continue;
            var shortForm = component.TrimEnd(" .");
            var dot = shortForm.IndexOf('.');
            var mayBeShortName = !shortForm.Contains(' ') && (dot < 0 ? shortForm.Length <= 8
                : dot <= 8 && shortForm.Length - dot <= 4);
            bytes += (mayBeShortName ? MaxComponentUnits : component.Length) * MaxNestedBytesPerPathUnit + DirectorySeparatorBytes;
            if (bytes >= fullPathBytes) return fullPathBytes;
        }
        return Math.Min(bytes, fullPathBytes);
    }

    private static ReadOnlySpan<char> TakeComponent(ref ReadOnlySpan<char> path)
    {
        var end = path.IndexOfAny('\\', '/');
        var component = end < 0 ? path : path[..end];
        path = end < 0 ? [] : path[(end + 1)..];
        return component;
    }

    private static int MeasureEmptyTerminalFrame()
    {
        var request = ProtocolEnvelope.Create("platform_command", new { });
        var reply = new DesktopMoveReply(Version, Guid.Empty, Guid.Empty, ulong.MaxValue, LongestOutcome, [], int.MinValue);
        var terminal = new WindowsCommandResult(true, Data: JsonSerializer.Serialize(reply, JsonDefaults.Options),
            NativeErrorCode: int.MinValue);
        var envelope = PlatformPipeClient.CreateCommandResultEnvelope(request, terminal);
        return JsonSerializer.SerializeToUtf8Bytes(envelope, JsonDefaults.Options).Length;
    }

    private static int NestedPathBytes(string path)
    {
        var json = JsonSerializer.Serialize(path, JsonDefaults.Options);
        return OuterEscapedBytes(json.AsSpan(1, json.Length - 2));
    }

    private static int OuterEscapedBytes(ReadOnlySpan<char> json) =>
        JsonEncodedText.Encode(json, JsonDefaults.Options.Encoder).EncodedUtf8Bytes.Length;

    internal static bool IsDesktopPath(string? path) => path is { Length: >= 2 and <= MaxWindowsPathUnits } && !path.Contains('\0') &&
        (path.StartsWith(@"\\", StringComparison.Ordinal) ||
            path.Length >= 3 && char.IsAsciiLetter(path[0]) && path[1] == ':' && path[2] is '\\' or '/');

    private static string? ReadPath(JsonElement value) => value.ValueKind == JsonValueKind.String &&
        value.GetString() is { } path && IsDesktopPath(path) ? path : null;

    private static bool TryReadRect(JsonElement data, out DesktopRect bounds)
    {
        bounds = default;
        if (!HasFields(data, "left", "top", "right", "bottom") ||
            !IsNumber(data, "left", out var left) || !left.TryGetInt32(out var x) ||
            !IsNumber(data, "top", out var top) || !top.TryGetInt32(out var y) ||
            !IsNumber(data, "right", out var right) || !right.TryGetInt32(out var r) ||
            !IsNumber(data, "bottom", out var bottom) || !bottom.TryGetInt32(out var b)) return false;
        bounds = new(x, y, r, b);
        return bounds.IsValid;
    }

    private static bool TryReadIdentity(JsonElement data, out DesktopMoveIdentity identity)
    {
        identity = default;
        if (!IsNumber(data, "version", out var schema) || !schema.TryGetUInt16(out var version) || version != Version ||
            !TryReadGuid(data, "operation_id", out var operation) || !TryReadGuid(data, "session_id", out var session) ||
            !IsNumber(data, "generation", out var counter) || !counter.TryGetUInt64(out var generation) || generation == 0)
            return false;
        identity = new(version, operation, session, generation);
        return true;
    }

    private static bool IsNumber(JsonElement data, string name, out JsonElement number)
    {
        number = data.GetProperty(name);
        return number.ValueKind == JsonValueKind.Number;
    }

    private static bool TryReadGuid(JsonElement data, string name, out Guid id)
    {
        id = default;
        var value = data.GetProperty(name);
        return value.ValueKind == JsonValueKind.String && value.TryGetGuid(out id) && id != Guid.Empty;
    }

    private static bool HasFields(JsonElement data, params string[] fields)
    {
        if (data.ValueKind != JsonValueKind.Object) return false;
        var seen = 0;
        foreach (var field in data.EnumerateObject())
        {
            var index = Array.IndexOf(fields, field.Name);
            if (index < 0 || (seen & (1 << index)) != 0) return false;
            seen |= 1 << index;
        }
        return seen == (1 << fields.Length) - 1;
    }
}
