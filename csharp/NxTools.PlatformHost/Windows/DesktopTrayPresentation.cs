using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows;

internal static class DesktopTrayPresentation
{
    internal const string Tooltip = "NxTools";
    internal const string OpenLabel = "打开 NxTools";
    internal const string PauseAllDownloadsLabel = "暂停全部下载";
    internal const string ResumeAllDownloadsLabel = "继续全部下载";
    internal const string SpeedLimitOffLabel = "下载限速：关闭";
    internal const string OpenNewDownloadLabel = "新建下载…";
    internal const string ExitLabel = "退出";

    internal static string FormatSpeedLimitLabel(TrayDownloadMenuState? state)
    {
        if (state is null || !state.SpeedLimitEnabled)
        {
            return SpeedLimitOffLabel;
        }
        return string.IsNullOrWhiteSpace(state.SpeedLimitLabel)
            ? "下载限速：开启"
            : $"下载限速：开启（{state.SpeedLimitLabel.Trim()}）";
    }
}
