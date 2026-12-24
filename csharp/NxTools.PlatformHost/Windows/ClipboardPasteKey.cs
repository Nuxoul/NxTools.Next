namespace NxTools.PlatformHost.Windows;

internal enum ClipboardPasteKey
{
    CtrlV,
    ShiftInsert
}

internal enum ClipboardPasteKeyMode
{
    Auto,
    CtrlV,
    ShiftInsert
}

internal static class ClipboardPasteKeyResolver
{
    private static readonly HashSet<string> ShiftInsertTerminalStems = new(StringComparer.OrdinalIgnoreCase)
    {
        "putty",
        "kitty",
        "mintty",
        "xshell",
        "securecrt",
        "mobaxterm"
    };

    public static ClipboardPasteKeyMode ParseMode(string? mode) =>
        (mode?.Trim().ToLowerInvariant()) switch
        {
            "ctrl_v" => ClipboardPasteKeyMode.CtrlV,
            "shift_insert" => ClipboardPasteKeyMode.ShiftInsert,
            _ => ClipboardPasteKeyMode.Auto
        };

    public static bool PrefersShiftInsert(string? processName)
    {
        var stem = NormalizeStem(processName);
        return stem.Length > 0 && ShiftInsertTerminalStems.Contains(stem);
    }

    public static ClipboardPasteKey Resolve(
        ClipboardPasteKeyMode mode,
        string? targetProcessName,
        bool ctrlVConflict,
        bool shiftInsertConflict) =>
        mode switch
        {
            ClipboardPasteKeyMode.CtrlV => ClipboardPasteKey.CtrlV,
            ClipboardPasteKeyMode.ShiftInsert => ClipboardPasteKey.ShiftInsert,
            _ => ctrlVConflict && !shiftInsertConflict
                ? ClipboardPasteKey.ShiftInsert
                : shiftInsertConflict && !ctrlVConflict
                    ? ClipboardPasteKey.CtrlV
                    : PrefersShiftInsert(targetProcessName)
                        ? ClipboardPasteKey.ShiftInsert
                        : ClipboardPasteKey.CtrlV
        };

    public static string DiagnosticName(ClipboardPasteKey key) =>
        key == ClipboardPasteKey.ShiftInsert ? "shift_insert" : "ctrl_v";

    internal static string NormalizeStem(string? processName)
    {
        if (string.IsNullOrWhiteSpace(processName))
        {
            return string.Empty;
        }
        var trimmed = processName.Trim().Replace('/', '\\');
        var slash = trimmed.LastIndexOf('\\');
        if (slash >= 0)
        {
            trimmed = trimmed[(slash + 1)..];
        }
        return trimmed.EndsWith(".exe", StringComparison.OrdinalIgnoreCase)
            ? trimmed[..^4]
            : trimmed;
    }
}
