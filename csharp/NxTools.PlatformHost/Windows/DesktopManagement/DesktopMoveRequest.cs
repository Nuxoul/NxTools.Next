namespace NxTools.PlatformHost.Windows.DesktopManagement;

internal sealed record DesktopMoveRequest(Guid OperationId, Guid SessionId, ulong Generation,
    long OwnerWindowHandle, IReadOnlyList<string> Paths, string DestinationDirectory, bool AllowUserInterface = true);

internal sealed record DesktopMoveItemResult(string Source, string? Destination, string Outcome, int? NativeErrorCode = null);
internal sealed record DesktopMoveProgress(uint Completed, uint Total);
internal sealed record DesktopMoveResult(string Outcome, IReadOnlyList<DesktopMoveItemResult> Items, int? NativeErrorCode = null);
