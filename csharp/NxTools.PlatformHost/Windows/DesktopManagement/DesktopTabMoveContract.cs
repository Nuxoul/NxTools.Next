using System.Text.Json;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows.DesktopManagement;

internal sealed record DesktopTabMoveCommand(ushort Version, Guid OperationId, Guid SessionId, ulong Generation,
    long SourceWindowHandle, uint SourceProcessId,
    byte ResizeEdges = 0, int? MinWidth = null, int? MinHeight = null, DesktopTabRect? MaxBounds = null)
{
    internal bool IsValid
    {
        get
        {
            var validBase = Version == 1 && OperationId != Guid.Empty && SessionId != Guid.Empty &&
                Generation != 0 && SourceWindowHandle != 0 && SourceProcessId != 0;
            if (!validBase) return false;
            if (ResizeEdges == 0)
                return MinWidth is null && MinHeight is null && MaxBounds is null;
            return (ResizeEdges & ~0x0f) == 0 &&
                (ResizeEdges & 0x03) != 0x03 &&
                (ResizeEdges & 0x0c) != 0x0c &&
                MinWidth is > 0 && MinHeight is > 0 &&
                MaxBounds is { } max && max.Right > max.Left && max.Bottom > max.Top;
        }
    }
}
internal sealed record DesktopTabRect(int Left, int Top, int Right, int Bottom);
internal sealed record DesktopTabMoveResult(string Outcome, DesktopTabRect? InitialBounds, DesktopTabRect? FinalBounds, int? NativeErrorCode);
internal sealed record DesktopTabMoveReply(ushort Version, Guid OperationId, Guid SessionId, ulong Generation,
    string Outcome, DesktopTabRect? InitialBounds, DesktopTabRect? FinalBounds, int? NativeErrorCode);

internal static class DesktopTabMoveContract
{
    internal const string Command = "move_desktop_tab";
    private static readonly string[] RequiredFields = ["version", "operation_id", "session_id", "generation", "source_window_handle", "source_process_id"];
    private static readonly string[] OptionalFields = ["resize_edges", "min_width", "min_height", "max_bounds"];
    private static readonly string[] RectFields = ["left", "top", "right", "bottom"];

    internal static DesktopTabMoveCommand? Parse(ProtocolEnvelope envelope)
    {
        if (envelope.Type != "platform_command" || !HasExactFields(envelope.Payload, ["command", "data"]) ||
            envelope.Payload.GetProperty("command") is not { ValueKind: JsonValueKind.String } command || !command.ValueEquals(Command))
            return null;
        var data = envelope.Payload.GetProperty("data");
        if (!HasAllowedFields(data, RequiredFields, OptionalFields)) return null;
        if (data.TryGetProperty("max_bounds", out var maxBounds) &&
            maxBounds.ValueKind != JsonValueKind.Null && !HasExactFields(maxBounds, RectFields))
            return null;
        try
        {
            var value = data.Deserialize<DesktopTabMoveCommand>(JsonDefaults.Options);
            return value is { IsValid: true } ? value : null;
        }
        catch (JsonException) { return null; }
    }

    private static bool HasExactFields(JsonElement value, string[] expected)
    {
        if (value.ValueKind != JsonValueKind.Object) return false;
        var seen = new HashSet<string>(StringComparer.Ordinal);
        foreach (var property in value.EnumerateObject())
            if (!expected.Contains(property.Name, StringComparer.Ordinal) || !seen.Add(property.Name)) return false;
        return seen.Count == expected.Length;
    }

    private static bool HasAllowedFields(JsonElement value, string[] required, string[] optional)
    {
        if (value.ValueKind != JsonValueKind.Object) return false;
        var seen = new HashSet<string>(StringComparer.Ordinal);
        foreach (var property in value.EnumerateObject())
        {
            var known = required.Contains(property.Name, StringComparer.Ordinal) ||
                optional.Contains(property.Name, StringComparer.Ordinal);
            if (!known || !seen.Add(property.Name)) return false;
        }
        return required.All(seen.Contains);
    }
}
