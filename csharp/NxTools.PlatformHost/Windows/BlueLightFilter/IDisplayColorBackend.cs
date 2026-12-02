namespace NxTools.PlatformHost.Windows.BlueLightFilter;

internal readonly record struct DisplayColorResult(
    bool Succeeded,
    int NativeErrorCode = 0,
    string? FailureReason = null)
{
    public static DisplayColorResult Ok() => new(true);

    public static DisplayColorResult Fail(string reason, int nativeErrorCode = 0) =>
        new(false, nativeErrorCode, reason);
}

/// <summary>
/// Single-thread display color backend. All calls on one instance run on the coordinator's
/// dedicated STA thread (or synchronously in fixture tests).
/// </summary>
internal interface IDisplayColorBackend
{
    string BackendKind { get; }

    DisplayColorResult Apply(int kelvin);

    DisplayColorResult Reset();
}
