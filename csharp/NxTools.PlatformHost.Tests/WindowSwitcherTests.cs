using System.Text.Json;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;

namespace NxTools.PlatformHost.Tests;

internal static class WindowSwitcherTests
{
    public static Task StrictWireAndParsing()
    {
        var queryEnvelope = ProtocolEnvelope.Create("platform_command", new { command = "query_switchable_windows" });
        _ = PlatformCommandParser.ParseQuerySwitchableWindows(queryEnvelope);

        var switchEnvelope = ProtocolEnvelope.Create("platform_command", new
        {
            command = "switch_to_window",
            data = new { window_handle = 12345L, restore_minimized = true }
        });
        var parsedSwitch = PlatformCommandParser.ParseSwitchToWindow(switchEnvelope);
        if (parsedSwitch.WindowHandle != 12345L || !parsedSwitch.RestoreMinimized)
        {
            throw new InvalidOperationException("Expected switch_to_window fields to round-trip.");
        }

        var invalidSwitch = ProtocolEnvelope.Create("platform_command", new
        {
            command = "switch_to_window",
            data = new { window_handle = 0L, restore_minimized = false }
        });
        var rejectedInvalidHandle = false;
        try
        {
            _ = PlatformCommandParser.ParseSwitchToWindow(invalidSwitch);
        }
        catch (InvalidDataException)
        {
            rejectedInvalidHandle = true;
        }
        if (!rejectedInvalidHandle)
        {
            throw new InvalidOperationException("Expected non-positive window_handle to fail validation.");
        }

        var pickImageEnvelope = ProtocolEnvelope.Create("platform_command", new
        {
            command = "pick_clipboard_image_save_path",
            data = new
            {
                source_window_handle = 555L,
                source_process_id = 777U,
                suggested_file_name = "capture.png"
            }
        });
        var parsedPick = PlatformCommandParser.ParsePickClipboardImageSavePath(pickImageEnvelope);
        if (parsedPick.SourceWindowHandle != 555L || parsedPick.SourceProcessId != 777U || parsedPick.SuggestedFileName != "capture.png")
        {
            throw new InvalidOperationException("Expected pick_clipboard_image_save_path fields to round-trip.");
        }

        return Task.CompletedTask;
    }

    public static Task EnumeratesVisibleTopLevelWindowsWithFilteringAndOrdering()
    {
        var backend = new FakeWindowSwitcherBackend(hostProcessId: 9000);
        var foregroundHwnd = new IntPtr(0x101);
        var minimizedHwnd = new IntPtr(0x102);
        var appWindowOwnedHwnd = new IntPtr(0x103);
        var elevatedNoPathHwnd = new IntPtr(0x104);

        backend.Foreground = foregroundHwnd;
        backend.Shell = new IntPtr(0x010);

        backend.AddWindow(new FakeWindowSpec(foregroundHwnd, 1001, "Main Document.rs - VS Code", "CabinetWClass")
        {
            Visible = true,
            ProcessName = "Code",
            ExecutablePath = @"C:\Apps\Code.exe"
        });
        backend.AddWindow(new FakeWindowSpec(new IntPtr(0x201), 1002, "Hidden Window", "TestClass") { Visible = false });
        backend.AddWindow(new FakeWindowSpec(new IntPtr(0x202), 1003, "Cloaked UWP", "ApplicationFrameWindow")
        {
            Visible = true,
            Cloaked = true
        });
        backend.AddWindow(new FakeWindowSpec(new IntPtr(0x203), 1004, "Floating Tool", "ToolClass")
        {
            Visible = true,
            ExStyle = 0x00000080L // WS_EX_TOOLWINDOW
        });
        backend.AddWindow(new FakeWindowSpec(new IntPtr(0x204), 1005, "No Activate", "OverlayClass")
        {
            Visible = true,
            ExStyle = 0x08000000L // WS_EX_NOACTIVATE
        });
        backend.AddWindow(new FakeWindowSpec(new IntPtr(0x205), 1006, "Owned Dialog", "#32770")
        {
            Visible = true,
            Owner = foregroundHwnd
        });
        backend.AddWindow(new FakeWindowSpec(new IntPtr(0x206), 1007, "Desktop Host", "Progman") { Visible = true });
        backend.AddWindow(new FakeWindowSpec(new IntPtr(0x207), 9000, "PlatformHost Internal", "Static") { Visible = true });
        backend.AddWindow(new FakeWindowSpec(new IntPtr(0x208), 1008, "   ", "EmptyTitle") { Visible = true });

        backend.AddWindow(new FakeWindowSpec(minimizedHwnd, 2001, "Terminal Session", "CASCADIA_HOSTING_WINDOW_CLASS")
        {
            Visible = true,
            Minimized = true,
            ProcessName = "WindowsTerminal",
            ExecutablePath = @"C:\Apps\wt.exe"
        });
        backend.AddWindow(new FakeWindowSpec(appWindowOwnedHwnd, 2002, "Detached Tool With AppWindow", "AppWin")
        {
            Visible = true,
            Owner = foregroundHwnd,
            ExStyle = 0x00040000L, // WS_EX_APPWINDOW overrides owner exclusion
            ProcessName = "Inspector",
            ExecutablePath = @"C:\Apps\Inspector.exe"
        });
        backend.AddWindow(new FakeWindowSpec(elevatedNoPathHwnd, 3001, "Task Manager", "TaskManagerWindow")
        {
            Visible = true,
            ProcessName = "Taskmgr",
            ExecutablePath = null
        });

        var service = new WindowSwitcherService(backend, hostProcessId: 9000);
        var result = service.QuerySwitchableWindows(Guid.NewGuid(), log: null, CancellationToken.None);
        if (!result.Success || string.IsNullOrWhiteSpace(result.Data))
        {
            throw new InvalidOperationException($"Expected successful enumeration, got error={result.Error}");
        }

        var list = JsonSerializer.Deserialize<SwitchableWindowList>(result.Data, JsonDefaults.Options)
            ?? throw new InvalidOperationException("Failed to deserialize switchable window list.");

        if (list.Items.Count != 4)
        {
            throw new InvalidOperationException($"Expected 4 switchable windows, got {list.Items.Count}.");
        }
        if (list.Items[0].WindowHandle != foregroundHwnd.ToInt64() || !list.Items[0].IsForeground || list.Items[0].IsMinimized)
        {
            throw new InvalidOperationException("First item should preserve Z-order and foreground state.");
        }
        if (list.Items[1].WindowHandle != minimizedHwnd.ToInt64() || !list.Items[1].IsMinimized || list.Items[1].ProcessName != "WindowsTerminal")
        {
            throw new InvalidOperationException("Minimized window should be included with IsMinimized=true.");
        }
        if (list.Items[2].WindowHandle != appWindowOwnedHwnd.ToInt64())
        {
            throw new InvalidOperationException("WS_EX_APPWINDOW owned window should be preserved.");
        }
        if (list.Items[3].WindowHandle != elevatedNoPathHwnd.ToInt64() || list.Items[3].ExecutablePath is not null)
        {
            throw new InvalidOperationException("Elevated window without accessible executable path should not fail enumeration.");
        }

        return Task.CompletedTask;
    }

    public static Task SwitchesAndRestoresMinimizedWindowWithThreadAttachAndDiagnostics()
    {
        var log = new CapturingPlatformLog();
        var backend = new FakeWindowSwitcherBackend(hostProcessId: 9000)
        {
            CurrentThreadId = 400
        };
        var currentFg = new IntPtr(0x111);
        var target = new IntPtr(0x222);
        backend.Foreground = currentFg;
        backend.AddWindow(new FakeWindowSpec(currentFg, 1001, "Secret Window Title A", "ClassA")
        {
            Visible = true,
            ThreadId = 500
        });
        backend.AddWindow(new FakeWindowSpec(target, 2002, "Sensitive Confidential Doc.docx", "ClassB")
        {
            Visible = true,
            Minimized = true,
            ThreadId = 600
        });

        var correlationId = Guid.NewGuid();
        var service = new WindowSwitcherService(backend, hostProcessId: 9000);
        var ok = service.SwitchToWindow(
            new SwitchToWindowCommand(target.ToInt64(), RestoreMinimized: true),
            correlationId,
            log,
            CancellationToken.None);

        if (!ok.Success)
        {
            throw new InvalidOperationException($"Expected switch to succeed, got {ok.Error}");
        }
        if (!backend.RestoredWindows.Contains(target) || backend.Foreground != target)
        {
            throw new InvalidOperationException("Expected minimized window to restore and become foreground.");
        }
        if (backend.AttachedThreads.Count != 0)
        {
            throw new InvalidOperationException("Expected AttachThreadInput pairs to be detached cleanly.");
        }
        if (!backend.SawAttachmentForThread(600) || !backend.SawAttachmentForThread(500))
        {
            throw new InvalidOperationException("Expected AttachThreadInput for both target and foreground threads.");
        }

        var missing = service.SwitchToWindow(
            new SwitchToWindowCommand(0x9999, RestoreMinimized: true),
            Guid.NewGuid(),
            log,
            CancellationToken.None);
        if (missing.Success || missing.Error != "window_not_found")
        {
            throw new InvalidOperationException("Expected nonexistent window to fail with window_not_found.");
        }

        var serializedLogs = JsonSerializer.Serialize(log.Events);
        if (!log.Events.Any(e => e.CorrelationId == correlationId && e.EventName == "quick_launch.window_switcher.activate.terminal"))
        {
            throw new InvalidOperationException("Expected structured window switcher diagnostic events with correlation ID.");
        }
        if (serializedLogs.Contains("Sensitive Confidential Doc.docx", StringComparison.Ordinal))
        {
            throw new InvalidOperationException("Window titles must never be written to diagnostic logs.");
        }

        return Task.CompletedTask;
    }

    private sealed record CapturedDiagnosticEvent(
        string Level,
        string EventName,
        Guid? CorrelationId,
        IReadOnlyDictionary<string, object?>? Fields);

    private sealed class CapturingPlatformLog : IPlatformLog
    {
        public List<CapturedDiagnosticEvent> Events { get; } = [];

        public void Write(
            string level,
            string eventName,
            Guid? correlationId = null,
            IReadOnlyDictionary<string, object?>? fields = null) =>
            Events.Add(new CapturedDiagnosticEvent(level, eventName, correlationId, fields));
    }

    public static async Task DetachedRoutingAndPickerPeerValidation()
    {
        var invalidPicker = ProtocolEnvelope.Create("platform_command", new
        {
            command = "pick_clipboard_image_save_path",
            data = new
            {
                source_window_handle = 100L,
                source_process_id = 99999U,
                suggested_file_name = "test.png"
            }
        });

        var rejectedWrongPid = false;
        try
        {
            PlatformPipeClient.ValidatePickerPeer(invalidPicker, desktopProcessId: 1234U);
        }
        catch (InvalidDataException)
        {
            rejectedWrongPid = true;
        }
        if (!rejectedWrongPid)
        {
            throw new InvalidOperationException("Expected ValidatePickerPeer to reject mismatched source_process_id.");
        }

        var dispatcher = new PlatformCommandSequenceDispatcher();
        var tcs = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        await dispatcher.DispatchAsync("query_installed_applications", async () =>
        {
            await Task.Delay(10);
            tcs.TrySetResult();
        });
        await tcs.Task.WaitAsync(TimeSpan.FromSeconds(2));
        await dispatcher.DrainAsync(TimeSpan.FromSeconds(2));
    }

    private sealed record FakeWindowSpec(IntPtr Handle, uint ProcessId, string Title, string ClassName)
    {
        public bool Visible { get; init; } = true;
        public bool Minimized { get; init; }
        public bool Cloaked { get; init; }
        public long ExStyle { get; init; }
        public IntPtr Owner { get; init; } = IntPtr.Zero;
        public string ProcessName { get; init; } = string.Empty;
        public string? ExecutablePath { get; init; }
        public uint ThreadId { get; init; } = 100;
    }

    private sealed class FakeWindowSwitcherBackend : IWindowSwitcherBackend
    {
        private readonly uint _hostProcessId;
        private readonly List<FakeWindowSpec> _windows = [];
        private readonly Dictionary<IntPtr, FakeWindowSpec> _byHandle = [];
        private readonly HashSet<uint> _historicalAttachments = [];

        public FakeWindowSwitcherBackend(uint hostProcessId)
        {
            _hostProcessId = hostProcessId;
        }

        public IntPtr Foreground { get; set; }
        public IntPtr Shell { get; set; }
        public uint CurrentThreadId { get; set; } = 1;
        public HashSet<IntPtr> RestoredWindows { get; } = [];
        public HashSet<(uint, uint)> AttachedThreads { get; } = [];

        public void AddWindow(FakeWindowSpec spec)
        {
            _windows.Add(spec);
            _byHandle[spec.Handle] = spec;
        }

        public bool SawAttachmentForThread(uint threadId) => _historicalAttachments.Contains(threadId);

        public IntPtr GetForegroundWindow() => Foreground;
        public IntPtr GetShellWindow() => Shell;
        public IReadOnlyList<IntPtr> EnumerateTopLevelWindows() => _windows.Select(w => w.Handle).ToList();
        public bool IsWindow(IntPtr window) => _byHandle.ContainsKey(window);
        public bool IsWindowVisible(IntPtr window) => _byHandle.TryGetValue(window, out var w) && w.Visible;
        public bool IsIconic(IntPtr window) => _byHandle.TryGetValue(window, out var w) && w.Minimized;
        public bool IsWindowCloaked(IntPtr window) => _byHandle.TryGetValue(window, out var w) && w.Cloaked;
        public long GetWindowLongExStyle(IntPtr window) => _byHandle.TryGetValue(window, out var w) ? w.ExStyle : 0;
        public IntPtr GetWindowOwner(IntPtr window) => _byHandle.TryGetValue(window, out var w) ? w.Owner : IntPtr.Zero;
        public string GetWindowTitle(IntPtr window) => _byHandle.TryGetValue(window, out var w) ? w.Title : string.Empty;
        public string GetWindowClassName(IntPtr window) => _byHandle.TryGetValue(window, out var w) ? w.ClassName : string.Empty;

        public uint GetWindowProcessId(IntPtr window, out uint threadId)
        {
            if (_byHandle.TryGetValue(window, out var w))
            {
                threadId = w.ThreadId;
                return w.ProcessId;
            }
            threadId = 0;
            return 0U;
        }

        public (string ProcessName, string? ExecutablePath) ResolveProcessMetadata(uint processId)
        {
            var match = _windows.FirstOrDefault(w => w.ProcessId == processId);
            return match is null ? (string.Empty, null) : (match.ProcessName, match.ExecutablePath);
        }

        public uint GetCurrentThreadId() => CurrentThreadId;

        public bool AttachThreadInput(uint idAttach, uint idAttachTo, bool attach)
        {
            if (attach)
            {
                AttachedThreads.Add((idAttach, idAttachTo));
                _historicalAttachments.Add(idAttachTo);
            }
            else
            {
                AttachedThreads.Remove((idAttach, idAttachTo));
            }
            return true;
        }

        public bool ShowWindow(IntPtr window, int showCommand)
        {
            if (_byHandle.TryGetValue(window, out var w) && showCommand == 9)
            {
                _byHandle[window] = w with { Minimized = false };
                RestoredWindows.Add(window);
                return true;
            }
            return false;
        }

        public bool BringWindowToTop(IntPtr window) => _byHandle.ContainsKey(window);

        public bool SetForegroundWindow(IntPtr window)
        {
            if (!_byHandle.ContainsKey(window))
            {
                return false;
            }
            Foreground = window;
            return true;
        }

        public IntPtr GetRootAncestor(IntPtr window) => _byHandle.ContainsKey(window) ? window : IntPtr.Zero;
        public int GetLastWin32Error() => 0;
    }
}
