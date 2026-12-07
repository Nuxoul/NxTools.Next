namespace NxTools.PlatformHost.Windows;

using System.Drawing;
using System.Windows.Forms;
using NxTools.PlatformHost.Protocol;

internal sealed record DesktopTrayActions(
    Action Open,
    Action PauseAllDownloads,
    Action ResumeAllDownloads,
    Action ToggleDownloadSpeedLimit,
    Action OpenNewDownload,
    Action Exit,
    Action? ContextMenuRequested = null);

internal sealed class DesktopTrayController : IDisposable
{
    private readonly Func<string, DesktopTrayActions, DesktopTrayCandidate> _createTrayIcon;
    private NotifyIcon? _trayIcon;
    private Icon? _ownedIcon;
    private ContextMenuStrip? _menu;
    private ToolStripMenuItem? _pauseAllItem;
    private ToolStripMenuItem? _resumeAllItem;
    private ToolStripMenuItem? _speedLimitItem;
    private TrayDownloadMenuState? _lastDownloadMenuState;

    internal NotifyIcon? TrayIcon => _trayIcon;

    internal DesktopTrayController()
        : this(WindowsPlatformAdapter.CreateTrayIcon)
    {
    }

    internal DesktopTrayController(
        Func<string, Action, Action, DesktopTrayCandidate> createTrayIcon)
        : this((desktopExecutable, actions) =>
            createTrayIcon(desktopExecutable, actions.Open, actions.Exit))
    {
    }

    internal DesktopTrayController(
        Func<string, DesktopTrayActions, DesktopTrayCandidate> createTrayIcon)
    {
        _createTrayIcon = createTrayIcon;
    }

    internal WindowsCommandResult Configure(
        bool visible,
        string desktopExecutable,
        Action open,
        Action exit,
        TrayDownloadMenuState? downloadMenuState = null,
        bool useCustomContextMenu = false)
        => Configure(
            visible,
            desktopExecutable,
            new DesktopTrayActions(open, () => { }, () => { }, () => { }, () => { }, exit),
            downloadMenuState,
            useCustomContextMenu);

    internal WindowsCommandResult Configure(
        bool visible,
        string desktopExecutable,
        DesktopTrayActions actions,
        TrayDownloadMenuState? downloadMenuState = null,
        bool useCustomContextMenu = false)
    {
        if (downloadMenuState is not null)
        {
            _lastDownloadMenuState = downloadMenuState;
        }
        if (!visible) return DisposeOwnedResources();
        var effectiveState = downloadMenuState ?? _lastDownloadMenuState;
        if (_trayIcon is not null)
        {
            try
            {
                ApplyDownloadMenuState(effectiveState);
                _trayIcon.ContextMenuStrip = useCustomContextMenu ? null : _menu;
                _trayIcon.Visible = true;
                return new WindowsCommandResult(true);
            }
            catch (Exception error)
            {
                var cleanup = DisposeOwnedResources();
                return Failure(error, cleanup.NativeErrorCode);
            }
        }
        NotifyIcon? candidate = null;
        Icon? candidateIcon = null;
        ContextMenuStrip? candidateMenu = null;
        try
        {
            var created = _createTrayIcon(desktopExecutable, actions);
            candidate = created.TrayIcon;
            candidateIcon = created.OwnedIcon;
            candidateMenu = candidate.ContextMenuStrip;
            _pauseAllItem = created.PauseAllItem;
            _resumeAllItem = created.ResumeAllItem;
            _speedLimitItem = created.SpeedLimitItem;
            ApplyDownloadMenuState(effectiveState);
            candidate.ContextMenuStrip = useCustomContextMenu ? null : candidateMenu;
            candidate.Visible = true;
            _trayIcon = candidate;
            _ownedIcon = candidateIcon;
            _menu = candidateMenu;
            return new WindowsCommandResult(true);
        }
        catch (Exception error)
        {
            _pauseAllItem = null;
            _resumeAllItem = null;
            _speedLimitItem = null;
            var cleanupCode = DisposeCandidates(candidate, candidateMenu, candidateIcon);
            return Failure(error, cleanupCode);
        }
    }

    private void ApplyDownloadMenuState(TrayDownloadMenuState? state)
    {
        if (_pauseAllItem is not null)
        {
            _pauseAllItem.Enabled = state is null || state.ActiveCount > 0;
        }
        if (_resumeAllItem is not null)
        {
            _resumeAllItem.Enabled = state is null || state.PausedCount > 0;
        }
        if (_speedLimitItem is not null)
        {
            _speedLimitItem.Checked = state?.SpeedLimitEnabled == true;
            _speedLimitItem.Text = DesktopTrayPresentation.FormatSpeedLimitLabel(state);
        }
    }

    public void Dispose() => _ = DisposeOwnedResources();

    private WindowsCommandResult DisposeOwnedResources()
    {
        var tray = _trayIcon;
        var menu = _menu;
        var icon = _ownedIcon;
        _trayIcon = null;
        _menu = null;
        _ownedIcon = null;
        _pauseAllItem = null;
        _resumeAllItem = null;
        _speedLimitItem = null;
        var failure = DisposeCandidates(tray, menu, icon);
        return failure is null
            ? new WindowsCommandResult(true)
            : new WindowsCommandResult(
                false,
                "Windows could not fully release the NxTools notification-area icon.",
                NativeErrorCode: failure,
                Data: "tray_icon_failed");
    }

    private static int? DisposeCandidates(
        NotifyIcon? tray,
        ContextMenuStrip? menu,
        Icon? icon)
    {
        int? failure = null;
        if (tray is not null)
        {
            try { tray.Visible = false; } catch (Exception error) { failure ??= error.HResult; }
            try { tray.Dispose(); } catch (Exception error) { failure ??= error.HResult; }
        }
        try { menu?.Dispose(); } catch (Exception error) { failure ??= error.HResult; }
        try { icon?.Dispose(); } catch (Exception error) { failure ??= error.HResult; }
        return failure;
    }

    private static WindowsCommandResult Failure(Exception error, int? cleanupCode) =>
        new(
            false,
            "Windows could not create or show the NxTools notification-area icon.",
            NativeErrorCode: cleanupCode ?? (error is System.ComponentModel.Win32Exception native
                ? native.NativeErrorCode
                : error.HResult),
            Data: "tray_icon_failed");
}
