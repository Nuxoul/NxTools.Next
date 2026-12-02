using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
using System.Text;
using System.Text.Json;
using System.Threading.Channels;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;
using NxTools.PlatformHost.Windows.DesktopManagement;

namespace NxTools.PlatformHost.Tests;

internal static class DesktopShortcutServiceTests
{
    internal static Task InspectResolvesLnkAndUrlMetadata()
    {
        var root = Path.Combine(Path.GetTempPath(), "nxtools-shortcut-inspect-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        try
        {
            var exePath = Path.Combine(root, "App.exe");
            File.WriteAllText(exePath, "dummy");
            var lnkPath = Path.Combine(root, "App.lnk");
            CreateShortcut(lnkPath, exePath, "--profile=work");

            var urlPath = Path.Combine(root, "Docs.url");
            File.WriteAllText(urlPath, "[InternetShortcut]\r\nURL=https://example.com/docs\r\n");

            var txtPath = Path.Combine(root, "notes.txt");
            File.WriteAllText(txtPath, "ignore me");

            var result = DesktopShortcutService.Inspect([lnkPath, urlPath, txtPath]);
            Check(result.Success && result.Data is not null, "Inspect must succeed.");
            using var doc = JsonDocument.Parse(result.Data!);
            var items = doc.RootElement.GetProperty("items");
            Check(items.GetArrayLength() == 2, $"Expected 2 shortcut entries, got {items.GetArrayLength()}.");

            var lnk = items[0];
            Check(string.Equals(lnk.GetProperty("target_path").GetString(), exePath, StringComparison.OrdinalIgnoreCase),
                "Target path must resolve.");
            Check(lnk.GetProperty("arguments").GetString() == "--profile=work", "Arguments must resolve.");
            Check(lnk.GetProperty("target_exists").GetBoolean(), "Existing target must report true.");

            var url = items[1];
            Check(url.GetProperty("url").GetString() == "https://example.com/docs", "URL must parse.");
            return Task.CompletedTask;
        }
        finally
        {
            try { Directory.Delete(root, true); } catch { }
        }
    }

    internal static Task SyncDuplicateUpdatesBasketAndRemovesDesktopCopy()
    {
        var root = Path.Combine(Path.GetTempPath(), "nxtools-shortcut-sync-" + Guid.NewGuid().ToString("N"));
        var desktopDir = Path.Combine(root, "Desktop");
        var basketDir = Path.Combine(root, "Basket");
        Directory.CreateDirectory(desktopDir);
        Directory.CreateDirectory(basketDir);
        try
        {
            var oldExe = Path.Combine(root, "app-1.0.exe");
            var newExe = Path.Combine(root, "app-2.0.exe");
            File.WriteAllText(oldExe, "v1");
            File.WriteAllText(newExe, "v2");

            var basketLnk = Path.Combine(basketDir, "MyApp.lnk");
            var desktopLnk = Path.Combine(desktopDir, "MyApp.lnk");
            CreateShortcut(basketLnk, oldExe, "");
            CreateShortcut(desktopLnk, newExe, "--new");

            var opId = Guid.NewGuid();
            var syncCmd = new DesktopManagementCommand.SyncDuplicateShortcut(1, opId, desktopLnk, basketLnk, true);
            var syncRes = DesktopShortcutService.SyncDuplicate(syncCmd, recycle: false);
            Check(syncRes.Success && syncRes.Data is not null, "SyncDuplicate must return structured reply.");
            using var doc = JsonDocument.Parse(syncRes.Data!);
            Check(doc.RootElement.GetProperty("outcome").GetString() == "synced",
                $"Expected synced outcome, got {syncRes.Data}");
            Check(doc.RootElement.GetProperty("basket_updated").GetBoolean(), "Basket copy should be updated.");
            Check(!File.Exists(desktopLnk), "Duplicate desktop shortcut must be removed.");
            Check(File.Exists(basketLnk), "Basket shortcut must remain.");

            // Verify basket shortcut now points to v2.
            var inspectRes = DesktopShortcutService.Inspect([basketLnk]);
            using var inspectDoc = JsonDocument.Parse(inspectRes.Data!);
            var updated = inspectDoc.RootElement.GetProperty("items")[0];
            Check(string.Equals(updated.GetProperty("target_path").GetString(), newExe, StringComparison.OrdinalIgnoreCase),
                "Basket shortcut must be updated to new target.");
            Check(updated.GetProperty("arguments").GetString() == "--new", "Updated arguments must match.");

            // Calling again after desktop copy is gone must return not_found safely.
            var missingRes = DesktopShortcutService.SyncDuplicate(
                new DesktopManagementCommand.SyncDuplicateShortcut(1, Guid.NewGuid(), desktopLnk, basketLnk, true),
                recycle: false);
            using var missingDoc = JsonDocument.Parse(missingRes.Data!);
            Check(missingDoc.RootElement.GetProperty("outcome").GetString() == "not_found",
                "Missing desktop or basket shortcut must report not_found without error.");
            return Task.CompletedTask;
        }
        finally
        {
            try { Directory.Delete(root, true); } catch { }
        }
    }

    internal static async Task WatcherCoalescesShortcutsAndIgnoresRegularFiles()
    {
        var root = Path.Combine(Path.GetTempPath(), "nxtools-shortcut-watch-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        try
        {
            var events = Channel.CreateUnbounded<DesktopShortcutsChangedEvent>();
            using var watcher = new DesktopShortcutWatcher(
                (evt, ct) => events.Writer.WriteAsync(evt, ct),
                NullPlatformLog.Instance,
                [root]);

            // Regular file must NOT trigger an event.
            File.WriteAllText(Path.Combine(root, "readme.txt"), "hello");
            await Task.Delay(800);
            Check(!events.Reader.TryRead(out _), "Non-shortcut file must not trigger DesktopShortcutsChanged.");

            // Burst of shortcut creations must coalesce into a single event.
            File.WriteAllText(Path.Combine(root, "a.url"), "[InternetShortcut]\r\nURL=https://a.test\r\n");
            File.WriteAllText(Path.Combine(root, "b.url"), "[InternetShortcut]\r\nURL=https://b.test\r\n");
            using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(5));
            var first = await events.Reader.ReadAsync(cts.Token);
            Check(first.CorrelationId != Guid.Empty, "Event must carry correlation ID.");
            await Task.Delay(300);
            Check(!events.Reader.TryRead(out _), "Burst shortcut writes should coalesce into one event.");
        }
        finally
        {
            try { Directory.Delete(root, true); } catch { }
        }
    }

    private static void CreateShortcut(string shortcutPath, string targetPath, string arguments)
    {
        var thread = new Thread(() =>
        {
            object? obj = null;
            try
            {
                obj = new TestShellLink();
                var link = (ITestShellLinkW)obj;
                link.SetPath(targetPath);
                if (!string.IsNullOrEmpty(arguments)) link.SetArguments(arguments);
                ((IPersistFile)obj).Save(shortcutPath, true);
            }
            finally
            {
                if (obj is not null) _ = Marshal.FinalReleaseComObject(obj);
            }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        thread.Join();
    }

    private static void Check(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }

    [ComImport, Guid("00021401-0000-0000-C000-000000000046")]
    private sealed class TestShellLink { }

    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("000214F9-0000-0000-C000-000000000046")]
    private interface ITestShellLinkW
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
