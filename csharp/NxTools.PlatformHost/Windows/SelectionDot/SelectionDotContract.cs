using System.Text.Json;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows.SelectionDot;

internal sealed record SelectionDotConfigureRequest(
    bool Enabled,
    bool TriggerOnDrag,
    bool TriggerOnDoubleClick,
    bool ClipboardFallbackEnabled,
    bool SuppressInFullscreen,
    string[] ExcludedProcesses,
    long DotWindowHandle,
    bool SurfaceActive,
    string TriggerModifier = "none",
    string ProcessFilterMode = "blacklist",
    string[]? SummonHotkeyModifiers = null,
    string SummonHotkeyKey = "",
    string SummonHotkeyDisplay = "")
{
    public static readonly SelectionDotConfigureRequest Disabled = new(
        Enabled: false,
        TriggerOnDrag: true,
        TriggerOnDoubleClick: true,
        ClipboardFallbackEnabled: true,
        SuppressInFullscreen: true,
        ExcludedProcesses: [],
        DotWindowHandle: 0,
        SurfaceActive: false);
}

internal sealed record SelectionDotSurfaceRequest(
    long WindowHandle,
    int X,
    int Y,
    int Width,
    int Height,
    bool Visible,
    ulong Generation);

internal sealed record SelectionDotHideRequest(
    long WindowHandle,
    ulong Generation);

internal sealed record SelectionDotOpenRegistryRequest(string Path);

internal sealed record SelectionDotOpenBrowserRequest(string Url, string? CustomBrowserPath);

internal sealed record SelectionCapturedPayload(
    Guid SessionId,
    Guid CorrelationId,
    long CapturedAtUnixMs,
    string Text,
    string CaptureSource,
    int AnchorX,
    int AnchorY,
    string AnchorSource,
    CursorMonitorSnapshot? CursorMonitor,
    long SourceWindowHandle,
    long SourceFocusWindowHandle,
    uint SourceProcessId,
    string SourceProcessName);

internal static class SelectionDotContract
{
    public const string Command = "selection_dot";
    public const string EventName = "selection_dot";
    public const int MaxExcludedProcesses = 256;
    public const int MaxProcessNameChars = 260;
    public const int MaxUrlBytes = 8192;
    public const int MaxRegistryPathChars = 1024;

    public static bool TryParseCommand(
        ProtocolEnvelope envelope,
        out string action,
        out SelectionDotConfigureRequest? configure,
        out SelectionDotSurfaceRequest? surface,
        out SelectionDotHideRequest? hide,
        out SelectionDotOpenRegistryRequest? openRegistry,
        out SelectionDotOpenBrowserRequest? openBrowser,
        out string? error)
    {
        action = string.Empty;
        configure = null;
        surface = null;
        hide = null;
        openRegistry = null;
        openBrowser = null;
        error = null;

        if (!envelope.Payload.TryGetProperty("data", out var data) || data.ValueKind != JsonValueKind.Object)
        {
            error = "invalid_request";
            return false;
        }
        if (!data.TryGetProperty("action", out var actionElement) || actionElement.ValueKind != JsonValueKind.String)
        {
            error = "invalid_request";
            return false;
        }
        action = actionElement.GetString() ?? string.Empty;

        return action switch
        {
            "configure" => TryParseConfigure(data, out configure, out error),
            "prepare_surface" => TryParseSurface(data, out surface, out error),
            "hide_surface" => TryParseHide(data, out hide, out error),
            "open_registry_path" => TryParseOpenRegistry(data, out openRegistry, out error),
            "open_browser_url" => TryParseOpenBrowser(data, out openBrowser, out error),
            _ => Fail("invalid_request", out error)
        };
    }

    public static ProtocolEnvelope CreateCapturedEnvelope(SelectionCapturedPayload payload) =>
        ProtocolEnvelope.Create("platform_event", new
        {
            Event = EventName,
            Data = new
            {
                Kind = "selection_captured",
                payload.SessionId,
                payload.CorrelationId,
                payload.CapturedAtUnixMs,
                payload.Text,
                payload.CaptureSource,
                payload.AnchorX,
                payload.AnchorY,
                payload.AnchorSource,
                payload.CursorMonitor,
                payload.SourceWindowHandle,
                payload.SourceFocusWindowHandle,
                payload.SourceProcessId,
                payload.SourceProcessName
            }
        });

    public static ProtocolEnvelope CreateDismissEnvelope(string reason) =>
        ProtocolEnvelope.Create("platform_event", new
        {
            Event = EventName,
            Data = new
            {
                Kind = "dismiss_requested",
                Reason = reason
            }
        });

    public static ProtocolEnvelope CreateHookHealthEnvelope(bool active, string? error, int? nativeErrorCode) =>
        ProtocolEnvelope.Create("platform_event", new
        {
            Event = EventName,
            Data = new
            {
                Kind = "hook_health_changed",
                Active = active,
                Error = error,
                NativeErrorCode = nativeErrorCode
            }
        });

    private static bool TryParseConfigure(
        JsonElement data,
        out SelectionDotConfigureRequest? request,
        out string? error)
    {
        request = null;
        error = null;
        if (!HasOnlyAllowedKeys(data,
                "action", "enabled", "trigger_on_drag", "trigger_on_double_click",
                "trigger_modifier", "clipboard_fallback_enabled", "suppress_in_fullscreen",
                "process_filter_mode", "excluded_processes",
                "summon_hotkey_modifiers", "summon_hotkey_key", "summon_hotkey_display",
                "dot_window_handle", "surface_active"))
        {
            return Fail("invalid_request", out error);
        }

        if (!TryGetBool(data, "enabled", out var enabled) ||
            !TryGetBool(data, "trigger_on_drag", out var triggerOnDrag) ||
            !TryGetBool(data, "trigger_on_double_click", out var triggerOnDoubleClick) ||
            !TryGetBool(data, "clipboard_fallback_enabled", out var clipboardFallback) ||
            !TryGetBool(data, "suppress_in_fullscreen", out var suppressFullscreen))
        {
            return Fail("invalid_request", out error);
        }

        var excluded = new List<string>();
        if (data.TryGetProperty("excluded_processes", out var excludedElem))
        {
            if (excludedElem.ValueKind != JsonValueKind.Array)
                return Fail("invalid_request", out error);
            foreach (var item in excludedElem.EnumerateArray())
            {
                if (item.ValueKind != JsonValueKind.String)
                    return Fail("invalid_request", out error);
                var normalized = NormalizeProcessName(item.GetString() ?? string.Empty);
                if (string.IsNullOrEmpty(normalized) ||
                    normalized.Length > MaxProcessNameChars ||
                    ContainsControl(normalized))
                {
                    return Fail("invalid_request", out error);
                }
                excluded.Add(normalized);
                if (excluded.Count > MaxExcludedProcesses)
                    return Fail("invalid_request", out error);
            }
        }

        var triggerModifier = "none";
        if (data.TryGetProperty("trigger_modifier", out var modElem))
        {
            if (modElem.ValueKind != JsonValueKind.String)
                return Fail("invalid_request", out error);
            triggerModifier = (modElem.GetString() ?? string.Empty).Trim().ToLowerInvariant();
            if (triggerModifier is not ("none" or "alt" or "ctrl" or "shift"))
                return Fail("invalid_request", out error);
        }

        var processFilterMode = "blacklist";
        if (data.TryGetProperty("process_filter_mode", out var modeElem))
        {
            if (modeElem.ValueKind != JsonValueKind.String)
                return Fail("invalid_request", out error);
            processFilterMode = (modeElem.GetString() ?? string.Empty).Trim().ToLowerInvariant();
            if (processFilterMode is not ("blacklist" or "whitelist"))
                return Fail("invalid_request", out error);
        }

        var summonModifiers = new List<string>();
        if (data.TryGetProperty("summon_hotkey_modifiers", out var hkModsElem))
        {
            if (hkModsElem.ValueKind != JsonValueKind.Array)
                return Fail("invalid_request", out error);
            foreach (var item in hkModsElem.EnumerateArray())
            {
                if (item.ValueKind != JsonValueKind.String)
                    return Fail("invalid_request", out error);
                var m = (item.GetString() ?? string.Empty).Trim().ToLowerInvariant();
                if (m is not ("control" or "alt" or "shift" or "win"))
                    return Fail("invalid_request", out error);
                summonModifiers.Add(m);
            }
        }

        var summonKey = string.Empty;
        if (data.TryGetProperty("summon_hotkey_key", out var hkKeyElem))
        {
            if (hkKeyElem.ValueKind != JsonValueKind.String)
                return Fail("invalid_request", out error);
            summonKey = (hkKeyElem.GetString() ?? string.Empty).Trim();
            if (summonKey.Length > 32 || ContainsControl(summonKey))
                return Fail("invalid_request", out error);
        }

        var summonDisplay = string.Empty;
        if (data.TryGetProperty("summon_hotkey_display", out var hkDispElem))
        {
            if (hkDispElem.ValueKind != JsonValueKind.String)
                return Fail("invalid_request", out error);
            summonDisplay = (hkDispElem.GetString() ?? string.Empty).Trim();
            if (summonDisplay.Length > 64 || ContainsControl(summonDisplay))
                return Fail("invalid_request", out error);
        }

        if (string.IsNullOrEmpty(summonKey))
        {
            if (summonModifiers.Count > 0)
                return Fail("invalid_request", out error);
        }
        else if (summonModifiers.Count == 0 || string.IsNullOrEmpty(summonDisplay))
        {
            return Fail("invalid_request", out error);
        }

        long dotWindowHandle = 0;
        if (data.TryGetProperty("dot_window_handle", out var hwndElem))
        {
            if (hwndElem.ValueKind != JsonValueKind.Number || !hwndElem.TryGetInt64(out dotWindowHandle))
                return Fail("invalid_request", out error);
        }

        var surfaceActive = false;
        if (data.TryGetProperty("surface_active", out var activeElem))
        {
            if (activeElem.ValueKind is not (JsonValueKind.True or JsonValueKind.False))
                return Fail("invalid_request", out error);
            surfaceActive = activeElem.GetBoolean();
        }

        request = new SelectionDotConfigureRequest(
            enabled,
            triggerOnDrag,
            triggerOnDoubleClick,
            clipboardFallback,
            suppressFullscreen,
            excluded.ToArray(),
            dotWindowHandle,
            surfaceActive,
            triggerModifier,
            processFilterMode,
            summonModifiers.ToArray(),
            summonKey,
            summonDisplay);
        return true;
    }

    private static bool TryParseSurface(
        JsonElement data,
        out SelectionDotSurfaceRequest? request,
        out string? error)
    {
        request = null;
        error = null;
        if (!HasOnlyAllowedKeys(data, "action", "window_handle", "x", "y", "width", "height", "visible", "generation"))
            return Fail("invalid_request", out error);

        if (!TryGetInt64(data, "window_handle", out var hwnd) || hwnd == 0 ||
            !TryGetInt32(data, "x", out var x) ||
            !TryGetInt32(data, "y", out var y) ||
            !TryGetInt32(data, "width", out var width) || width is < 1 or > 4096 ||
            !TryGetInt32(data, "height", out var height) || height is < 1 or > 4096 ||
            !TryGetBool(data, "visible", out var visible))
        {
            return Fail("invalid_request", out error);
        }

        ulong generation = 0;
        if (data.TryGetProperty("generation", out var genElem))
        {
            if (genElem.ValueKind != JsonValueKind.Number || !genElem.TryGetUInt64(out generation))
                return Fail("invalid_request", out error);
        }

        request = new SelectionDotSurfaceRequest(hwnd, x, y, width, height, visible, generation);
        return true;
    }

    private static bool TryParseHide(
        JsonElement data,
        out SelectionDotHideRequest? request,
        out string? error)
    {
        request = null;
        error = null;
        if (!HasOnlyAllowedKeys(data, "action", "window_handle", "generation"))
            return Fail("invalid_request", out error);
        if (!TryGetInt64(data, "window_handle", out var hwnd) || hwnd == 0)
            return Fail("invalid_request", out error);
        ulong generation = 0;
        if (data.TryGetProperty("generation", out var genElem))
        {
            if (genElem.ValueKind != JsonValueKind.Number || !genElem.TryGetUInt64(out generation))
                return Fail("invalid_request", out error);
        }
        request = new SelectionDotHideRequest(hwnd, generation);
        return true;
    }

    private static bool TryParseOpenRegistry(
        JsonElement data,
        out SelectionDotOpenRegistryRequest? request,
        out string? error)
    {
        request = null;
        error = null;
        if (!HasOnlyAllowedKeys(data, "action", "path"))
            return Fail("invalid_request", out error);
        if (!data.TryGetProperty("path", out var pathElem) || pathElem.ValueKind != JsonValueKind.String)
            return Fail("invalid_request", out error);
        var path = (pathElem.GetString() ?? string.Empty).Trim();
        if (string.IsNullOrEmpty(path) || path.Length > MaxRegistryPathChars || ContainsControl(path))
            return Fail("invalid_request", out error);
        request = new SelectionDotOpenRegistryRequest(path);
        return true;
    }

    private static bool TryParseOpenBrowser(
        JsonElement data,
        out SelectionDotOpenBrowserRequest? request,
        out string? error)
    {
        request = null;
        error = null;
        if (!HasOnlyAllowedKeys(data, "action", "url", "custom_browser_path"))
            return Fail("invalid_request", out error);
        if (!data.TryGetProperty("url", out var urlElem) || urlElem.ValueKind != JsonValueKind.String)
            return Fail("invalid_request", out error);
        var url = (urlElem.GetString() ?? string.Empty).Trim();
        if (string.IsNullOrEmpty(url) ||
            url.Length > MaxUrlBytes ||
            ContainsControl(url) ||
            !(url.StartsWith("http://", StringComparison.OrdinalIgnoreCase) ||
              url.StartsWith("https://", StringComparison.OrdinalIgnoreCase)))
        {
            return Fail("invalid_request", out error);
        }

        string? customBrowser = null;
        if (data.TryGetProperty("custom_browser_path", out var browserElem) &&
            browserElem.ValueKind != JsonValueKind.Null)
        {
            if (browserElem.ValueKind != JsonValueKind.String)
                return Fail("invalid_request", out error);
            customBrowser = (browserElem.GetString() ?? string.Empty).Trim();
            if (string.IsNullOrEmpty(customBrowser) || ContainsControl(customBrowser))
                return Fail("invalid_request", out error);
        }

        request = new SelectionDotOpenBrowserRequest(url, customBrowser);
        return true;
    }

    internal static string NormalizeProcessName(string value)
    {
        var normalized = value.Trim().Replace('/', '\\').ToLowerInvariant();
        var slash = normalized.LastIndexOf('\\');
        if (slash >= 0) normalized = normalized[(slash + 1)..];
        if (normalized.EndsWith(".exe", StringComparison.Ordinal))
            normalized = normalized[..^4];
        return normalized;
    }

    private static bool HasOnlyAllowedKeys(JsonElement obj, params string[] allowed)
    {
        foreach (var property in obj.EnumerateObject())
        {
            var matched = false;
            foreach (var name in allowed)
            {
                if (string.Equals(property.Name, name, StringComparison.Ordinal))
                {
                    matched = true;
                    break;
                }
            }
            if (!matched) return false;
        }
        return true;
    }

    private static bool TryGetBool(JsonElement obj, string name, out bool value)
    {
        value = false;
        if (!obj.TryGetProperty(name, out var elem) || elem.ValueKind is not (JsonValueKind.True or JsonValueKind.False))
            return false;
        value = elem.GetBoolean();
        return true;
    }

    private static bool TryGetInt32(JsonElement obj, string name, out int value)
    {
        value = 0;
        return obj.TryGetProperty(name, out var elem) &&
               elem.ValueKind == JsonValueKind.Number &&
               elem.TryGetInt32(out value);
    }

    private static bool TryGetInt64(JsonElement obj, string name, out long value)
    {
        value = 0;
        return obj.TryGetProperty(name, out var elem) &&
               elem.ValueKind == JsonValueKind.Number &&
               elem.TryGetInt64(out value);
    }

    private static bool ContainsControl(string value)
    {
        foreach (var ch in value)
        {
            if (char.IsControl(ch)) return true;
        }
        return false;
    }

    private static bool Fail(string code, out string? error)
    {
        error = code;
        return false;
    }
}
