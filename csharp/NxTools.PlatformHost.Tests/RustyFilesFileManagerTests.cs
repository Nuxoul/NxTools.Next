using System.IO.Pipes;
using System.Text;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;

namespace NxTools.PlatformHost.Tests;

internal static class RustyFilesFileManagerTests
{
    private static void Check(bool condition, string message)
    {
        if (!condition)
        {
            throw new InvalidOperationException(message);
        }
    }

    internal static Task IdentityMatchesContract()
    {
        Check(
            RustyFilesFileManagerOperations.IsRustyFilesProcessName("rustyfiles"),
            "Expected bare rustyfiles process name to match.");
        Check(
            RustyFilesFileManagerOperations.IsRustyFilesProcessName("rustyfiles.exe"),
            "Expected rustyfiles.exe to match.");
        Check(
            RustyFilesFileManagerOperations.IsRustyFilesProcessName(@"D:\Code\rustyfiles\target\release\RustyFiles.EXE"),
            "Expected full path RustyFiles.EXE to match.");
        Check(
            !RustyFilesFileManagerOperations.IsRustyFilesProcessName("rustyfiles-updater"),
            "Updater process must not match rustyfiles.");
        Check(
            !RustyFilesFileManagerOperations.IsRustyFilesProcessName("rustyfiles_dock"),
            "Dock process must not match rustyfiles.");
        Check(
            !RustyFilesFileManagerOperations.IsRustyFilesProcessName(null),
            "Null process name must not match.");
        Check(
            RustyFilesNavProtocol.PipeName(4242) == "rustyfiles-nav-4242",
            "Expected per-PID RustyFiles nav pipe name.");
        Check(
            RustyFilesNavProtocol.TryParseReply(
                $"OK\t{RustyFilesNavProtocol.Escape(@"D:\测试\tab	path")}\r\n",
                out var ok,
                out var payload) &&
            ok &&
            payload == @"D:\测试\tab	path",
            "Expected protocol reply parser to unescape tabs and backslashes.");
        Check(
            RustyFilesNavProtocol.TryParseInspectReply(
                $"OK\tbrowser\t{RustyFilesNavProtocol.Escape(@"D:\Code\rustyfiles")}\n",
                out var browserOk,
                out var browserKind,
                out var browserDir) &&
            browserOk &&
            browserKind == RustyFilesWindowKind.Browser &&
            browserDir == @"D:\Code\rustyfiles",
            "Expected INSPECT browser reply to parse path.");
        Check(
            RustyFilesNavProtocol.TryParseInspectReply(
                "OK\tbrowser\t\n",
                out var homeOk,
                out var homeKind,
                out var homeDir) &&
            homeOk &&
            homeKind == RustyFilesWindowKind.Browser &&
            homeDir is null,
            "Expected INSPECT browser Home reply to allow empty path.");
        Check(
            RustyFilesNavProtocol.TryParseInspectReply(
                $"OK\tpicker\t{RustyFilesNavProtocol.Escape(@"C:\Docs")}\n",
                out var pickerOk,
                out var pickerKind,
                out var pickerDir) &&
            pickerOk &&
            pickerKind == RustyFilesWindowKind.Picker &&
            pickerDir == @"C:\Docs",
            "Expected INSPECT picker reply to identify file picker dialog.");
        Check(
            !RustyFilesNavProtocol.TryParseReply("OK\t\n", out _, out _) &&
            !RustyFilesNavProtocol.TryParseReply("UNKNOWN\tfoo\n", out _, out _) &&
            !RustyFilesNavProtocol.TryParseInspectReply("OK\tinvalid\tC:\\\n", out _, out _, out _) &&
            !RustyFilesNavProtocol.TryParseActiveStateReply("OK\tstate\t\n", out _, out _, out _) &&
            !RustyFilesNavProtocol.TryParseActiveStateReply("OK\tbrowser\tC:\\\n", out _, out _, out _),
            "Malformed protocol replies must be rejected.");
        Check(
            RustyFilesNavProtocol.TryParseActiveStateReply(
                $"OK\tstate\t{RustyFilesNavProtocol.Escape(@"D:\Downloads\测试")}\t{RustyFilesNavProtocol.Escape(@"D:\Downloads\测试\a.zip")}\t{RustyFilesNavProtocol.Escape(@"D:\Downloads\测试\b.txt")}\n",
                out var stateOk,
                out var state,
                out var stateErr) &&
            stateOk &&
            stateErr is null &&
            state.Directory == @"D:\Downloads\测试" &&
            state.SelectedPaths.Count == 2 &&
            state.SelectedPaths[0] == @"D:\Downloads\测试\a.zip" &&
            state.SelectedPaths[1] == @"D:\Downloads\测试\b.txt",
            "Expected GET_ACTIVE_STATE reply to parse directory and selected items.");
        Check(
            RustyFilesNavProtocol.TryParseActiveStateReply(
                $"OK\tstate\t{RustyFilesNavProtocol.Escape(@"D:\Downloads")}\n",
                out var emptySelOk,
                out var emptySelState,
                out _) &&
            emptySelOk &&
            emptySelState.Directory == @"D:\Downloads" &&
            emptySelState.SelectedPaths.Count == 0,
            "Expected GET_ACTIVE_STATE reply with no selection to parse directory.");
        return Task.CompletedTask;
    }

    internal static Task PotentialHostRegistrationRecognizesRustyFiles()
    {
        var foreground = new ForegroundContext(91, 92, 7, "rustyfiles.exe", "Demo — rustyfiles");
        Check(
            ThirdPartyFileManagerAdapter.IsPotentialHost(foreground),
            "ThirdPartyFileManagerAdapter must treat rustyfiles.exe as a potential host.");
        Check(
            FileDialogWindowAdapter.IsPotentialHost(foreground),
            "FileDialogWindowAdapter must treat rustyfiles.exe as a potential picker host.");
        Check(
            DirectoryNavigationAdapter.IsPotentialElevatedHost(foreground),
            "DirectoryNavigationAdapter must treat rustyfiles.exe as a potential elevated host.");
        return Task.CompletedTask;
    }

    internal static Task AdapterPreservesCapturedWindowAndNavigates()
    {
        var native = new FakeRustyFilesWindowOperations
        {
            MainWindowHandle = 71,
            WindowKind = RustyFilesWindowKind.Browser,
            CurrentDirectory = @"D:\Code\rustyfiles"
        };
        var adapter = new RustyFilesFileManagerOperations(native);
        var foreground = new ForegroundContext(71, 72, 1234, "rustyfiles", "rustyfiles — rustyfiles");

        Check(
            adapter.TryCapture(foreground, out var capture, out _),
            "Expected RustyFiles browser capture to succeed.");
        Check(
            capture is not null && capture.CurrentDirectory == @"D:\Code\rustyfiles",
            "Captured directory did not match active RustyFiles path.");

        // Browser on Home (no filesystem path yet) must still capture for in-place Quick Launch jump.
        native.CurrentDirectory = null;
        Check(
            adapter.TryCapture(foreground, out var homeCapture, out _),
            "Expected RustyFiles browser on Home to remain navigable.");
        Check(
            homeCapture is not null && homeCapture.CurrentDirectory is null,
            "Home capture should preserve null directory.");

        // Picker dialog must NOT be claimed as a third-party file manager (FileDialogWindowAdapter owns it).
        native.WindowKind = RustyFilesWindowKind.Picker;
        native.CurrentDirectory = @"C:\Docs";
        Check(
            !adapter.TryCapture(foreground, out _, out _),
            "RustyFiles picker dialog must be left to FileDialogWindowAdapter.");

        native.WindowKind = RustyFilesWindowKind.Browser;
        native.CurrentDirectory = @"D:\Code\rustyfiles";
        Check(
            !adapter.TryCapture(foreground with { ProcessName = "rustyfiles-setup" }, out _, out _),
            "Unrelated process must not be captured.");
        Check(
            adapter.CanNavigate(71, capture!.PaneState),
            "Captured window should be navigable.");
        Check(
            !adapter.CanNavigate(72, capture.PaneState),
            "Mismatched window handle must be rejected.");

        var navigation = adapter.Navigate(71, @"C:\Target\Dir", capture.PaneState);
        Check(navigation.Success, "Expected RustyFiles navigation to succeed.");
        Check(native.LastNavigatedWindowHandle == 71, "Expected navigation to target captured window.");
        Check(native.LastNavigatedDirectory == @"C:\Target\Dir", "Expected target directory to be forwarded.");

        Check(
            adapter.TryActivate(71, capture.PaneState, out var activationError),
            "Expected RustyFiles activation to succeed.");
        Check(activationError is null, "Unexpected activation error.");
        Check(native.LastActivatedWindowHandle == 71, "Expected activation on captured window.");
        return Task.CompletedTask;
    }

    internal static async Task RealNamedPipeRoundtripMatchesRustyFilesProtocol()
    {
        var pipeName = $"rustyfiles-nav-test-{Environment.ProcessId}-{Guid.NewGuid():N}";
        using var serverReady = new ManualResetEventSlim(false);
        using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        var utf8NoBom = new UTF8Encoding(false);

        var serverTask = Task.Run(async () =>
        {
            for (var i = 0; i < 5; i++)
            {
                await using var server = new NamedPipeServerStream(
                    pipeName,
                    PipeDirection.InOut,
                    NamedPipeServerStream.MaxAllowedServerInstances,
                    PipeTransmissionMode.Byte,
                    PipeOptions.Asynchronous);
                if (i == 0)
                {
                    serverReady.Set();
                }
                await server.WaitForConnectionAsync(cts.Token);
                using var reader = new StreamReader(server, utf8NoBom, false, 1024, leaveOpen: true);
                using var writer = new StreamWriter(server, utf8NoBom, 1024, leaveOpen: true)
                {
                    NewLine = "\n",
                    AutoFlush = true
                };
                var line = await reader.ReadLineAsync(cts.Token);
                string reply;
                if (line == "INSPECT\t42")
                {
                    reply = $"OK\tbrowser\t{RustyFilesNavProtocol.Escape(@"D:\测试目录\Sub Folder")}";
                }
                else if (line == "INSPECT\t43")
                {
                    reply = $"OK\tpicker\t{RustyFilesNavProtocol.Escape(@"C:\Users\Administrator\Documents\Temp")}";
                }
                else if (line == $"NAVIGATE\t43\t{RustyFilesNavProtocol.Escape(@"C:\Target\项目 目录")}")
                {
                    reply = $"OK\t{RustyFilesNavProtocol.Escape(@"C:\Target\项目 目录")}";
                }
                else if (line == $"OPEN_FILE\t43\t{RustyFilesNavProtocol.Escape(@"C:\Target\项目 目录\note.txt")}")
                {
                    reply = $"OK\t{RustyFilesNavProtocol.Escape(@"C:\Target\项目 目录\note.txt")}";
                }
                else
                {
                    reply = "ERR\tno_window";
                }
                await writer.WriteLineAsync(reply.AsMemory(), cts.Token);
            }
        }, cts.Token);

        Check(serverReady.Wait(TimeSpan.FromSeconds(2)), "Named pipe test server did not start.");

        Check(
            RustyFilesNavClient.TryInspect(
                pipeName,
                42,
                connectTimeoutMs: 500,
                totalTimeoutMs: 1_000,
                out var browserInfo,
                out var browserErr,
                out _),
            $"INSPECT browser failed: {browserErr}");
        Check(
            browserInfo.Kind == RustyFilesWindowKind.Browser &&
            browserInfo.CurrentDirectory == @"D:\测试目录\Sub Folder",
            $"Unexpected INSPECT browser reply: {browserInfo}");

        Check(
            RustyFilesNavClient.TryInspect(
                pipeName,
                43,
                connectTimeoutMs: 500,
                totalTimeoutMs: 1_000,
                out var pickerInfo,
                out var pickerErr,
                out _),
            $"INSPECT picker failed: {pickerErr}");
        Check(
            pickerInfo.Kind == RustyFilesWindowKind.Picker &&
            pickerInfo.CurrentDirectory == @"C:\Users\Administrator\Documents\Temp",
            $"Unexpected INSPECT picker reply: {pickerInfo}");

        Check(
            RustyFilesNavClient.TrySend(
                pipeName,
                RustyFilesNavProtocol.EncodeNavigate(43, @"C:\Target\项目 目录"),
                connectTimeoutMs: 500,
                totalTimeoutMs: 1_000,
                out var navOk,
                out var navPayload,
                out var navError,
                out _),
            $"NAVIGATE failed: {navError}");
        Check(navOk && navPayload == @"C:\Target\项目 目录", $"Unexpected NAVIGATE reply: {navPayload}");

        Check(
            RustyFilesNavClient.TrySend(
                pipeName,
                RustyFilesNavProtocol.EncodeOpenFile(43, @"C:\Target\项目 目录\note.txt"),
                connectTimeoutMs: 500,
                totalTimeoutMs: 1_000,
                out var openOk,
                out var openPayload,
                out var openError,
                out _),
            $"OPEN_FILE failed: {openError}");
        Check(openOk && openPayload == @"C:\Target\项目 目录\note.txt", $"Unexpected OPEN_FILE reply: {openPayload}");

        Check(
            !RustyFilesNavClient.TryInspect(
                pipeName,
                99,
                connectTimeoutMs: 500,
                totalTimeoutMs: 1_000,
                out _,
                out _,
                out _),
            "Missing window INSPECT must return false.");

        await serverTask;

        // Missing pipe must fail fast instead of blocking.
        Check(
            !RustyFilesNavClient.TryInspect(
                $"rustyfiles-nav-absent-{Guid.NewGuid():N}",
                42,
                connectTimeoutMs: 50,
                totalTimeoutMs: 250,
                out _,
                out _,
                out var nativeError),
            "Absent pipe must return false.");
        Check(nativeError == 2, $"Expected ERROR_FILE_NOT_FOUND (2), got {nativeError}.");
    }

    internal static Task RegistryRefreshesTrackedRustyFilesSourceOnDialogReturn()
    {
        var native = new FakeRustyFilesWindowOperations
        {
            MainWindowHandle = 88,
            WindowKind = RustyFilesWindowKind.Browser,
            CurrentDirectory = @"D:\Initial"
        };
        var registry = new ThirdPartyFileManagerSessionRegistry(
        [
            new RustyFilesFileManagerOperations(native)
        ]);
        var foreground = new ForegroundContext(88, 88, 4321, "rustyfiles.exe", "Initial — rustyfiles");
        var captured = registry.TryCapture(foreground).Context;
        Check(captured is not null, "Initial RustyFiles capture failed.");
        Check(
            registry.IsRustyFilesSource(88, captured!.HostContextId),
            "Captured RustyFiles session should be recognized as refreshable RustyFiles source.");
        Check(
            !registry.IsDirectoryOpusSource(88, captured.HostContextId),
            "RustyFiles session must not be misidentified as Directory Opus.");

        var tracker = new AutoQuickSwitchTracker();
        tracker.Configure(enabled: true);
        var dialogTarget = new DirectoryNavigationContext(
            DirectoryNavigationAdapter.FileDialogHost,
            900,
            @"C:\Old");
        Check(tracker.ObserveFileDialog(dialogTarget) is null, "First dialog observation must not auto-switch.");

        tracker.ObserveDirectorySource(
            new DirectoryNavigationContext(
                DirectoryNavigationAdapter.ThirdPartyFileManagerHost,
                captured.WindowHandle,
                captured.CurrentDirectory,
                captured.HostContextId),
            "Initial (RustyFiles)");

        native.CurrentDirectory = @"D:\Updated\Project";
        var candidate = DirectoryOpusDialogReturnRefresh.Observe(
            tracker,
            dialogTarget,
            source => registry.IsRustyFilesSource(source.Context.WindowHandle, source.Context.HostContextId),
            source =>
            {
                var refreshed = registry.TryRefreshRustyFilesSource(
                    source.Context.WindowHandle,
                    source.Context.HostContextId,
                    foreground);
                if (refreshed is null)
                {
                    return false;
                }
                var updatedContext = source.Context with
                {
                    CurrentDirectory = refreshed.CurrentDirectory,
                    HostContextId = refreshed.HostContextId
                };
                _ = tracker.RefreshDirectorySource(updatedContext, "Project (RustyFiles)");
                return true;
            });

        Check(candidate is not null, "Returning to a known file dialog after RustyFiles navigation should emit an auto-switch candidate.");
        Check(
            candidate!.Source.CurrentDirectory == @"D:\Updated\Project",
            $"Expected refreshed RustyFiles directory D:\\Updated\\Project, got {candidate.Source.CurrentDirectory}");
        return Task.CompletedTask;
    }

    internal static Task TargetObservationConfirmsDirectoryAndSelectedFile()
    {
        var root = new IntPtr(7001);
        var dir = @"D:\Downloads\Extracted";
        var file = @"D:\Downloads\Extracted\readme.txt";
        var fake = new FakeRustyFilesTargetPlatform
        {
            Hosts = [new RustyFilesObservationHost(root, 4242, true)],
            ActiveState = new RustyFilesActiveState(dir, [file])
        };

        var fileObs = new RustyFilesTargetObservation(enterDirectory: false, fake);
        Check(
            ExplorerShellActivation.ObserveTarget(file, isDirectory: false, fileObs) == root,
            "RustyFiles active state with matching directory and selected file must confirm target.");
        Check(
            ExplorerShellActivation.ObserveTarget(@"D:\Downloads\Extracted\other.txt", isDirectory: false, fileObs) == IntPtr.Zero,
            "RustyFiles active state must reject unselected files in the same directory.");

        var dirObs = new RustyFilesTargetObservation(enterDirectory: true, fake);
        Check(
            ExplorerShellActivation.ObserveTarget(dir, isDirectory: true, dirObs, enterDirectory: true) == root,
            "RustyFiles active state must confirm explicit directory entry.");

        // Legacy fallback: GET_ACTIVE_STATE returns invalid_request; INSPECT confirms directory entry only, never file selection.
        fake.ActiveStateErrorCode = "invalid_request";
        fake.LegacyInspectDirectory = dir;
        Check(
            ExplorerShellActivation.ObserveTarget(dir, isDirectory: true, dirObs, enterDirectory: true) == root,
            "Legacy RustyFiles INSPECT fallback must confirm explicit directory entry.");
        Check(
            ExplorerShellActivation.ObserveTarget(file, isDirectory: false, fileObs) == IntPtr.Zero,
            "Legacy RustyFiles INSPECT fallback must never confirm file selection without selection evidence.");
        return Task.CompletedTask;
    }

    private sealed class FakeRustyFilesTargetPlatform : IRustyFilesTargetPlatform
    {
        public IReadOnlyList<RustyFilesObservationHost> Hosts { get; set; } = [];
        public RustyFilesActiveState? ActiveState { get; set; }
        public string? ActiveStateErrorCode { get; set; }
        public string? LegacyInspectDirectory { get; set; }

        public IReadOnlyList<RustyFilesObservationHost> CaptureHosts() => Hosts;

        public bool TryReadActiveState(
            RustyFilesObservationHost host,
            out RustyFilesActiveState state,
            out string? errorCode,
            out int? nativeErrorCode)
        {
            nativeErrorCode = null;
            if (ActiveStateErrorCode is not null || ActiveState is null)
            {
                state = default;
                errorCode = ActiveStateErrorCode ?? "no_window";
                return false;
            }
            state = ActiveState.Value;
            errorCode = null;
            return true;
        }

        public bool TryInspectBrowserDirectory(
            RustyFilesObservationHost host,
            out string? directory,
            out int? nativeErrorCode)
        {
            nativeErrorCode = null;
            directory = LegacyInspectDirectory;
            return !string.IsNullOrEmpty(directory);
        }
    }

    private sealed class FakeRustyFilesWindowOperations : IRustyFilesWindowOperations
    {
        public long MainWindowHandle { get; init; }
        public RustyFilesWindowKind WindowKind { get; set; } = RustyFilesWindowKind.Browser;
        public string? CurrentDirectory { get; set; }
        public long LastNavigatedWindowHandle { get; private set; }
        public string? LastNavigatedDirectory { get; private set; }
        public long LastActivatedWindowHandle { get; private set; }

        public bool IsMainWindow(long windowHandle) => windowHandle == MainWindowHandle;

        public bool TryInspectWindow(
            long windowHandle,
            out RustyFilesWindowInspection inspection,
            out WindowsCommandResult? failure)
        {
            failure = null;
            if (windowHandle != MainWindowHandle || WindowKind == RustyFilesWindowKind.None)
            {
                inspection = default;
                return false;
            }
            inspection = new RustyFilesWindowInspection(WindowKind, CurrentDirectory);
            return true;
        }

        public WindowsCommandResult Navigate(long windowHandle, string targetDirectory)
        {
            if (windowHandle != MainWindowHandle)
            {
                return new WindowsCommandResult(false, "The captured RustyFiles window is no longer available.");
            }
            LastNavigatedWindowHandle = windowHandle;
            LastNavigatedDirectory = targetDirectory;
            CurrentDirectory = targetDirectory;
            return new WindowsCommandResult(true);
        }

        public bool TryOpenFile(long windowHandle, string filePath, out string? error)
        {
            if (windowHandle != MainWindowHandle || WindowKind != RustyFilesWindowKind.Picker)
            {
                error = "The captured RustyFiles file dialog is no longer available.";
                return false;
            }
            error = null;
            return true;
        }

        public bool TryActivate(long windowHandle, out string? error)
        {
            if (windowHandle != MainWindowHandle)
            {
                error = "Window unavailable.";
                return false;
            }
            LastActivatedWindowHandle = windowHandle;
            error = null;
            return true;
        }
    }
}
