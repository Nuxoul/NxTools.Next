using System.Text.Json;
using System.Text.Json.Serialization;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows.MouseGestures;

internal static class MouseGestureContract
{
    public const string Command = "mouse_gestures";
    public const string Event = "mouse_gesture";
    public const int MaxExcludedProcesses = 256;

    public static object ParseCommand(ProtocolEnvelope envelope)
    {
        if (PlatformCommandParser.GetCommandName(envelope) != Command)
        {
            throw new InvalidDataException("Not a mouse gestures command.");
        }

        var data = envelope.Payload.GetProperty("data");
        var action = data.GetProperty("action").GetString();
        return action switch
        {
            "configure" => ParseConfigure(data),
            "execute_action" => ParseExecute(data),
            "prepare_overlay" => ParsePrepareOverlay(data),
            "hide_overlay" => ParseHideOverlay(data),
            _ => throw new InvalidDataException($"Unsupported mouse gesture action '{action}'.")
        };
    }

    private static MouseGestureConfigureRequest ParseConfigure(JsonElement data)
    {
        foreach (var property in data.EnumerateObject())
        {
            if (property.Name is not ("action" or "enabled" or "paused" or "trigger_button"
                or "track_trail" or "threshold_dip" or "segment_dip"
                or "suppress_in_fullscreen" or "excluded_processes" or "recording"))
            {
                throw new InvalidDataException($"Unknown mouse gesture configure field '{property.Name}'.");
            }
        }

        var enabled = data.GetProperty("enabled").GetBoolean();
        var paused = data.GetProperty("paused").GetBoolean();
        var triggerButton = MouseGestureTriggerButton.Right;
        if (data.TryGetProperty("trigger_button", out var triggerProp))
        {
            triggerButton = triggerProp.GetString() switch
            {
                "right" => MouseGestureTriggerButton.Right,
                "middle" => MouseGestureTriggerButton.Middle,
                "x1" => MouseGestureTriggerButton.X1,
                "x2" => MouseGestureTriggerButton.X2,
                var bad => throw new InvalidDataException($"Unsupported trigger_button '{bad}'.")
            };
        }
        var trackTrail = !data.TryGetProperty("track_trail", out var trackProp) || trackProp.GetBoolean();
        var thresholdDip = data.GetProperty("threshold_dip").GetInt32();
        var segmentDip = data.GetProperty("segment_dip").GetInt32();
        var suppressInFullscreen = data.GetProperty("suppress_in_fullscreen").GetBoolean();
        var recording = data.TryGetProperty("recording", out var rec) && rec.GetBoolean();
        if (thresholdDip is < 8 or > 64 || segmentDip is < 14 or > 120)
        {
            throw new InvalidDataException("Mouse gesture thresholds are out of bounds.");
        }

        var excluded = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        if (data.TryGetProperty("excluded_processes", out var list))
        {
            if (list.ValueKind != JsonValueKind.Array || list.GetArrayLength() > MaxExcludedProcesses)
            {
                throw new InvalidDataException("Invalid excluded_processes list.");
            }
            foreach (var item in list.EnumerateArray())
            {
                var normalized = NormalizeProcessName(item.GetString());
                if (string.IsNullOrEmpty(normalized))
                {
                    throw new InvalidDataException("Invalid excluded process entry.");
                }
                excluded.Add(normalized);
            }
        }

        return new MouseGestureConfigureRequest(
            enabled,
            paused,
            triggerButton,
            trackTrail,
            thresholdDip,
            segmentDip,
            suppressInFullscreen,
            excluded,
            recording);
    }

    private static MouseGesturePrepareOverlayRequest ParsePrepareOverlay(JsonElement data)
    {
        foreach (var property in data.EnumerateObject())
        {
            if (property.Name is not ("action" or "window_handle" or "x" or "y" or "width" or "height" or "visible" or "generation" or "session_id"))
            {
                throw new InvalidDataException($"Unknown mouse gesture prepare_overlay field '{property.Name}'.");
            }
        }

        var handle = data.GetProperty("window_handle").GetInt64();
        var x = data.GetProperty("x").GetInt32();
        var y = data.GetProperty("y").GetInt32();
        var width = data.GetProperty("width").GetInt32();
        var height = data.GetProperty("height").GetInt32();
        var visible = data.GetProperty("visible").GetBoolean();
        var generation = data.TryGetProperty("generation", out var genProp) ? genProp.GetUInt64() : 0UL;
        Guid? sessionId = null;
        if (data.TryGetProperty("session_id", out var sessionProp) && sessionProp.ValueKind != JsonValueKind.Null)
        {
            sessionId = sessionProp.GetGuid();
        }
        if (handle == 0 || width <= 0 || height <= 0)
        {
            throw new InvalidDataException("Invalid gesture overlay handle or dimensions.");
        }
        return new MouseGesturePrepareOverlayRequest(handle, x, y, width, height, visible, generation, sessionId);
    }

    private static MouseGestureHideOverlayRequest ParseHideOverlay(JsonElement data)
    {
        foreach (var property in data.EnumerateObject())
        {
            if (property.Name is not ("action" or "window_handle" or "generation"))
            {
                throw new InvalidDataException($"Unknown mouse gesture hide_overlay field '{property.Name}'.");
            }
        }
        var handle = data.GetProperty("window_handle").GetInt64();
        var generation = data.TryGetProperty("generation", out var genProp) ? genProp.GetUInt64() : 0UL;
        if (handle == 0)
        {
            throw new InvalidDataException("Invalid gesture overlay handle.");
        }
        return new MouseGestureHideOverlayRequest(handle, generation);
    }

    private static MouseGestureExecuteRequest ParseExecute(JsonElement data)
    {
        foreach (var property in data.EnumerateObject())
        {
            if (property.Name is not ("action" or "session_id" or "target_window_handle"
                or "target_focus_window_handle" or "activate_start_window" or "native_action"))
            {
                throw new InvalidDataException($"Unknown mouse gesture execute field '{property.Name}'.");
            }
        }

        var sessionId = data.GetProperty("session_id").GetGuid();
        if (sessionId == Guid.Empty)
        {
            throw new InvalidDataException("Mouse gesture execute session_id must not be empty.");
        }

        var targetWindowHandle = data.GetProperty("target_window_handle").GetInt64();
        var targetFocusHandle = data.GetProperty("target_focus_window_handle").GetInt64();
        var activateStartWindow = data.TryGetProperty("activate_start_window", out var actProp) && actProp.GetBoolean();
        var nativeAction = data.GetProperty("native_action");
        var kind = nativeAction.GetProperty("kind").GetString();

        switch (kind)
        {
            case "shortcut":
            {
                foreach (var property in nativeAction.EnumerateObject())
                {
                    if (property.Name is not ("kind" or "modifiers" or "key"))
                    {
                        throw new InvalidDataException($"Unknown shortcut field '{property.Name}'.");
                    }
                }
                var modifiers = new List<string>();
                if (nativeAction.TryGetProperty("modifiers", out var mods))
                {
                    if (mods.ValueKind != JsonValueKind.Array || mods.GetArrayLength() > 4)
                    {
                        throw new InvalidDataException("Invalid shortcut modifiers.");
                    }
                    foreach (var item in mods.EnumerateArray())
                    {
                        var mod = item.GetString();
                        if (mod is not ("Ctrl" or "Alt" or "Shift" or "Win"))
                        {
                            throw new InvalidDataException($"Unsupported shortcut modifier '{mod}'.");
                        }
                        if (!modifiers.Contains(mod, StringComparer.Ordinal))
                        {
                            modifiers.Add(mod);
                        }
                    }
                }
                var key = nativeAction.GetProperty("key").GetString()?.Trim();
                if (string.IsNullOrEmpty(key))
                {
                    throw new InvalidDataException("Shortcut key must not be empty.");
                }
                return new MouseGestureExecuteRequest(
                    sessionId,
                    targetWindowHandle,
                    targetFocusHandle,
                    activateStartWindow,
                    "shortcut",
                    modifiers,
                    key,
                    null);
            }
            case "window_operation":
            {
                foreach (var property in nativeAction.EnumerateObject())
                {
                    if (property.Name is not ("kind" or "operation"))
                    {
                        throw new InvalidDataException($"Unknown window_operation field '{property.Name}'.");
                    }
                }
                if (targetWindowHandle == 0)
                {
                    throw new InvalidDataException("Window operation requires a non-zero target window handle.");
                }
                var opName = nativeAction.GetProperty("operation").GetString();
                var op = opName switch
                {
                    "toggle_maximize" => MouseGestureWindowOperationKind.ToggleMaximize,
                    "minimize" => MouseGestureWindowOperationKind.Minimize,
                    "close" => MouseGestureWindowOperationKind.Close,
                    "toggle_topmost" => MouseGestureWindowOperationKind.ToggleTopmost,
                    _ => throw new InvalidDataException($"Unsupported window operation '{opName}'.")
                };
                return new MouseGestureExecuteRequest(
                    sessionId,
                    targetWindowHandle,
                    targetFocusHandle,
                    activateStartWindow,
                    "window_operation",
                    Array.Empty<string>(),
                    null,
                    op);
            }
            default:
                throw new InvalidDataException($"Unsupported mouse gesture native action kind '{kind}'.");
        }
    }

    public static string NormalizeProcessName(string? raw)
    {
        if (string.IsNullOrWhiteSpace(raw)) return string.Empty;
        var trimmed = raw.Trim().Replace('/', '\\');
        var slash = trimmed.LastIndexOf('\\');
        if (slash >= 0) trimmed = trimmed[(slash + 1)..];
        if (trimmed.EndsWith(".exe", StringComparison.OrdinalIgnoreCase))
        {
            trimmed = trimmed[..^4];
        }
        trimmed = trimmed.Trim().ToLowerInvariant();
        if (trimmed.Length == 0) return string.Empty;
        foreach (var ch in trimmed)
        {
            if (char.IsControl(ch) || "<>:\"|?*;,/\\".Contains(ch))
            {
                return string.Empty;
            }
        }
        return trimmed;
    }

    public static ProtocolEnvelope CreateEventEnvelope(MouseGestureEventPayload payload) =>
        ProtocolEnvelope.Create("platform_event", new
        {
            Event = Event,
            Data = payload
        }, payload.SessionId);
}

internal enum MouseGestureTriggerButton
{
    Right,
    Middle,
    X1,
    X2
}

internal sealed record MouseGesturePointPayload(int X, int Y);

internal sealed record MouseGestureConfigureRequest(
    bool Enabled,
    bool Paused,
    MouseGestureTriggerButton TriggerButton,
    bool TrackTrail,
    int ThresholdDip,
    int SegmentDip,
    bool SuppressInFullscreen,
    IReadOnlySet<string> ExcludedProcesses,
    bool Recording)
{
    public static MouseGestureConfigureRequest Disabled { get; } = new(
        false,
        false,
        MouseGestureTriggerButton.Right,
        true,
        16,
        28,
        true,
        new HashSet<string>(StringComparer.OrdinalIgnoreCase),
        false);
}

internal sealed record MouseGesturePrepareOverlayRequest(
    long WindowHandle,
    int X,
    int Y,
    int Width,
    int Height,
    bool Visible,
    ulong Generation = 0,
    Guid? SessionId = null);

internal sealed record MouseGestureHideOverlayRequest(
    long WindowHandle,
    ulong Generation = 0);

internal enum MouseGestureWindowOperationKind
{
    ToggleMaximize,
    Minimize,
    Close,
    ToggleTopmost
}

internal sealed record MouseGestureExecuteRequest(
    Guid SessionId,
    long TargetWindowHandle,
    long TargetFocusWindowHandle,
    bool ActivateStartWindow,
    string NativeActionKind,
    IReadOnlyList<string> Modifiers,
    string? Key,
    MouseGestureWindowOperationKind? WindowOperation);

internal sealed record MouseGestureEventPayload(
    string Phase,
    Guid SessionId,
    string Pattern,
    long TargetWindowHandle,
    long TargetFocusWindowHandle,
    uint TargetProcessId,
    string TargetProcessName,
    int CursorX,
    int CursorY,
    uint CursorMonitorDpi,
    CursorMonitorSnapshot? CursorMonitor,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    IReadOnlyList<MouseGesturePointPayload>? Points = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    string? Reason = null,
    int NativeErrorCode = 0);
