using System.Collections.Concurrent;
using System.Text;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading.Channels;
using System.Windows.Forms;
using Microsoft.Win32;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows.DesktopManagement;

namespace NxTools.PlatformHost.Windows;

internal sealed partial class WindowsPlatformAdapter
{
    internal sealed partial class EventWindow : NativeWindow, IWindowsPasteOperations
    {
        private const int WmHotKey = 0x0312;
        private const int WmClipboardUpdate = 0x031D;
        private const int WmClose = 0x0010;
        private const int WmTimer = 0x0113;
        private const int WmExecutePaste = 0x8001;
        private const int WmConfigureClipboard = 0x8002;
        private const int WmSetClipboardHotKeyRecording = 0x8003;
        private const int WmConfigureQuickLaunch = 0x8004;
        private const int WmSetQuickLaunchHotKeyRecording = 0x8005;
        private const int WmQuickLaunchGesture = 0x8006;
        private const int WmDirectorySourceResolved = 0x8007;
        private const int WmFileDialogStructureChanged = 0x8008;
        private const int WmFileDialogGeometryChanged = 0x8009;
        private const int WmTaskbarOverlayChanged = 0x800A;
        private const int WmConfigureDesktopShell = 0x800B;
        private const int WmSettingChange = 0x001A;
        private const int WmDirectoryOpusSourceRefresh = 0x800C;
        private const int WmCenteredResizeRecoveryRequested = 0x800D;
        private const int WmRefreshSystemMotion = 0x800E;
        private const int WmDisplayChange = 0x007E;
        private const int WmFlushContextMenuPointer = 0x800F;
        private const int WmClipboardPause = 0x8010;
        private const int WmReadClipboardFileDrop = 0x8011;
        private const int WmSyncOptionalHooks = 0x8020;
        private const int WmSyncPointerMonitor = 0x8021;
        private const int WmSyncDesktopDestroyHook = 0x8022;
        private const int WmClipboardDoubleTap = 0x8023;
        private const int WmClipboardQuickPasteHookAction = 0x8024;
        private const int WmPasteClipboardStep = 0x8025;
        private const int WmRenderFormat = 0x0305;
        private const int WmRenderAllFormats = 0x0306;
        private const int WmDestroyClipboard = 0x0307;
        private const uint EventSystemForeground = 0x0003;
        private const uint EventSystemMoveSizeEnd = 0x000B;
        private const uint EventObjectCreate = 0x8000;
        private const uint EventObjectDestroy = 0x8001;
        private const uint EventObjectShow = 0x8002;
        private const uint EventObjectHide = 0x8003;
        private const uint EventObjectLocationChange = 0x800B;
        private const uint EventObjectNameChange = 0x800C;
        private const uint EventObjectFocus = 0x8005;
        private const uint EventObjectSelection = 0x8006;
        private const int ObjIdWindow = 0;
        private const uint WineventOutOfContext = 0x0000;
        private const uint RetryTimerId = 1;
        private const uint PointerMonitorTimerId = 2;
        private const uint FileDialogRecognitionTimerId = 3;
        private const uint CenteredResizeRecoveryTimerId = 5;
        private const uint CenteredResizeRecoveryIntervalMs = 50;
        private const uint DirectorySourceRecognitionTimerId = 4;
        private const uint DirectoryOpusSourceRefreshTimerId = 6;
        private const uint SystemMotionRetryTimerId = 7;
        private const uint MiddleMouseTimerId = 8;
        private const uint MiddleMouseIntervalMs = 20;
        private const uint DirectoryOpusSourceRefreshIntervalMs = 50;
        private const long CenteredResizeRecoveryMaximumWaitMs = 30_000;
        private const int PointerMonitorIntervalMs = 40;
        private const int FileDialogRecognitionIntervalMs = 30;
        private const int FileDialogRecognitionMaxAttempts = 200;
        private const int DirectorySourceRecognitionMaxAttempts = 20;
        private const int MaxClipboardReadAttempts = 8;
        private const int MaxClipboardPublishTail = 64;
        internal const long DefaultClipboardPublicationBytes = 32L * 1024 * 1024;
        private readonly long _clipboardPublicationByteLimit = DefaultClipboardPublicationBytes;
        internal long ClipboardPublicationByteLimit => _clipboardPublicationByteLimit;
        private const int ClipboardHotKeyId = 1;
        private const int QuickLaunchHotKeyId = 2;
        private const int QueueCollectHotKeyId = 3;
        private const int QueuePasteNextHotKeyId = 4;
        private const int QueuePastePreviousHotKeyId = 5;
        private const int QuickPasteHotKeyId = 6;
        private const int NumberKeyHotKeyIdBase = 10;
        private const uint ModAlt = 0x0001;
        private const uint ModNoRepeat = 0x4000;
        private const uint VkC = 0x43;
        private const uint VkSpace = 0x20;
        private const int VkLeftControl = 0xA2;
        private const int VkRightControl = 0xA3;
        private static readonly IntPtr HwndMessage = new(-3);

        private readonly ChannelWriter<WindowsPlatformEvent> _events;
        private readonly ForegroundContextProvider _foregroundContextProvider;
        private readonly IElevatedDirectoryNavigationChannel _elevatedDirectoryNavigation;
        private readonly IPlatformLog _log;
        private readonly ClipboardCaptureDropDiagnosticGate _clipboardCaptureDropDiagnosticGate;
        private readonly AutoQuickSwitchTracker _autoQuickSwitch = new();
        private readonly SystemMotionPreference _systemMotion = new(new WindowsSystemMotionReader());
        private bool _systemMotionStopped;
        private bool _systemMotionRetryFailed;
        private readonly PendingMotionPublication _pendingMotion = new();
        internal MotionPreferenceSnapshot SystemMotionSnapshot => _systemMotion.Snapshot;
        private readonly SystemThemePreference _systemTheme = new(new WindowsSystemThemeReader());
        private readonly PendingThemePublication _pendingTheme = new();
        internal ThemePreferenceSnapshot SystemThemeSnapshot => _systemTheme.Snapshot;
        private readonly SystemMaterialPreference _systemMaterial = new(new WindowsSystemMaterialReader());
        private readonly WindowMaterialOwner? _windowMaterials;
        private readonly PendingMaterialPublication _pendingMaterial = new();
        private readonly DesktopEnvironmentNotifier? _desktopEnvironment;
        private readonly DesktopShortcutWatcher? _desktopShortcuts;
        private readonly FileDialogRecognitionRetry _fileDialogRecognitionRetry =
            new(FileDialogRecognitionMaxAttempts);
        private readonly FileDialogRecognitionRetry _directorySourceRecognitionRetry =
            new(DirectorySourceRecognitionMaxAttempts);
        private readonly FileDialogGeometryUpdateGate _fileDialogGeometryUpdateGate = new();
        private readonly ConcurrentQueue<PasteRequest> _pasteRequests = new();
        // The running paste hands its clipboard work back to this thread, one step at a time.
        private readonly object _pasteStepGate = new();
        private PasteClipboardStep? _pasteClipboardStep;
        private bool _pasteStepsStopped;
        private int _pasteRunning;
        // The desktop accepts one queue step at a time, so a step pressed during a paste waits here.
        private string? _queueStepDuringPaste;
        private sealed record PasteClipboardStep(Action Run, TaskCompletionSource<bool> Completion);
        private readonly ConcurrentQueue<ClipboardConfigurationRequest> _configurationRequests = new();
        private readonly ConcurrentQueue<ClipboardHotKeyRecordingRequest> _hotKeyRecordingRequests = new();
        private readonly ConcurrentQueue<QuickLaunchConfigurationRequest> _quickLaunchConfigurationRequests = new();
        private readonly ConcurrentQueue<QuickLaunchHotKeyRecordingRequest> _quickLaunchHotKeyRecordingRequests = new();
        private readonly QuickLaunchSummonDiagnosticGate _quickLaunchSummonDiagnosticGate = new();
        private bool _quickLaunchSuppressInExclusiveFullscreen = true;
        private bool _clipboardSuppressInFullscreen = true;
        private readonly uint _consumerProcessId;
        private bool _lastNotificationFullscreenQuiet;
        private readonly ConcurrentQueue<DesktopShellConfigurationRequest> _desktopShellConfigurationRequests = new();
        // Event-thread owned: one physical capture and one coalesced source/return intent.
        // A logical cancellation never frees the occupied native runner slot early.
        private readonly ConcurrentQueue<ExplorerCaptureCompletion> _resolvedDirectorySources = new();
        private ExplorerCaptureOperation? _explorerCapture;
        private DirectoryNavigationContext? _explorerSource;
        private ExplorerReturnIntent? _explorerReturn;
        private long _explorerSourceEpoch;
        private bool _explorerSourceNeedsCapture;
        private bool _explorerCaptureStopped;
        private sealed record ExplorerReturnIntent(AutoQuickSwitchCandidate Candidate, Guid CorrelationId, long StartedAt, long RequestedAtUnixMs);
        private sealed record ExplorerCaptureOperation(long Epoch, long WindowHandle, bool ForReturn, Guid CorrelationId, long StartedAt);
        private sealed record ExplorerCaptureCompletion(ExplorerCaptureOperation Operation, string? Directory, string? FailureKind);
        private readonly Func<long, string?> _captureExplorerDirectory = CaptureExplorerDirectory;
        private readonly Action<Action> _runExplorerWork = work => { _ = Task.Run(work); };
        private readonly Action<Action> _deferExplorerDelivery;
        private readonly Func<long, bool> _isExplorerReturnForeground = window =>
            NativeMethods.IsForegroundWindowForTarget(new IntPtr(window));
        private readonly NativeMethods.WinEventDelegate _foregroundCallback;
        private readonly NativeMethods.WinEventDelegate _fileDialogWindowCallback;
        private readonly NativeMethods.WinEventDelegate _desktopWindowDestroyCallback;
        private IntPtr _foregroundHook;
        private IntPtr _desktopWindowDestroyHook;
        private uint _desktopProcessId;
        private IntPtr _fileDialogCreateHook;
        private IntPtr _fileDialogDestroyHook;
        private IntPtr _fileDialogShowHook;
        private IntPtr _fileDialogHideHook;
        private IntPtr _fileDialogLocationHook;
        private IntPtr _fileDialogNameHook;
        private IntPtr _directoryOpusSelectionHook;
        private IntPtr _directoryOpusFocusHook;
        private IntPtr _taskbarOverlayMoveSizeEndHook;
        private bool _optionalHooksStopped;
        private bool _pointerMonitorStopped;
        private bool _pointerMonitorTimerActive;
        private readonly object _pointerMonitorGate = new();
        private readonly HashSet<long> _pointerMonitoredSurfaces = new();
        private readonly HashSet<long> _nonPointerMonitoredWindows = new();
        private readonly HashSet<Guid> _pointerMonitorContextMenuSessions = new();
        private Func<uint, IntPtr>? _installOptionalHookForTest;
        private Action<IntPtr>? _uninstallOptionalHookForTest;
        private Func<uint, uint, bool>? _setTimerForTest;
        private Func<uint, bool>? _killTimerForTest;
        private Func<long, bool>? _isWindowVisibleForTest;
        private Action? _elevatedDemandForTest;
        private ForegroundContext? _pendingClipboardSource;
        private readonly CenteredResizeRecovery _centeredResizeRecovery = new();
        private readonly System.Collections.Concurrent.ConcurrentQueue<(IntPtr Root, CenteredResizeReplayResult Replay)> _resizeCompletions = new();
        private Task _capturePublishTail = Task.CompletedTask;
        private int _capturePublishPending;
        private readonly object _clipboardPublicationGate = new();
        private long _capturePublishRetainedBytes;
        private static readonly ForegroundContext EmptyClipboardCaptureSource = new(0, 0, 0, "", "");
        internal (int Pending, long RetainedBytes) ClipboardPublicationState
        {
            get { lock (_clipboardPublicationGate) return (_capturePublishPending, _capturePublishRetainedBytes); }
        }
        private int _clipboardReadAttempts;
        private uint? _suppressedClipboardSequence;
        private bool _clipboardSequenceChangedDuringRead;
        private bool _primaryPointerDown;
        private bool _secondaryPointerDown;
        private int _fileDialogStructureRetryPosted;
        private int _directoryOpusSourceRefreshPosted;
        private long _pendingDirectoryOpusSourceRefreshWindow;
        private bool _directoryOpusSourceRefreshTimerActive;
        private ulong _platformEventSequence;

        private ulong NextPlatformEventSequence() => ++_platformEventSequence;
        private ClipboardHotKeyRegistration _hotKeyRegistration = null!;
        private ClipboardHotKeyRegistration _quickLaunchHotKeyRegistration = null!;
        private ClipboardHotKeyRegistration? _queueCollectHotKeyRegistration;
        private ClipboardHotKeyRegistration? _queuePasteNextHotKeyRegistration;
        private ClipboardHotKeyRegistration? _queuePastePreviousHotKeyRegistration;
        private ClipboardHotKeyRegistration? _quickPasteHotKeyRegistration;
        private readonly ClipboardHotKeyRegistration?[] _numberKeyHotKeyRegistrations = new ClipboardHotKeyRegistration?[10];
        private ClipboardPasteKeyMode _pasteKeyMode = ClipboardPasteKeyMode.Auto;
        private ClipboardImagePasteFallbackMode _imagePasteFallbackMode = ClipboardImagePasteFallbackMode.Auto;
        private DelayedImageClipboardSession? _delayedClipboardRender;
        // Event-thread owned: the clipboard holds a running paste's delayed image formats.
        private bool _delayedImageProbeActive;
        private bool _clipboardUpdateDeferred;
        private bool _ctrlVHotkeyConflict;
        private bool _shiftInsertHotkeyConflict;
        private ClipboardAppRuleSet _clipboardAppRules = ClipboardAppRuleSet.Empty;
        private readonly ClipboardDoubleTapTracker _clipboardDoubleTap = new();
        private readonly ClipboardMiddleMouseTracker _clipboardMiddleMouse = new();
        private bool _middleMouseTimerActive;
        private readonly ClipboardQuickPasteSessionTracker _quickPasteSession = new();
        private ClipboardQuickPasteWheelMonitor? _quickPasteWheel;
        private bool _globalNumberKeysEnabled;
        private readonly ClipboardHotKeyDebouncer _clipboardHotKeyDebouncer = new();
        private readonly QuickLaunchKeyboardGesture _quickLaunchKeyboardGesture = new();
        private readonly IntPtr _quickLaunchGestureWindow;
        private long _quickLaunchGestureResetGeneration;
        private LowLevelKeyboardMonitor? _quickLaunchKeyboardMonitor;
        private QuickLaunchTriggerBinding _quickLaunchTrigger = new(
            QuickLaunchTriggerKind.DoubleControl,
            "双击 Ctrl",
            null);
        private bool _quickLaunchTriggerEnabled = true;
        private bool _quickLaunchRecording;
        private bool _fileDialogSearchEnabled;
        private bool _autoQuickSwitchEnabled;
        private FileDialogSearchHostSnapshot? _activeFileDialogSearchHost;
        private AutoQuickSwitchDirectorySource? _publishedFileDialogSearchSource;
        private bool _fileDialogSearchHostVisible;
        private long _fileDialogRecognitionWindowHandle;
        private long _fileDialogRecognitionStartedAt;
        private long _directorySourceRecognitionStartedAt;
        private long _directorySourceRecognitionWindowHandle;
        private PlaceFileDialogSearchWindowCommand? _fileDialogSearchPlacement;
        private PlaceTaskbarProgressOverlayCommand? _taskbarOverlayPlacement;
        private Guid? _taskbarOverlayCorrelationId;
        private string? _taskbarOverlayAppliedBounds;
        private ClipboardCaptureExclusions _captureExclusions = ClipboardCaptureExclusions.Create(
            ["KeePass.exe", "1Password.exe", "Bitwarden.exe"]);
        private readonly DesktopTrayController _desktopTray = new();
        private ClipboardCaptureLimits _captureLimits = ClipboardCaptureLimits.Default;
        private readonly ClipboardContentOperations _clipboardContent = ClipboardContentOperations.Windows(new ForegroundContextProvider());
        private readonly Lazy<ClipboardStagingDirectory> _clipboardStaging = new(() => ClipboardStagingDirectory.Create(ClipboardStagingDirectory.DefaultRoot));
        internal Task ClipboardPublication => _capturePublishTail;

        public bool ClipboardHotKeyAvailable => _hotKeyRegistration?.IsAvailable == true;
        public QuickLaunchKeyboardHealthChangedEvent? QuickLaunchKeyboardHealthSnapshot => _quickLaunchKeyboardMonitor?.HealthSnapshot;
        public bool QuickLaunchHotKeyAvailable => _quickLaunchTriggerEnabled && !_quickLaunchRecording &&
            (_quickLaunchTrigger.Kind == QuickLaunchTriggerKind.DoubleControl
                ? _quickLaunchKeyboardMonitor?.IsInstalled == true
                : _quickLaunchHotKeyRegistration?.IsAvailable == true);

        private readonly NativeContextMenuCoordinator? _contextMenus;
        private readonly Func<IntPtr, bool>? _queueWindowGeometry;
        private readonly int _threadId;

        public EventWindow(
            ChannelWriter<WindowsPlatformEvent> events,
            ForegroundContextProvider foregroundContextProvider,
            IElevatedDirectoryNavigationChannel elevatedDirectoryNavigation,
            IPlatformLog log,
            ClipboardCaptureDropDiagnosticGate clipboardCaptureDropDiagnosticGate,
            NativeContextMenuCoordinator? contextMenus = null, int? clipboardConsumerProcessId = null,
            WindowMaterialOwner? windowMaterials = null,
            Func<IntPtr, bool>? queueWindowGeometry = null)
        {
            _threadId = Environment.CurrentManagedThreadId;
            _events = events;
            _foregroundContextProvider = foregroundContextProvider;
            _elevatedDirectoryNavigation = elevatedDirectoryNavigation;
            _log = log;
            _clipboardCaptureDropDiagnosticGate = clipboardCaptureDropDiagnosticGate;
            _contextMenus = contextMenus;
            _windowMaterials = windowMaterials;
            _consumerProcessId = clipboardConsumerProcessId is > 0 ? (uint)clipboardConsumerProcessId.Value : 0;
            _foregroundCallback = OnForegroundChanged;
            _queueWindowGeometry = queueWindowGeometry;
            _fileDialogWindowCallback = OnFileDialogWindowChanged;
            _desktopWindowDestroyCallback = OnDesktopWindowDestroyed;
            _desktopProcessId = _consumerProcessId;
            _clipboardCapture = CreateClipboardCaptureOperations();
            _clipboardContent = ClipboardContentOperations.Windows(foregroundContextProvider);
            _clipboardStaging = new(() => ClipboardStagingDirectory.Create(ClipboardStagingDirectory.DefaultRoot, clipboardConsumerProcessId));
            ClipboardStagingDirectory.Recover(ClipboardStagingDirectory.DefaultRoot, log);
            _deferExplorerDelivery = delivery =>
            {
                _ = NativeMethods.PostMessage(Handle, WmDirectorySourceResolved, IntPtr.Zero, IntPtr.Zero);
            };
            CreateHandle(new CreateParams
            {
                Caption = "NxTools.PlatformHost.Events",
                Parent = HwndMessage
            });
            if (!NativeMethods.AddClipboardFormatListener(Handle))
            {
                throw new Win32Exception(Marshal.GetLastWin32Error());
            }
            _foregroundHook = NativeMethods.SetWinEventHook(
                EventSystemForeground,
                EventSystemForeground,
                IntPtr.Zero,
                _foregroundCallback,
                0,
                0,
                WineventOutOfContext);
            if (_foregroundHook == IntPtr.Zero)
            {
                _ = NativeMethods.RemoveClipboardFormatListener(Handle);
                throw new Win32Exception(Marshal.GetLastWin32Error());
            }
            _desktopEnvironment = new((value, token) => _events.WriteAsync(value, token), _log);
            _desktopShortcuts = new((value, token) => _events.WriteAsync(value, token), _log);
            SystemEvents.DisplaySettingsChanged += OnSystemDisplaySettingsChanged;
            SystemEvents.UserPreferenceChanged += OnSystemUserPreferenceChanged;
            SystemEvents.PowerModeChanged += OnSystemPowerModeChanged;
            SystemEvents.SessionSwitch += OnSystemSessionSwitch;
            _systemMotion.Refresh(out _);
            _systemTheme.Refresh(out _);
            _systemMaterial.Refresh(out var materialSnapshot);
            _windowMaterials?.UpdateCapabilities(materialSnapshot);
            _hotKeyRegistration = new ClipboardHotKeyRegistration(
                new NativeClipboardHotKeyRegistrar(() => Handle, ClipboardHotKeyId),
                new ClipboardHotKeyBinding(ModAlt, VkC, "Alt+C"));
            var hotKeyInitialization = _hotKeyRegistration.Initialize();
            if (!hotKeyInitialization.Success)
            {
                Console.Error.WriteLine(hotKeyInitialization.Error);
            }
            _quickLaunchHotKeyRegistration = new ClipboardHotKeyRegistration(
                new NativeClipboardHotKeyRegistrar(() => Handle, QuickLaunchHotKeyId),
                new ClipboardHotKeyBinding(ModAlt, VkSpace, "Alt+Space"));
            _queueCollectHotKeyRegistration = new ClipboardHotKeyRegistration(
                new NativeClipboardHotKeyRegistrar(() => Handle, QueueCollectHotKeyId),
                new ClipboardHotKeyBinding(0x0002 | 0x0004, VkC, "Ctrl+Shift+C"));
            _queuePasteNextHotKeyRegistration = new ClipboardHotKeyRegistration(
                new NativeClipboardHotKeyRegistrar(() => Handle, QueuePasteNextHotKeyId),
                new ClipboardHotKeyBinding(0x0002 | 0x0004, 0x56, "Ctrl+Shift+V"));
            _queuePastePreviousHotKeyRegistration = new ClipboardHotKeyRegistration(
                new NativeClipboardHotKeyRegistrar(() => Handle, QueuePastePreviousHotKeyId),
                new ClipboardHotKeyBinding(0x0002 | 0x0004, 0x42, "Ctrl+Shift+B"));
            _quickPasteHotKeyRegistration = new ClipboardHotKeyRegistration(
                new NativeClipboardHotKeyRegistrar(() => Handle, QuickPasteHotKeyId, allowRepeat: true),
                new ClipboardHotKeyBinding(ModAlt, 0x51, "Alt+Q"));
            for (var index = 0; index < 10; index++)
            {
                var digit = index == 9 ? 0 : index + 1;
                var vk = (uint)('0' + digit);
                _numberKeyHotKeyRegistrations[index] = new ClipboardHotKeyRegistration(
                    new NativeClipboardHotKeyRegistrar(() => Handle, NumberKeyHotKeyIdBase + index),
                    new ClipboardHotKeyBinding(0x0002, vk, $"Ctrl+{digit}"));
            }
            _quickLaunchGestureWindow = Handle;
            ResetQuickLaunchGesture();
            _quickPasteWheel = new ClipboardQuickPasteWheelMonitor(OnQuickPasteWheel, _log);
            _quickLaunchKeyboardMonitor = new LowLevelKeyboardMonitor(
                OnGlobalKeyDown,
                OnGlobalKeyUp,
                healthChanged: health => _events.TryWrite(health),
                log: _log,
                keyDownSwallow: OnGlobalKeyDownSwallow);
            SyncDesktopDestroyHook();

            ProcessForeground(_foregroundContextProvider.Capture());
        }

        // Isolated caller seam: no HWND, hooks, clipboard listener, COM or global input.
        internal EventWindow(
            ChannelWriter<WindowsPlatformEvent> events,
            IPlatformLog log,
            Func<long, string?> captureExplorerDirectory,
            Action<Action> runExplorerWork,
            Action<Action> deferExplorerDelivery,
            Func<long, bool> isReturnForeground,
            IElevatedDirectoryNavigationChannel? elevatedDirectoryNavigation = null,
            Func<IntPtr, bool>? queueWindowGeometry = null)
        {
            _events = events;
            _log = log;
            _foregroundContextProvider = new ForegroundContextProvider();
            _queueWindowGeometry = queueWindowGeometry;
            _elevatedDirectoryNavigation = elevatedDirectoryNavigation!;
            _clipboardCaptureDropDiagnosticGate = new();
            _foregroundCallback = OnForegroundChanged;
            _fileDialogWindowCallback = OnFileDialogWindowChanged;
            _desktopWindowDestroyCallback = OnDesktopWindowDestroyed;
            _captureExplorerDirectory = captureExplorerDirectory;
            _runExplorerWork = runExplorerWork;
            _deferExplorerDelivery = deferExplorerDelivery;
            _isExplorerReturnForeground = isReturnForeground;
            _clipboardCapture = CreateClipboardCaptureOperations();
            _autoQuickSwitch.Configure(true);
        }

        private static string? CaptureExplorerDirectory(long windowHandle) =>
            ExplorerWindowAdapter.TryGetCurrentDirectory(windowHandle, out var directory, out _)
                ? directory : null;

        internal void ObserveExplorerDirectorySource(DirectoryNavigationContext source, string processName)
        {
            CancelExplorerDirectoryCapture("superseded");
            _autoQuickSwitch.ObserveDirectorySource(source, DirectorySourceDisplayName(processName, source));
            _explorerSource = source;
            _explorerSourceNeedsCapture = true;
            QueueExplorerDirectoryResolution(source.WindowHandle);
        }

        public Task<WindowsCommandResult> EnqueuePaste(
            ClipboardPastePayload command,
            Guid correlationId,
            CancellationToken cancellationToken)
        {
            var completion = new TaskCompletionSource<WindowsCommandResult>(
                TaskCreationOptions.RunContinuationsAsynchronously);
            _pasteRequests.Enqueue(new PasteRequest(command, correlationId, cancellationToken, completion));
            if (!NativeMethods.PostMessage(Handle, WmExecutePaste, IntPtr.Zero, IntPtr.Zero))
            {
                completion.TrySetResult(new WindowsCommandResult(false, "Failed to schedule paste on the Windows thread."));
            }
            return completion.Task;
        }

        public Task<WindowsCommandResult> EnqueueClipboardConfiguration(
            ConfigureClipboardCommand command,
            Guid correlationId,
            CancellationToken cancellationToken)
        {
            var completion = new TaskCompletionSource<WindowsCommandResult>(
                TaskCreationOptions.RunContinuationsAsynchronously);
            _configurationRequests.Enqueue(new ClipboardConfigurationRequest(
                command, correlationId, cancellationToken, completion));
            if (!NativeMethods.PostMessage(Handle, WmConfigureClipboard, IntPtr.Zero, IntPtr.Zero))
            {
                completion.TrySetResult(new WindowsCommandResult(
                    false, "Failed to schedule clipboard configuration on the Windows thread."));
            }
            return completion.Task;
        }

        public Task<WindowsCommandResult> EnqueueClipboardHotKeyRecording(
            SetClipboardHotKeyRecordingCommand command,
            CancellationToken cancellationToken)
        {
            var completion = new TaskCompletionSource<WindowsCommandResult>(
                TaskCreationOptions.RunContinuationsAsynchronously);
            _hotKeyRecordingRequests.Enqueue(new ClipboardHotKeyRecordingRequest(
                command, cancellationToken, completion));
            if (!NativeMethods.PostMessage(
                    Handle, WmSetClipboardHotKeyRecording, IntPtr.Zero, IntPtr.Zero))
            {
                completion.TrySetResult(new WindowsCommandResult(
                    false, "Failed to schedule clipboard hotkey recording on the Windows thread."));
            }
            return completion.Task;
        }

        public Task<WindowsCommandResult> EnqueueQuickLaunchConfiguration(
            ConfigureQuickLaunchCommand command,
            Guid correlationId,
            CancellationToken cancellationToken)
        {
            var completion = new TaskCompletionSource<WindowsCommandResult>(
                TaskCreationOptions.RunContinuationsAsynchronously);
            _quickLaunchConfigurationRequests.Enqueue(new QuickLaunchConfigurationRequest(
                command, correlationId, cancellationToken, completion));
            if (!NativeMethods.PostMessage(Handle, WmConfigureQuickLaunch, IntPtr.Zero, IntPtr.Zero))
            {
                completion.TrySetResult(new WindowsCommandResult(
                    false, "Failed to schedule quick-launch configuration on the Windows thread."));
            }
            return completion.Task;
        }

        public Task<WindowsCommandResult> EnqueueQuickLaunchHotKeyRecording(
            SetQuickLaunchHotKeyRecordingCommand command,
            CancellationToken cancellationToken)
        {
            var completion = new TaskCompletionSource<WindowsCommandResult>(
                TaskCreationOptions.RunContinuationsAsynchronously);
            _quickLaunchHotKeyRecordingRequests.Enqueue(new QuickLaunchHotKeyRecordingRequest(
                command, cancellationToken, completion));
            if (!NativeMethods.PostMessage(
                    Handle, WmSetQuickLaunchHotKeyRecording, IntPtr.Zero, IntPtr.Zero))
            {
                completion.TrySetResult(new WindowsCommandResult(
                    false, "Failed to schedule quick-launch hotkey recording on the Windows thread."));
            }
            return completion.Task;
        }

        public void RequestStop()
        {
            CancelClipboardPauseRequests();
            StopFileDropReads();
            _ = NativeMethods.PostMessage(Handle, WmClose, IntPtr.Zero, IntPtr.Zero);
        }

        public Task<WindowsCommandResult> EnqueueDesktopShellConfiguration(
            ConfigureDesktopShellCommand command,
            Guid correlationId,
            CancellationToken cancellationToken)
        {
            var completion = new TaskCompletionSource<WindowsCommandResult>(
                TaskCreationOptions.RunContinuationsAsynchronously);
            _desktopShellConfigurationRequests.Enqueue(new DesktopShellConfigurationRequest(
                command, correlationId, cancellationToken, completion));
            if (!NativeMethods.PostMessage(Handle, WmConfigureDesktopShell, IntPtr.Zero, IntPtr.Zero))
            {
                var errorCode = Marshal.GetLastWin32Error();
                completion.TrySetResult(new WindowsCommandResult(
                    false,
                    "Failed to schedule desktop-shell configuration on the Windows thread.",
                    NativeErrorCode: errorCode,
                    Data: "windows_shell_enqueue_failed"));
                WriteDesktopShellDiagnostic("error", "desktop_shell.enqueue_failed", correlationId,
                    new Dictionary<string, object?>
                    {
                        ["stage"] = "enqueue",
                        ["native_error_code"] = errorCode
                    });
            }
            else
            {
                WriteDesktopShellDiagnostic("info", "desktop_shell.accepted", correlationId,
                    new Dictionary<string, object?> { ["stage"] = "accepted" });
            }
            return completion.Task;
        }

        public void TrackFileDialogSearchPlacement(
            PlaceFileDialogSearchWindowCommand command)
        {
            Volatile.Write(ref _fileDialogSearchPlacement, command);
            RegisterNonPointerMonitoredWindow(command.WindowHandle);
        }

        public void TrackTaskbarOverlayPlacement(
            PlaceTaskbarProgressOverlayCommand command,
            Guid correlationId,
            string? appliedBounds)
        {
            Volatile.Write(ref _taskbarOverlayPlacement, command);
            _taskbarOverlayCorrelationId = correlationId;
            _taskbarOverlayAppliedBounds = appliedBounds;
            RegisterNonPointerMonitoredWindow(command.WindowHandle);
            RequestSyncOptionalWindowEventHooks();
        }

        public void TrackTaskbarOverlayVisibility(
            SetTaskbarProgressOverlayVisibilityCommand command)
        {
            var placement = Volatile.Read(ref _taskbarOverlayPlacement);
            if (placement?.WindowHandle == command.WindowHandle)
            {
                Volatile.Write(
                    ref _taskbarOverlayPlacement,
                    placement with { Visible = command.Visible });
            }
        }

        public void ForgetTaskbarOverlayPlacement(long windowHandle)
        {
            var placement = Volatile.Read(ref _taskbarOverlayPlacement);
            if (placement?.WindowHandle != windowHandle ||
                !ReferenceEquals(
                    Interlocked.CompareExchange(ref _taskbarOverlayPlacement, null, placement),
                    placement))
            {
                return;
            }
            _taskbarOverlayCorrelationId = null;
            _taskbarOverlayAppliedBounds = null;
            RetirePointerMonitorWindow(windowHandle);
            RequestSyncOptionalWindowEventHooks();
        }

        public void ForgetAllTaskbarOverlayPlacements()
        {
            var placement = Interlocked.Exchange(ref _taskbarOverlayPlacement, null);
            if (placement is null)
            {
                return;
            }
            _taskbarOverlayCorrelationId = null;
            _taskbarOverlayAppliedBounds = null;
            RetirePointerMonitorWindow(placement.WindowHandle);
            RequestSyncOptionalWindowEventHooks();
        }

        public void SetDesktopProcessId(uint processId)
        {
            if (Volatile.Read(ref _desktopProcessId) == processId)
            {
                return;
            }
            Volatile.Write(ref _desktopProcessId, processId);
            if (_optionalHooksStopped || Handle == IntPtr.Zero)
            {
                return;
            }
            if (Environment.CurrentManagedThreadId == _threadId)
            {
                SyncDesktopDestroyHook();
            }
            else
            {
                _ = NativeMethods.PostMessage(Handle, WmSyncDesktopDestroyHook, IntPtr.Zero, IntPtr.Zero);
            }
        }

        private void SyncDesktopDestroyHook()
        {
            if (_desktopWindowDestroyHook != IntPtr.Zero)
            {
                _ = NativeMethods.UnhookWinEvent(_desktopWindowDestroyHook);
                _desktopWindowDestroyHook = IntPtr.Zero;
            }
            if (_optionalHooksStopped || Handle == IntPtr.Zero)
            {
                return;
            }
            var desktopProcessId = Volatile.Read(ref _desktopProcessId);
            if (desktopProcessId == 0)
            {
                return;
            }
            // Process-scoped hook receives only our own desktop process window destruction events,
            // guaranteeing deterministic HWND retirement with zero system-wide idle wakeups.
            _desktopWindowDestroyHook = NativeMethods.SetWinEventHook(
                EventObjectDestroy,
                EventObjectDestroy,
                IntPtr.Zero,
                _desktopWindowDestroyCallback,
                desktopProcessId,
                0,
                WineventOutOfContext);
        }

        private void OnDesktopWindowDestroyed(
            IntPtr hWinEventHook,
            uint eventType,
            IntPtr window,
            int objectId,
            int childId,
            uint threadId,
            uint eventTime)
        {
            if (eventType != EventObjectDestroy || objectId != ObjIdWindow || childId != 0 || window == IntPtr.Zero)
            {
                return;
            }
            var handle = window.ToInt64();
            _windowMaterials?.RetireWindow(handle);
            RetirePointerMonitorWindow(handle);
        }

        internal void ConfigureOnDemandSeamsForTest(
            Func<uint, IntPtr>? installHook = null,
            Action<IntPtr>? uninstallHook = null,
            Func<uint, uint, bool>? setTimer = null,
            Func<uint, bool>? killTimer = null,
            Func<long, bool>? isWindowVisible = null,
            Action? elevatedDemand = null,
            bool fileDialogSearchEnabled = false,
            bool autoQuickSwitchEnabled = false)
        {
            _installOptionalHookForTest = installHook;
            _uninstallOptionalHookForTest = uninstallHook;
            _setTimerForTest = setTimer;
            _killTimerForTest = killTimer;
            _isWindowVisibleForTest = isWindowVisible;
            _elevatedDemandForTest = elevatedDemand;
            _fileDialogSearchEnabled = fileDialogSearchEnabled;
            _autoQuickSwitchEnabled = autoQuickSwitchEnabled;
            SyncOptionalWindowEventHooks();
            SyncPointerMonitor();
        }

        internal int ActiveOptionalWindowHookCountForTest
        {
            get
            {
                var count = 0;
                if (_fileDialogCreateHook != IntPtr.Zero) count++;
                if (_fileDialogDestroyHook != IntPtr.Zero) count++;
                if (_fileDialogShowHook != IntPtr.Zero) count++;
                if (_fileDialogHideHook != IntPtr.Zero) count++;
                if (_fileDialogLocationHook != IntPtr.Zero) count++;
                if (_directoryOpusSelectionHook != IntPtr.Zero) count++;
                if (_fileDialogNameHook != IntPtr.Zero) count++;
                if (_directoryOpusFocusHook != IntPtr.Zero) count++;
                if (_taskbarOverlayMoveSizeEndHook != IntPtr.Zero) count++;
                return count;
            }
        }

        internal bool IsPointerMonitorTimerActiveForTest => _pointerMonitorTimerActive;

        internal void SetFileDialogAndSwitchEnabledForTest(bool fileDialogSearchEnabled, bool autoQuickSwitchEnabled)
        {
            _fileDialogSearchEnabled = fileDialogSearchEnabled;
            _autoQuickSwitchEnabled = autoQuickSwitchEnabled;
            SyncOptionalWindowEventHooks();
        }

        internal void RegisterNonPointerMonitoredWindow(long windowHandle)
        {
            if (windowHandle == 0) return;
            lock (_pointerMonitorGate)
            {
                _nonPointerMonitoredWindows.Add(windowHandle);
                _pointerMonitoredSurfaces.Remove(windowHandle);
            }
            RequestSyncPointerMonitor();
        }

        internal void SetPointerMonitorSurface(long windowHandle, bool visible)
        {
            if (windowHandle == 0) return;
            lock (_pointerMonitorGate)
            {
                if (!visible)
                {
                    _pointerMonitoredSurfaces.Remove(windowHandle);
                }
                else if (!_nonPointerMonitoredWindows.Contains(windowHandle))
                {
                    _pointerMonitoredSurfaces.Add(windowHandle);
                }
            }
            RequestSyncPointerMonitor();
        }

        internal void SetContextMenuPointerMonitor(Guid sessionId, bool active)
        {
            lock (_pointerMonitorGate)
            {
                if (active) _pointerMonitorContextMenuSessions.Add(sessionId);
                else _pointerMonitorContextMenuSessions.Remove(sessionId);
            }
            RequestSyncPointerMonitor();
        }

        internal void ResetPointerMonitorForNewSession()
        {
            lock (_pointerMonitorGate)
            {
                _pointerMonitoredSurfaces.Clear();
                _pointerMonitorContextMenuSessions.Clear();
                _nonPointerMonitoredWindows.Clear();
            }
            RequestSyncPointerMonitor();
        }

        internal void RetirePointerMonitorWindow(long windowHandle)
        {
            if (windowHandle == 0) return;
            var changed = false;
            lock (_pointerMonitorGate)
            {
                changed |= _pointerMonitoredSurfaces.Remove(windowHandle);
                _nonPointerMonitoredWindows.Remove(windowHandle);
            }
            if (changed) SyncPointerMonitor();
        }

        private void RequestSyncOptionalWindowEventHooks()
        {
            if (_optionalHooksStopped) return;
            if (Handle != IntPtr.Zero && Environment.CurrentManagedThreadId == _threadId)
            {
                SyncOptionalWindowEventHooks();
                return;
            }
            if (Handle == IntPtr.Zero)
            {
                if (_installOptionalHookForTest is not null) SyncOptionalWindowEventHooks();
                return;
            }
            _ = NativeMethods.PostMessage(Handle, WmSyncOptionalHooks, IntPtr.Zero, IntPtr.Zero);
        }

        private void RequestSyncPointerMonitor()
        {
            if (_pointerMonitorStopped) return;
            if (Handle != IntPtr.Zero && Environment.CurrentManagedThreadId == _threadId)
            {
                SyncPointerMonitor();
                return;
            }
            if (Handle == IntPtr.Zero)
            {
                if (_setTimerForTest is not null) SyncPointerMonitor();
                return;
            }
            _ = NativeMethods.PostMessage(Handle, WmSyncPointerMonitor, IntPtr.Zero, IntPtr.Zero);
        }

        private void SyncPointerMonitor()
        {
            if (_pointerMonitorStopped) return;
            if (Handle == IntPtr.Zero && _setTimerForTest is null) return;
            bool needTimer;
            lock (_pointerMonitorGate)
            {
                needTimer = _pointerMonitoredSurfaces.Count > 0 || _pointerMonitorContextMenuSessions.Count > 0;
            }
            if (needTimer && !_pointerMonitorTimerActive)
            {
                var started = _setTimerForTest is not null
                    ? _setTimerForTest(PointerMonitorTimerId, PointerMonitorIntervalMs)
                    : NativeMethods.SetTimer(
                        Handle,
                        (UIntPtr)PointerMonitorTimerId,
                        PointerMonitorIntervalMs,
                        IntPtr.Zero) != UIntPtr.Zero;
                if (started)
                {
                    _pointerMonitorTimerActive = true;
                    _primaryPointerDown = NativeMethods.IsPointerButtonDown(0x01);
                    _secondaryPointerDown = NativeMethods.IsPointerButtonDown(0x02);
                    MaybeEnsureElevatedDemand(_foregroundContextProvider.Capture());
                }
            }
            else if (!needTimer && _pointerMonitorTimerActive)
            {
                _ = _killTimerForTest is not null
                    ? _killTimerForTest(PointerMonitorTimerId)
                    : NativeMethods.KillTimer(Handle, (UIntPtr)PointerMonitorTimerId);
                _pointerMonitorTimerActive = false;
                _primaryPointerDown = false;
                _secondaryPointerDown = false;
            }
        }

        protected override void WndProc(ref Message message)
        {
            switch (message.Msg)
            {
                case WmFlushContextMenuPointer:
                    MonitorPointerPress();
                    return;
                case WmClipboardUpdate:
                    HandleClipboardUpdate();
                    return;
                case WmRenderFormat:
                    _delayedClipboardRender?.HandleRenderFormat((uint)message.WParam.ToInt64());
                    return;
                case WmRenderAllFormats:
                    _delayedClipboardRender?.HandleRenderAllFormats(Handle);
                    return;
                case WmDestroyClipboard:
                    Interlocked.Exchange(ref _delayedClipboardRender, null)?.Dispose();
                    // The next owner's content arrives with its own WM_CLIPBOARDUPDATE.
                    _delayedImageProbeActive = false;
                    _clipboardUpdateDeferred = false;
                    return;
                case WmHotKey when message.WParam.ToInt32() == ClipboardHotKeyId:
                    if (_clipboardHotKeyDebouncer.TryAccept(Environment.TickCount64))
                    {
                        PublishPanelRequest();
                    }
                    return;
                case WmHotKey when message.WParam.ToInt32() == QuickLaunchHotKeyId:
                    PublishQuickLaunchPanelRequest(QuickLaunchSummonTrigger.HotKey);
                    return;
                case WmHotKey when message.WParam.ToInt32() == QueueCollectHotKeyId:
                    PublishClipboardQueueHotKeyRequest("collect_selection");
                    return;
                case WmHotKey when message.WParam.ToInt32() == QueuePasteNextHotKeyId:
                    RequestClipboardQueueStep("paste_next");
                    return;
                case WmHotKey when message.WParam.ToInt32() == QueuePastePreviousHotKeyId:
                    RequestClipboardQueueStep("paste_previous");
                    return;
                case WmHotKey when message.WParam.ToInt32() == QuickPasteHotKeyId:
                    HandleQuickPasteTriggerHotKey();
                    return;
                case WmHotKey when message.WParam.ToInt32() is >= NumberKeyHotKeyIdBase and < NumberKeyHotKeyIdBase + 10:
                    PublishClipboardNumberKeyRequest((byte)(message.WParam.ToInt32() - NumberKeyHotKeyIdBase));
                    return;
                case WmClipboardDoubleTap:
                    if (_clipboardPause.IsEnabled && _clipboardHotKeyDebouncer.TryAccept(Environment.TickCount64))
                    {
                        PublishPanelRequest();
                    }
                    return;
                case WmClipboardQuickPasteHookAction:
                    HandleQuickPasteHookAction(message.WParam.ToInt32());
                    return;
                case WmTimer when message.WParam.ToInt64() == MiddleMouseTimerId:
                    SampleMiddleMouseTrigger();
                    return;
                case WmTimer when message.WParam.ToInt64() == RetryTimerId:
                    HandleClipboardRetry();
                    return;
                case WmTimer when message.WParam.ToInt64() == PointerMonitorTimerId:
                    MonitorPointerPress();
                    return;
                case WmTimer when message.WParam.ToInt64() == FileDialogRecognitionTimerId:
                    _ = NativeMethods.KillTimer(
                        Handle,
                        (UIntPtr)FileDialogRecognitionTimerId);
                    RetryFileDialogRecognition();
                    return;
                case WmTimer when message.WParam.ToInt64() == DirectorySourceRecognitionTimerId:
                    _ = NativeMethods.KillTimer(
                        Handle,
                        (UIntPtr)DirectorySourceRecognitionTimerId);
                    RetryDirectorySourceRecognition();
                    return;
                case WmTimer when message.WParam.ToInt64() == CenteredResizeRecoveryTimerId:
                    _ = NativeMethods.KillTimer(Handle, (UIntPtr)CenteredResizeRecoveryTimerId);
                    RetryCenteredResizeRecovery();
                    return;
                case WmCenteredResizeRecoveryRequested:
                    RegisterCenteredResizeRecovery(new IntPtr(message.LParam.ToInt64()));
                    return;
                case WmTimer when message.WParam.ToInt64() == DirectoryOpusSourceRefreshTimerId:
                    _ = NativeMethods.KillTimer(Handle, (UIntPtr)DirectoryOpusSourceRefreshTimerId);
                    _directoryOpusSourceRefreshTimerActive = false;
                    RefreshPendingDirectoryOpusSource();
                    return;
                case WmFileDialogGeometryChanged:
                    if (_fileDialogGeometryUpdateGate.TryTake(out var geometryRoot))
                    {
                        FollowFileDialogSearchWindow(geometryRoot);
                    }
                    return;
                case WmTaskbarOverlayChanged:
                case WmSettingChange:
                case WmDisplayChange:
                    ReapplyTaskbarOverlayPlacement();
                    if (message.Msg == WmTaskbarOverlayChanged)
                    {
                        return;
                    }
                    break;
                case 0x031E: // WM_DWMCOMPOSITIONCHANGED
                    RefreshSystemMotionPreference();
                    break;
                case WmRefreshSystemMotion:
                    RefreshSystemMotionPreference();
                    return;
                case WmTimer when message.WParam.ToInt64() == SystemMotionRetryTimerId:
                    PublishPendingSystemMotion();
                    return;
                case WmExecutePaste:
                    DrainPasteRequests();
                    return;
                case WmPasteClipboardStep:
                    RunPendingPasteClipboardStep();
                    return;
                case WmConfigureClipboard:
                    DrainClipboardConfigurationRequests();
                    return;
                case WmReadClipboardFileDrop:
                    DrainFileDropReads();
                    return;
                case WmSyncOptionalHooks:
                    SyncOptionalWindowEventHooks();
                    return;
                case WmSyncPointerMonitor:
                    SyncPointerMonitor();
                    return;
                case WmSyncDesktopDestroyHook:
                    SyncDesktopDestroyHook();
                    return;
                case WmClipboardPause:
                    DrainClipboardPauseRequests();
                    return;
                case WmSetClipboardHotKeyRecording:
                    DrainClipboardHotKeyRecordingRequests();
                    return;
                case WmConfigureQuickLaunch:
                    DrainQuickLaunchConfigurationRequests();
                    return;
                case WmSetQuickLaunchHotKeyRecording:
                    DrainQuickLaunchHotKeyRecordingRequests();
                    return;
                case WmConfigureDesktopShell:
                    DrainDesktopShellConfigurationRequests();
                    return;
                case WmQuickLaunchGesture:
                    HandleQuickLaunchGesture(0, message.LParam.ToInt64(), unchecked((uint)message.WParam.ToInt64()));
                    return;
                case ElevatedInputMessages.Gesture:
                    HandleQuickLaunchGesture(unchecked((int)(uint)message.WParam.ToInt64()),
                        message.LParam.ToInt64(), unchecked((uint)((ulong)message.WParam.ToInt64() >> 32)));
                    return;
                case ElevatedInputMessages.Unavailable:
                    (_elevatedDirectoryNavigation as IElevatedInputChannel)?.InputUnavailable(
                        message.WParam.ToInt32(), message.LParam.ToInt64());
                    return;
                case ElevatedInputMessages.PointerPressed:
                    HandleElevatedPointerPress(message.WParam.ToInt64(),
                        unchecked((int)(uint)message.LParam.ToInt64()),
                        unchecked((uint)((ulong)message.LParam.ToInt64() >> 32)));
                    return;
                case WmDirectorySourceResolved:
                    DrainResolvedDirectorySources();
                    return;
                case WmDirectoryOpusSourceRefresh:
                    Interlocked.Exchange(ref _directoryOpusSourceRefreshPosted, 0);
                    Volatile.Write(ref _pendingDirectoryOpusSourceRefreshWindow, message.WParam.ToInt64());
                    SchedulePendingDirectoryOpusSourceRefresh();
                    return;
                case WmFileDialogStructureChanged:
                    Interlocked.Exchange(
                        ref _fileDialogStructureRetryPosted,
                        0);
                    var changedRoot = message.LParam.ToInt64();
                    if (_fileDialogRecognitionRetry
                        .ShouldRetryForStructureChange(changedRoot))
                    {
                        RetryFileDialogRecognition();
                    }
                    else if ((_fileDialogSearchEnabled ||
                              _autoQuickSwitchEnabled) &&
                             NativeMethods.IsForegroundWindowForTarget(
                                 new IntPtr(changedRoot)))
                    {
                        ProcessForeground(
                            _foregroundContextProvider.Capture(
                                new IntPtr(changedRoot)));
                    }
                    return;
                case WmClose:
                    Stop();
                    return;
            }
            base.WndProc(ref message);
        }

        public bool RequestCenteredResizeRecovery(IntPtr rootWindow)
        {
            if (rootWindow == IntPtr.Zero)
            {
                return false;
            }
            if (NativeMethods.PostMessage(
                    Handle,
                    WmCenteredResizeRecoveryRequested,
                    IntPtr.Zero,
                    new IntPtr(rootWindow.ToInt64())))
            {
                return true;
            }
            var nativeErrorCode = Marshal.GetLastWin32Error();
            if (NativeMethods.TryGetPendingCenteredResize(rootWindow, out var snapshot))
            {
                WriteCenteredResizeDiagnostic(
                    "warning",
                    "download.window_resize_recovery_failed",
                    new CenteredResizeReplayResult(
                        true,
                        snapshot.CorrelationId,
                        snapshot.WindowHandle,
                        snapshot.StartedAtTimestamp,
                        snapshot.AttemptCount,
                        false,
                        true,
                        nativeErrorCode),
                    "recovery_request_unavailable");
            }
            return false;
        }

        private void RegisterCenteredResizeRecovery(IntPtr rootWindow)
        {
            while (_resizeCompletions.TryDequeue(out var completed))
            {
                if (NativeMethods.TryGetPendingCenteredResize(completed.Root, out var live))
                    _centeredResizeRecovery.TrackPending(live);
                var decision = _centeredResizeRecovery.Observe(completed.Root, completed.Replay);
                HandleCenteredResizeRecoveryDecision(completed.Replay, decision);
            }
            if (NativeMethods.TryGetPendingCenteredResize(rootWindow, out var snapshot))
            {
                _centeredResizeRecovery.TrackPending(snapshot);
                ScheduleCenteredResizeRecoveryTimer();
            }
        }

        internal void CompleteWindowGeometry(IntPtr rootWindow, CenteredResizeReplayResult replay)
        {
            if (replay.HadPendingResize) _resizeCompletions.Enqueue((rootWindow, replay));
            _ = RequestCenteredResizeRecovery(rootWindow);
        }

        private void RetryCenteredResizeRecovery()
        {
            foreach (var rootWindow in _centeredResizeRecovery.PendingRoots)
            {
                RetryCenteredResizeForRoot(rootWindow);
            }
            ScheduleCenteredResizeRecoveryTimer();
        }

        internal void RetryCenteredResizeForRoot(IntPtr rootWindow)
        {
            if (!NativeMethods.TryGetPendingCenteredResize(rootWindow, out var snapshot))
            {
                _centeredResizeRecovery.Cancel(rootWindow);
                ScheduleCenteredResizeRecoveryTimer();
                return;
            }

            _centeredResizeRecovery.TrackPending(snapshot);
            var waitDecision = _centeredResizeRecovery.WaitForMoveEnd(
                rootWindow,
                Stopwatch.GetTimestamp(),
                NativeMethods.IsDraggingOrSizing(new IntPtr(snapshot.WindowHandle)));
            if (waitDecision == CenteredResizeRecoveryDecision.WaitingForMoveEnd)
            {
                ScheduleCenteredResizeRecoveryTimer();
                return;
            }
            if (waitDecision == CenteredResizeRecoveryDecision.TimedOut)
            {
                NativeMethods.CancelPendingCenteredResize(rootWindow, snapshot.CorrelationId, snapshot.Generation);
                WriteCenteredResizeDiagnostic(
                    "warning",
                    "download.window_resize_recovery_failed",
                    new CenteredResizeReplayResult(
                        true,
                        snapshot.CorrelationId,
                        snapshot.WindowHandle,
                        snapshot.StartedAtTimestamp,
                        snapshot.AttemptCount,
                        false,
                        false,
                        null),
                    "move_end_timeout");
                ScheduleCenteredResizeRecoveryTimer();
                return;
            }
            if (waitDecision != CenteredResizeRecoveryDecision.Retry)
            {
                return;
            }

            if (snapshot.AttemptCount >= CenteredResizeRecovery.MaximumAttempts)
            {
                NativeMethods.CancelPendingCenteredResize(rootWindow, snapshot.CorrelationId, snapshot.Generation);
                _centeredResizeRecovery.Cancel(rootWindow);
                ScheduleCenteredResizeRecoveryTimer();
                LogCenteredResizeRecoveryTerminal(new(true, snapshot.CorrelationId, snapshot.WindowHandle,
                    snapshot.StartedAtTimestamp, snapshot.AttemptCount, false, false, null) { Generation = snapshot.Generation },
                    CenteredResizeRecoveryDecision.Exhausted);
                return;
            }
            _ = _queueWindowGeometry?.Invoke(rootWindow);
        }

        private void HandleCenteredResizeRecoveryDecision(
            CenteredResizeReplayResult replay,
            CenteredResizeRecoveryDecision decision)
        {
            if (decision is CenteredResizeRecoveryDecision.Completed or
                CenteredResizeRecoveryDecision.Failed or
                CenteredResizeRecoveryDecision.Exhausted)
            {
                if (decision is CenteredResizeRecoveryDecision.Failed or CenteredResizeRecoveryDecision.Exhausted)
                {
                    NativeMethods.CancelPendingCenteredResize(
                        NativeMethods.GetAncestorOrSelf(new IntPtr(replay.WindowHandle)),
                        replay.CorrelationId, replay.Generation);
                }
                LogCenteredResizeRecoveryTerminal(replay, decision);
            }
            ScheduleCenteredResizeRecoveryTimer();
        }

        private void LogCenteredResizeRecoveryTerminal(
            CenteredResizeReplayResult replay,
            CenteredResizeRecoveryDecision decision)
        {
            var succeeded = decision == CenteredResizeRecoveryDecision.Completed;
            WriteCenteredResizeDiagnostic(
                succeeded ? "info" : "warning",
                succeeded
                    ? "download.window_resize_recovered"
                    : "download.window_resize_recovery_failed",
                replay,
                decision switch
                {
                    CenteredResizeRecoveryDecision.Completed => "client_size_settled",
                    CenteredResizeRecoveryDecision.Exhausted => "attempt_budget_exhausted",
                    CenteredResizeRecoveryDecision.Failed when replay.NativeErrorCode is not null => "native_error",
                    _ => "replay_not_applied"
                });
        }

        private void ScheduleCenteredResizeRecoveryTimer()
        {
            SyncOptionalWindowEventHooks();
            if (!_centeredResizeRecovery.HasPending)
            {
                _ = NativeMethods.KillTimer(Handle, (UIntPtr)CenteredResizeRecoveryTimerId);
                return;
            }
            if (NativeMethods.SetTimer(
                    Handle,
                    (UIntPtr)CenteredResizeRecoveryTimerId,
                    CenteredResizeRecoveryIntervalMs,
                    IntPtr.Zero) != UIntPtr.Zero)
            {
                return;
            }

            var nativeErrorCode = Marshal.GetLastWin32Error();
            foreach (var rootWindow in _centeredResizeRecovery.PendingRoots)
            {
                if (_centeredResizeRecovery.TryGetSnapshot(rootWindow, out var snapshot))
                {
                    NativeMethods.CancelPendingCenteredResize(rootWindow, snapshot.CorrelationId, snapshot.Generation);
                    WriteCenteredResizeDiagnostic(
                        "warning",
                        "download.window_resize_recovery_failed",
                        new CenteredResizeReplayResult(
                            true,
                            snapshot.CorrelationId,
                            snapshot.WindowHandle,
                            snapshot.StartedAtTimestamp,
                            snapshot.AttemptCount,
                            false,
                            true,
                            nativeErrorCode),
                        "recovery_timer_unavailable");
                }
                _centeredResizeRecovery.Cancel(rootWindow);
            }
        }

        private void WriteCenteredResizeDiagnostic(
            string level,
            string eventName,
            CenteredResizeReplayResult replay,
            string reason)
        {
            try
            {
                var presentation = NativeMethods.CaptureWindowPresentation(
                    new IntPtr(replay.WindowHandle));
                var settledNow = eventName == "download.window_resize_recovered" && replay.MatchesCurrentClient(presentation);
                if (eventName == "download.window_resize_recovered" && !settledNow)
                {
                    eventName = "download.window_resize_recovery_failed";
                    level = "warning";
                    reason = "client_changed_before_terminal_publication";
                }
                _log.Write(level, eventName, replay.CorrelationId,
                    new Dictionary<string, object?>
                    {
                        ["window_handle"] = replay.WindowHandle,
                        ["attempt_count"] = replay.AttemptCount,
                        ["elapsed_ms"] = replay.StartedAtTimestamp == 0
                            ? 0
                            : Stopwatch.GetElapsedTime(replay.StartedAtTimestamp).TotalMilliseconds,
                        ["success"] = settledNow,
                        ["reason"] = reason,
                        ["native_error_code"] = replay.NativeErrorCode,
                        ["generation"] = replay.Generation,
                        ["requested_client_width"] = replay.RequestedWidth,
                        ["requested_client_height"] = replay.RequestedHeight,
                        ["readback_client_width"] = replay.ReadbackWidth,
                        ["readback_client_height"] = replay.ReadbackHeight,
                        ["final_client_width"] = presentation.Exists ? presentation.ClientBounds.Width : 0,
                        ["final_client_height"] = presentation.Exists ? presentation.ClientBounds.Height : 0
                    });
            }
            catch
            {
                // Diagnostics cannot change the native resize result.
            }
        }


        internal static bool HasUserClipboardContent(
            string? text,
            ClipboardImageData? imageData,
            IReadOnlyCollection<string> paths) =>
            imageData is not null ||
            paths.Count > 0 ||
            !string.IsNullOrWhiteSpace(text);

        internal void ReadClipboardContent(ForegroundContext source, uint sequenceBefore)
        {
            _clipboardSequenceChangedDuringRead = false;
            // Keep the gate at the actual native read boundary as well as update/retry dispatch.
            if (Volatile.Read(ref _clipboardCaptureStopped) || !_clipboardPause.MayReadSequence(sequenceBefore)) return;
            using var files = new ClipboardCaptureFiles(_log);
            using var buffers = new ClipboardNativeBuffers();
            var capturedAt = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            var nativeCapture = _clipboardContent.CaptureFormatsWithLimits is not null
                ? _clipboardContent.CaptureFormatsWithLimits(Handle, buffers, _captureLimits.MaxTextBytes)
                : _clipboardContent.CaptureFormats is not null
                    ? _clipboardContent.CaptureFormats(Handle, buffers)
                    : ClipboardNativeCaptureResult.Allowed(_clipboardContent.Formats(Handle, buffers));
            if (nativeCapture.IsPrivacyExcluded)
            {
                try
                {
                    _log.Write("info", "clipboard.capture_privacy_excluded", null,
                        new Dictionary<string, object?>
                        {
                            ["rule"] = nativeCapture.PrivacyExclusionRule,
                            ["sequence_before"] = sequenceBefore
                        });
                }
                catch
                {
                    // Diagnostics cannot change privacy exclusion.
                }
                return;
            }
            var nativeFormats = nativeCapture.Formats.ToList();
            var paths = nativeCapture.HasAtomicSnapshot
                ? (nativeCapture.AtomicPaths ?? [])
                : _clipboardContent.Files();
            ClipboardImageData? imageData = null;
            string? pendingImagePath = null;
            ReadOnlyMemory<byte>? capturedPng = null;
            var imageRejected = false;
            var stagingDirectory = _clipboardStaging.Value.DirectoryPath;
            void RejectImage(ClipboardImageBudgetExceededException budget)
            {
                imageRejected = true;
                if (pendingImagePath is not null) files.Remove(pendingImagePath);
                LogCaptureLimitSkip("image", budget.Reason, budget.Observed, budget.Maximum);
            }
            try
            {
                var promoted = ClipboardImagePromotion.TryPromote(paths, text: null, stagingDirectory,
                    _clipboardContent.SaveImage, files, _captureLimits);
                if (promoted is not null)
                {
                    imageData = promoted.Image;
                    paths = promoted.RemainingPaths;
                }
                else
                {
                    capturedPng = ClipboardImageEncoding.TryGetNativePng(nativeFormats, _captureLimits, out var pngSize);
                    if (capturedPng is not null)
                    {
                        pendingImagePath = files.CreatePath(stagingDirectory, ".png");
                        _clipboardContent.WriteFormat(pendingImagePath, capturedPng.Value);
                        imageData = new(pendingImagePath, checked((uint)pngSize.Width), checked((uint)pngSize.Height));
                    }
                    else if (!nativeCapture.HasAtomicSnapshot || nativeCapture.HasNativeImageFormat)
                    {
                        using var image = _clipboardContent.Image();
                        if (image is not null)
                        {
                            ClipboardImageEncoding.CheckPixels(image.Width, image.Height, _captureLimits.MaxImagePixels);
                            pendingImagePath = files.CreatePath(stagingDirectory, ".png");
                            _clipboardContent.SaveImage(image, pendingImagePath, _captureLimits.MaxImageBytes);
                            imageData = new(pendingImagePath, checked((uint)image.Width), checked((uint)image.Height));
                        }
                    }
                }
            }
            catch (ClipboardImageBudgetExceededException budget) { RejectImage(budget); }
            string? text;
            if (nativeCapture.HasAtomicSnapshot)
            {
                if (nativeCapture.AtomicTextOverLimitBytes is ulong overLimitBytes)
                {
                    LogCaptureLimitSkip("text", "max_text_bytes", overLimitBytes, _captureLimits.MaxTextBytes);
                    text = null;
                }
                else
                {
                    text = nativeCapture.AtomicText;
                }
            }
            else
            {
                text = _clipboardContent.Text();
            }
            if (imageData is null && !imageRejected)
            {
                try
                {
                    var promoted = ClipboardImagePromotion.TryPromote(paths, text, stagingDirectory,
                        _clipboardContent.SaveImage, files, _captureLimits);
                    if (promoted is not null)
                    {
                        imageData = promoted.Image;
                        paths = promoted.RemainingPaths;
                    }
                }
                catch (ClipboardImageBudgetExceededException budget) { RejectImage(budget); }
            }
            if (!string.IsNullOrEmpty(text))
            {
                var textBytes = (ulong)Encoding.UTF8.GetByteCount(text);
                if (!_captureLimits.AllowsText(textBytes))
                {
                    LogCaptureLimitSkip("text", "max_text_bytes", textBytes, _captureLimits.MaxTextBytes);
                    text = null;
                }
            }

            var sequenceAfterRead = _clipboardCapture.Sequence();
            if (sequenceAfterRead != sequenceBefore)
            {
                _clipboardSequenceChangedDuringRead = true;
                try
                {
                    _log.Write("info", "clipboard.capture_skipped", null,
                        new Dictionary<string, object?>
                        {
                            ["reason"] = "sequence_changed",
                            ["sequence_before"] = sequenceBefore,
                            ["sequence_after"] = sequenceAfterRead
                        });
                }
                catch
                {
                    // Diagnostics cannot prevent discarding a torn snapshot.
                }
                return;
            }

            if (HasUserClipboardContent(text, imageData, paths))
            {
                var compatibilityFallbackAdded = TryAddImageCompatibilityFallbacks(
                    sequenceBefore,
                    imageData,
                    paths.Length,
                    text,
                    nativeFormats,
                    source, capturedPng, buffers);
                _log.Write("info", "clipboard.capture_completed", null,
                    new Dictionary<string, object?>
                    {
                        ["sequence_before"] = sequenceBefore,
                        ["sequence_after"] = _clipboardCapture.Sequence(),
                        ["image_compatibility_fallback_added"] = compatibilityFallbackAdded,
                        ["native_format_count"] = nativeFormats.Count,
                        ["has_image"] = imageData is not null,
                        ["image_disk_referenced"] = !string.IsNullOrEmpty(imageData?.SourcePath),
                        ["image_png_reused"] = capturedPng is not null,
                        ["file_count"] = paths.Length,
                        ["has_text"] = !string.IsNullOrEmpty(text),
                        ["source_process_name"] = source.ProcessName
                    });
                QueueCapturedEvent(text, imageData, paths, nativeFormats, source, capturedAt, files, buffers);
            }
            else
            {
                var formatIds = (nativeCapture.EnumeratedFormatIds ?? nativeFormats.Select(static f => f.FormatId))
                    .Take(16)
                    .ToArray();
                _log.Write("info", "clipboard.capture_skipped", null,
                    new Dictionary<string, object?>
                    {
                        ["reason"] = "no_content",
                        ["sequence_before"] = sequenceBefore,
                        ["native_format_count"] = nativeFormats.Count,
                        ["source_process_name"] = source.ProcessName,
                        ["clipboard_owner_process_name"] = _pendingClipboardOwnerProcessName ?? string.Empty,
                        ["format_ids"] = formatIds
                    });
            }
        }
        private void LogCaptureLimitSkip(string kind, string reason, ulong sizeBytesOrPixels, ulong limit)
        {
            _log.Write("info", "clipboard.capture_limit_skipped", null,
                new Dictionary<string, object?>
                {
                    ["kind"] = kind,
                    ["reason"] = reason,
                    ["size"] = sizeBytesOrPixels,
                    ["limit"] = limit
                });
        }

        private void RecordSuppressedClipboardSequence(uint sequenceBefore, uint sequenceAfter)
        {
            if (sequenceAfter != 0 && sequenceAfter != sequenceBefore)
            {
                _suppressedClipboardSequence = sequenceAfter;
            }
        }

        private bool TryAddImageCompatibilityFallbacks(
            uint expectedSequence,
            ClipboardImageData? imageData,
            int fileCount,
            string? text,
            List<CapturedClipboardNativeFormat> nativeFormats,
            ForegroundContext source, ReadOnlyMemory<byte>? capturedPng, ClipboardNativeBuffers buffers)
        {
            var hasText = !string.IsNullOrEmpty(text);
            if (imageData is null ||
                !string.IsNullOrEmpty(imageData.SourcePath) ||
                string.IsNullOrEmpty(imageData.StagingPath) ||
                (!ClipboardImageCompatibility.RequiresPngFallback(
                     hasImage: true, hasText, fileCount, nativeFormats) &&
                 !ClipboardImageCompatibility.RequiresFileDropFallback(
                     hasImage: true, hasText, fileCount, nativeFormats) &&
                 !ClipboardImageCompatibility.RequiresCanonicalRewrite(
                     hasImage: true, hasText, fileCount, nativeFormats)))
            {
                return false;
            }
            var actualSequence = _clipboardCapture.Sequence();
            if (actualSequence != expectedSequence)
            {
                _log.Write("info", "clipboard.image_fallback_skipped", null,
                    new Dictionary<string, object?>
                    {
                        ["reason"] = "clipboard_changed",
                        ["expected_sequence"] = expectedSequence,
                        ["actual_sequence"] = actualSequence
                    });
                return false;
            }

            var pngData = capturedPng ?? buffers.ReadFile(imageData.StagingPath);
            var fallbackPath = _clipboardContent.PersistImageFallback(imageData.StagingPath);
            var rewrittenOk = _clipboardContent.RewriteImage(
                Handle,
                nativeFormats,
                pngData,
                fallbackPath,
                expectedSequence,
                buffers,
                out var rewrittenFormats,
                out var error,
                out var hresult);
            var sequenceAfter = _clipboardCapture.Sequence();
            RecordSuppressedClipboardSequence(expectedSequence, sequenceAfter);
            if (rewrittenOk)
            {
                nativeFormats.Clear();
                nativeFormats.AddRange(rewrittenFormats);
                _log.Write("info", "clipboard.image_fallback_added", null,
                    new Dictionary<string, object?>
                    {
                        ["sequence_before"] = expectedSequence,
                        ["sequence_after"] = sequenceAfter,
                        ["png_bytes"] = pngData.Length,
                        ["file_drop_added"] = true,
                        ["source_process_name"] = source.ProcessName
                    });
                return true;
            }

            var clipboardChanged = string.Equals(
                error,
                "clipboard_changed",
                StringComparison.Ordinal);
            _log.Write(
                clipboardChanged ? "info" : "warning",
                clipboardChanged
                    ? "clipboard.image_fallback_skipped"
                    : "clipboard.image_fallback_failed",
                null,
                new Dictionary<string, object?>
                {
                    ["hresult"] = $"0x{hresult:X8}",
                    ["reason"] = clipboardChanged ? "clipboard_changed" : "native_format_rewrite_failed",
                    ["source_process_name"] = source.ProcessName
                });
            return false;
        }

        private bool MayPublishClipboardCapture(long epoch) =>
            !Volatile.Read(ref _clipboardCaptureStopped) && _clipboardPause.MayRead && _clipboardPause.PublicationEpoch == epoch;

        private static long ClipboardPublicationPayloadBytes(string? text, ClipboardImageData? image,
            IReadOnlyList<string> paths, IReadOnlyList<CapturedClipboardNativeFormat> formats, ForegroundContext source)
        {
            static long StringBytes(string? value) => (long)(value?.Length ?? 0) * sizeof(char);
            var bytes = StringBytes(text) + StringBytes(image?.StagingPath) + StringBytes(image?.SourcePath) +
                StringBytes(source.ProcessName) + StringBytes(source.WindowTitle);
            foreach (var path in paths) bytes += StringBytes(path);
            foreach (var format in formats) bytes += format.Data.Length + StringBytes(format.FormatName);
            return bytes;
        }

        private bool TryReserveClipboardPublication(long bytes, out string reason, out long retainedBytes)
        {
            lock (_clipboardPublicationGate)
            {
                retainedBytes = _capturePublishRetainedBytes;
                if (_capturePublishPending >= MaxClipboardPublishTail) { reason = "publication_tail_full"; return false; }
                // Preserve one admitted large capture, but never stack other captures behind it.
                if (_capturePublishPending != 0 && (bytes > _clipboardPublicationByteLimit ||
                    _capturePublishRetainedBytes > _clipboardPublicationByteLimit - bytes))
                { reason = "publication_byte_budget_full"; return false; }
                _capturePublishPending++;
                _capturePublishRetainedBytes += bytes;
                reason = "";
                return true;
            }
        }

        private void ReleaseClipboardPublication(long bytes)
        {
            lock (_clipboardPublicationGate)
            {
                _capturePublishPending--;
                _capturePublishRetainedBytes -= bytes;
            }
        }

        internal void QueueCapturedEvent(
            string? text, ClipboardImageData? imageData, string[] paths,
            IReadOnlyList<CapturedClipboardNativeFormat> nativeFormats,
            ForegroundContext source, long capturedAt, ClipboardCaptureFiles? captureFiles = null,
            ClipboardNativeBuffers? captureBuffers = null)
        {
            using var files = captureFiles?.Detach() ?? new ClipboardCaptureFiles(_log);
            using var buffers = captureBuffers?.Detach() ?? new ClipboardNativeBuffers();
            if (imageData is { StagingPath.Length: > 0 }) files.Own(imageData.StagingPath);
            var epoch = _clipboardPause.PublicationEpoch;
            if (!MayPublishClipboardCapture(epoch)) return;
            var payloadBytes = ClipboardPublicationPayloadBytes(text, imageData, paths, nativeFormats, source);
            if (!TryReserveClipboardPublication(payloadBytes, out var reason, out var retainedBytes))
            {
                if (_clipboardCaptureDropDiagnosticGate.TryAcquire(out var suppressedDropCount))
                {
                    try
                    {
                        _log.Write("warning", "clipboard.capture_event_dropped", null,
                            new Dictionary<string, object?> { ["reason"] = reason, ["suppressed_drop_count"] = suppressedDropCount,
                                ["payload_bytes"] = payloadBytes, ["retained_payload_bytes"] = retainedBytes,
                                ["payload_byte_limit"] = _clipboardPublicationByteLimit });
                    }
                    catch { /* Drop diagnostics cannot change admission or staging cleanup. */ }
                }
                return;
            }
            void RetirePayload()
            {
                nativeFormats = [];
                text = null;
                paths = [];
                imageData = null;
                source = EmptyClipboardCaptureSource;
                ReleaseClipboardPublication(payloadBytes);
            }
            ClipboardCaptureFiles? scheduledOwnership = null;
            ClipboardNativeBuffers? scheduledBuffers = null;
            try
            {
                var owned = files.Detach();
                scheduledOwnership = owned;
                var ownedBuffers = buffers.Detach();
                scheduledBuffers = ownedBuffers;
                _capturePublishTail = _capturePublishTail.ContinueWith(_ =>
                {
                    try
                    {
                        using (owned)
                        {
                            try
                            {
                                if (!MayPublishClipboardCapture(epoch)) return;
                                var borrowedIcon = _clipboardContent.SourceIcon(source.ProcessId, out var iconError);
                                string? sourceIconPath = null;
                                if (borrowedIcon is not null)
                                {
                                    sourceIconPath = owned.CreatePath(_clipboardStaging.Value.DirectoryPath, ".png");
                                    File.Copy(borrowedIcon, sourceIconPath);
                                }
                                if (iconError is not null)
                                    _log.Write("warning", "clipboard.source_icon_failed", null,
                                        new Dictionary<string, object?> { ["reason"] = "source_icon_stage_failed" });
                                var stagedFormats = StageNativeFormats(nativeFormats, ownership: owned);
                                var captured = new ClipboardCapturedEvent(text, imageData, paths, sourceIconPath, source, capturedAt, stagedFormats);
                                if (MayPublishClipboardCapture(epoch) && WindowsPlatformAdapter.TryPublishClipboardCapturedEvent(
                                        _events, captured, _log, _clipboardCaptureDropDiagnosticGate))
                                {
                                    if (imageData is { StagingPath.Length: > 0 }) owned.Transfer([imageData.StagingPath]);
                                    if (sourceIconPath is not null) owned.Transfer([sourceIconPath]);
                                    owned.Transfer(stagedFormats.Select(format => format.DataPath));
                                }
                            }
                            catch (Exception error)
                            {
                                PlatformExceptionDiagnostics.Record(_log, "clipboard.capture_publish_failed", error);
                            }
                        }
                    }
                    finally
                    {
                        RetirePayload();
                        ownedBuffers.Dispose();
                    }
                }, CancellationToken.None, TaskContinuationOptions.None, TaskScheduler.Default);
            }
            catch
            {
                try { scheduledOwnership?.Dispose(); files.Dispose(); scheduledBuffers?.Dispose(); }
                finally { RetirePayload(); }
                throw;
            }
        }

        internal IReadOnlyList<ClipboardNativeFormatData> StageNativeFormats(
            IReadOnlyList<CapturedClipboardNativeFormat> formats, string? stagingDirectory = null,
            Action<string, ReadOnlyMemory<byte>>? write = null, ClipboardCaptureFiles? ownership = null)
        {
            using var files = new ClipboardCaptureFiles(_log);
            var staged = new List<ClipboardNativeFormatData>(formats.Count);
            var directory = stagingDirectory ?? _clipboardStaging.Value.DirectoryPath;
            foreach (var format in formats)
            {
                var path = files.CreatePath(directory, ".bin");
                ownership?.Own(path);
                try
                {
                    (write ?? _clipboardContent.WriteFormat)(path, format.Data);
                    staged.Add(new(format.FormatId, format.FormatName, path, checked((ulong)format.Data.Length), format.SortOrder));
                }
                catch (Exception error)
                {
                    files.Remove(path);
                    _log.Write("warning", "clipboard.native_format_stage_failed", null,
                        new Dictionary<string, object?> { ["format_id"] = format.FormatId, ["size_bytes"] = format.Data.Length,
                            ["exception_type"] = error.GetType().FullName, ["hresult"] = $"0x{error.HResult:X8}" });
                }
            }
            files.Transfer(staged.Select(format => format.DataPath));
            return staged;
        }

        private void OnForegroundChanged(
            IntPtr hook,
            uint eventType,
            IntPtr window,
            int objectId,
            int childId,
            uint eventThread,
            uint eventTime)
        {
            try
            {
                if (window != IntPtr.Zero)
                {
                    ProcessForeground(_foregroundContextProvider.Capture(window));
                }
            }
            catch (Exception error)
            {
                PlatformExceptionDiagnostics.Record(
                    _log,
                    "platform.foreground_callback_failed",
                    error);
            }
        }

        private void MaybeEnsureElevatedDemand(ForegroundContext context)
        {
            if (context.ProcessId == 0 ||
                !ElevatedDirectoryHelperPeerVerifier.IsProcessElevated(context.ProcessId))
            {
                return;
            }
            if (_elevatedDemandForTest is not null)
            {
                _elevatedDemandForTest();
                return;
            }
            (_elevatedDirectoryNavigation as ElevatedDirectoryNavigationClient)?.EnsureElevatedDemand();
        }

        internal void ProcessForegroundForTest(ForegroundContext context) => ProcessForeground(context);

        private void ProcessForeground(ForegroundContext context)
        {
            MaybeEnsureElevatedDemand(context);
            var observeOneCommander = _fileDialogSearchEnabled || _autoQuickSwitchEnabled;
            ThirdPartyFileManagerAdapter.ObserveForeground(observeOneCommander ? context : EmptyClipboardCaptureSource);
            if (_explorerReturn is { } pendingReturn && context.WindowHandle != pendingReturn.Candidate.Target.WindowHandle)
            {
                ClearExplorerReturn("foreground_left");
            }
            if (FileDialogSearchHost.CanReuseForeground(
                    _fileDialogSearchEnabled,
                    _fileDialogSearchHostVisible,
                    _activeFileDialogSearchHost,
                    context.WindowHandle))
            {
                if (_activeFileDialogSearchHost is { } snapshot &&
                    FileDialogSearchHost.ShouldRefreshDirectorySourceOnReuse(
                        _autoQuickSwitchEnabled,
                        _fileDialogSearchEnabled,
                        _fileDialogSearchHostVisible,
                        snapshot,
                        context.WindowHandle,
                        _autoQuickSwitch.LatestSource is { } source &&
                        IsDialogReturnRefreshableSource(source)))
                {
                    var reusedFileDialog = FileDialogWindowAdapter.TryCapture(context);
                    if (reusedFileDialog is not null)
                    {
                        ProcessRecognizedFileDialog(reusedFileDialog);
                    }
                }
                return;
            }
            PublishForeground(context);
            if ((_fileDialogSearchEnabled || _autoQuickSwitchEnabled) &&
                FileDialogWindowAdapter.IsPotentialHost(context) &&
                _fileDialogRecognitionWindowHandle != context.WindowHandle)
            {
                _fileDialogRecognitionWindowHandle = context.WindowHandle;
                _fileDialogRecognitionStartedAt = Stopwatch.GetTimestamp();
            }
            var fileDialog = FileDialogWindowAdapter.TryCapture(context);
            ProcessFileDialogSearchHost(context, fileDialog);

            if (fileDialog is not null)
            {
                CompleteFileDialogRecognition(fileDialog.WindowHandle);
                ProcessRecognizedFileDialog(fileDialog);
                return;
            }

            var directoryAttempt = !observeOneCommander && Path.GetFileNameWithoutExtension(context.ProcessName)
                .Equals("OneCommander", StringComparison.OrdinalIgnoreCase)
                ? new DirectoryNavigationCaptureAttempt(null)
                : DirectoryNavigationAdapter.TryCaptureLocalAttempt(context);
            var directorySource = directoryAttempt.Context;
            if (directorySource is not null &&
                !directorySource.Host.Equals(
                    DirectoryNavigationAdapter.FileDialogHost,
                    StringComparison.Ordinal))
            {
                CancelFileDialogRecognition();
                var displayName = DirectorySourceDisplayName(
                    context.ProcessName,
                    directorySource);
                if (directorySource.Host.Equals(DirectoryNavigationAdapter.ExplorerHost, StringComparison.Ordinal))
                {
                    ObserveExplorerDirectorySource(directorySource, context.ProcessName);
                }
                else
                {
                    CancelExplorerDirectoryCapture("source_superseded");
                    _autoQuickSwitch.ObserveDirectorySource(directorySource, displayName);
                }
                CancelDirectorySourceRecognition();
                return;
            }
            if ((_fileDialogSearchEnabled || _autoQuickSwitchEnabled) &&
                directoryAttempt.Failure?.Fatal != true &&
                ThirdPartyFileManagerAdapter.IsPotentialHost(context))
            {
                CancelExplorerDirectoryCapture("source_superseded");
                if (!IsTrackedDirectoryOpusSource(context.WindowHandle) ||
                    !_autoQuickSwitch.MarkSourcePending(context.WindowHandle))
                {
                    _autoQuickSwitch.DiscardPendingSource();
                }
                ScheduleDirectorySourceRecognition(context.WindowHandle);
                return;
            }

            if ((_fileDialogSearchEnabled || _autoQuickSwitchEnabled) &&
                FileDialogWindowAdapter.IsPotentialHost(context))
            {
                ScheduleFileDialogRecognition(context.WindowHandle);
                return;
            }

            // An unrelated foreground (taskbar, Alt+Tab switcher, the dialog owner's main window)
            // is not a bound host: like Listary, it neither consumes nor clears the pending
            // source → dialog synchronization.
            CancelFileDialogRecognition();
            CancelDirectorySourceRecognition();
        }

        private bool IsTrackedDirectoryOpusSource(long windowHandle) =>
            windowHandle != 0 &&
            _autoQuickSwitch.LatestSource is { } source &&
            source.Context.WindowHandle == windowHandle &&
            ThirdPartyFileManagerAdapter.IsDirectoryOpusSource(
                source.Context.WindowHandle,
                source.Context.HostContextId);

        private void DiscardUnrecognizedDirectorySource(long windowHandle)
        {
            // A tracked Directory Opus lister keeps its pending state; the dialog return refresh
            // re-reads the active pane and discards only when that read fails.
            if (!IsTrackedDirectoryOpusSource(windowHandle))
            {
                _autoQuickSwitch.DiscardPendingSource();
            }
        }

        private void ScheduleDirectorySourceRecognition(long windowHandle)
        {
            var newTarget = _directorySourceRecognitionWindowHandle != windowHandle;
            if (!_directorySourceRecognitionRetry.Begin(windowHandle))
            {
                return;
            }
            if (newTarget)
            {
                _directorySourceRecognitionWindowHandle = windowHandle;
                _directorySourceRecognitionStartedAt = Stopwatch.GetTimestamp();
                _log.Write(
                    "info",
                    "quick_launch.directory_source_recognition_started",
                    fields: new Dictionary<string, object?>
                    {
                        ["target_window_handle"] = windowHandle,
                        ["max_attempts"] = DirectorySourceRecognitionMaxAttempts
                    });
            }
            if (NativeMethods.SetTimer(
                    Handle,
                    (UIntPtr)DirectorySourceRecognitionTimerId,
                    FileDialogRecognitionIntervalMs,
                    IntPtr.Zero) == UIntPtr.Zero)
            {
                FailDirectorySourceRecognition(
                    "timer_unavailable",
                    Marshal.GetLastWin32Error());
            }
        }

        private void RetryDirectorySourceRecognition()
        {
            var foreground = _foregroundContextProvider.Capture();
            if (!_directorySourceRecognitionRetry.TryBeginPendingAttempt(
                    out var windowHandle))
            {
                DiscardUnrecognizedDirectorySource(windowHandle);
                return;
            }
            var targetContext = foreground.WindowHandle == windowHandle
                ? foreground
                : _foregroundContextProvider.Capture(new IntPtr(windowHandle));
            var attempt = DirectoryNavigationAdapter.TryCaptureLocalAttempt(
                targetContext);
            var source = attempt.Context;
            if (source is not null &&
                source.Host.Equals(
                    DirectoryNavigationAdapter.FileDialogHost,
                    StringComparison.Ordinal))
            {
                CompleteDirectorySourceRecognition(windowHandle);
                if (foreground.WindowHandle == windowHandle)
                {
                    var recognized = new FileDialogContext(
                        source.WindowHandle,
                        source.CurrentDirectory);
                    CompleteFileDialogRecognition(windowHandle);
                    ProcessFileDialogSearchHost(foreground, recognized);
                    ProcessRecognizedFileDialog(recognized);
                }
                return;
            }
            if (source is not null &&
                source.Host.Equals(
                    DirectoryNavigationAdapter.ThirdPartyFileManagerHost,
                    StringComparison.Ordinal))
            {
                var displayName = DirectorySourceDisplayName(
                    targetContext.ProcessName,
                    source);
                _autoQuickSwitch.ObserveDirectorySource(source, displayName);
                var publishedFields = new Dictionary<string, object?>
                {
                    ["target_window_handle"] = windowHandle
                };
                foreach (var pair in DirectoryNavigationTarget.DiagnosticFields(
                             source.CurrentDirectory))
                {
                    publishedFields[$"source_{pair.Key}"] = pair.Value;
                }
                _log.Write(
                    "info",
                    "quick_launch.directory_source_recognition_published",
                    fields: publishedFields);
                CompleteDirectorySourceRecognition(windowHandle);
                if (foreground.WindowHandle != windowHandle)
                {
                    var fileDialog = FileDialogWindowAdapter.TryCapture(foreground);
                    if (fileDialog is not null)
                    {
                        ProcessFileDialogSearchHost(foreground, fileDialog);
                        ProcessRecognizedFileDialog(fileDialog);
                    }
                }
                return;
            }
            if (attempt.Failure?.Fatal == true)
            {
                FailDirectorySourceRecognition(
                    "fatal_capture_failure",
                    attempt.Failure.NativeErrorCode);
                return;
            }
            if (_directorySourceRecognitionRetry.HasPendingAttempt(windowHandle))
            {
                ScheduleDirectorySourceRecognition(windowHandle);
                return;
            }
            FailDirectorySourceRecognition("attempt_budget_exhausted", null);
        }

        private void CompleteDirectorySourceRecognition(long windowHandle)
        {
            var attempts = _directorySourceRecognitionRetry.AttemptCount;
            var elapsed = _directorySourceRecognitionStartedAt == 0
                ? 0
                : Stopwatch.GetElapsedTime(_directorySourceRecognitionStartedAt)
                    .TotalMilliseconds;
            _log.Write(
                "info",
                "quick_launch.directory_source_recognition_completed",
                fields: new Dictionary<string, object?>
                {
                    ["target_window_handle"] = windowHandle,
                    ["attempts"] = attempts,
                    ["elapsed_ms"] = elapsed
                });
            _directorySourceRecognitionRetry.Complete(windowHandle);
            _ = NativeMethods.KillTimer(
                Handle,
                (UIntPtr)DirectorySourceRecognitionTimerId);
            _directorySourceRecognitionStartedAt = 0;
            _directorySourceRecognitionWindowHandle = 0;
        }

        private void FailDirectorySourceRecognition(
            string reason,
            int? nativeErrorCode)
        {
            var windowHandle = _directorySourceRecognitionWindowHandle;
            if (windowHandle != 0)
            {
                var attempts = _directorySourceRecognitionRetry.AttemptCount;
                var elapsed = _directorySourceRecognitionStartedAt == 0
                    ? 0
                    : Stopwatch.GetElapsedTime(_directorySourceRecognitionStartedAt)
                        .TotalMilliseconds;
                _log.Write(
                    "warning",
                    "quick_launch.directory_source_recognition_failed",
                    fields: new Dictionary<string, object?>
                    {
                        ["target_window_handle"] = windowHandle,
                        ["attempts"] = attempts,
                        ["elapsed_ms"] = elapsed,
                        ["reason"] = reason,
                        ["native_error_code"] = nativeErrorCode
                    });
            }
            CancelDirectorySourceRecognition();
            DiscardUnrecognizedDirectorySource(windowHandle);
        }

        private void CancelDirectorySourceRecognition()
        {
            _directorySourceRecognitionRetry.Cancel();
            _ = NativeMethods.KillTimer(
                Handle,
                (UIntPtr)DirectorySourceRecognitionTimerId);
            _directorySourceRecognitionStartedAt = 0;
            _directorySourceRecognitionWindowHandle = 0;
        }

        private static bool IsDialogReturnRefreshableSource(
            AutoQuickSwitchDirectorySource source) =>
            ThirdPartyFileManagerAdapter.IsDirectoryOpusSource(
                source.Context.WindowHandle,
                source.Context.HostContextId) ||
            ThirdPartyFileManagerAdapter.IsRustyFilesSource(
                source.Context.WindowHandle,
                source.Context.HostContextId);

        private bool RefreshDialogReturnSourceFromWindow(
            AutoQuickSwitchDirectorySource previous,
            string stage) =>
            ThirdPartyFileManagerAdapter.IsRustyFilesSource(
                previous.Context.WindowHandle,
                previous.Context.HostContextId)
                ? RefreshRustyFilesSourceFromWindow(previous, stage)
                : RefreshDirectoryOpusSourceFromWindow(previous, stage);

        private bool RefreshRustyFilesSourceFromWindow(
            AutoQuickSwitchDirectorySource previous,
            string stage)
        {
            if (string.IsNullOrWhiteSpace(previous.Context.HostContextId))
            {
                return false;
            }
            var started = Stopwatch.GetTimestamp();
            var correlationId = Guid.NewGuid();
            _log.Write(
                "info",
                "quick_launch.rustyfiles_source_refresh_started",
                correlationId,
                new Dictionary<string, object?>
                {
                    ["source_window_handle"] = previous.Context.WindowHandle,
                    ["stage"] = stage
                });
            var foreground = _foregroundContextProvider.Capture(
                new IntPtr(previous.Context.WindowHandle));
            var refreshed = ThirdPartyFileManagerAdapter.TryRefreshRustyFilesSource(
                previous.Context.WindowHandle,
                previous.Context.HostContextId,
                foreground);
            if (refreshed is null)
            {
                _log.Write(
                    "warning",
                    "quick_launch.rustyfiles_source_refresh_failed",
                    correlationId,
                    fields: new Dictionary<string, object?>
                    {
                        ["source_window_handle"] = previous.Context.WindowHandle,
                        ["stage"] = stage,
                        ["success"] = false,
                        ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds
                    });
                return false;
            }

            var refreshedContext = previous.Context with
            {
                CurrentDirectory = refreshed.CurrentDirectory,
                HostContextId = refreshed.HostContextId
            };
            var changed = _autoQuickSwitch.RefreshDirectorySource(
                refreshedContext,
                DirectorySourceDisplayName(foreground.ProcessName, refreshedContext));
            _log.Write(
                "info",
                changed
                    ? "quick_launch.rustyfiles_source_refresh_succeeded"
                    : "quick_launch.rustyfiles_source_refresh_unchanged",
                correlationId,
                fields: new Dictionary<string, object?>
                {
                    ["source_window_handle"] = refreshed.WindowHandle,
                    ["stage"] = stage,
                    ["success"] = true,
                    ["path_changed"] = changed,
                    ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds
                });
            if (changed &&
                _fileDialogSearchHostVisible &&
                _activeFileDialogSearchHost is { } snapshot)
            {
                PublishFileDialogSearchHost(snapshot, force: true);
            }
            return true;
        }

        private bool RefreshDirectoryOpusSourceFromWindow(
            AutoQuickSwitchDirectorySource previous,
            string stage)
        {
            if (string.IsNullOrWhiteSpace(previous.Context.HostContextId))
            {
                return false;
            }
            var started = Stopwatch.GetTimestamp();
            var correlationId = Guid.NewGuid();
            _log.Write(
                "info",
                "quick_launch.directory_opus_source_refresh_started",
                correlationId,
                new Dictionary<string, object?>
                {
                    ["source_window_handle"] = previous.Context.WindowHandle,
                    ["stage"] = stage
                });
            var foreground = _foregroundContextProvider.Capture(
                new IntPtr(previous.Context.WindowHandle));
            var refreshed = ThirdPartyFileManagerAdapter.TryRefreshDirectoryOpusSource(
                previous.Context.WindowHandle,
                previous.Context.HostContextId,
                foreground);
            if (refreshed is null)
            {
                _log.Write(
                    "warning",
                    "quick_launch.directory_opus_source_refresh_failed",
                    correlationId,
                    fields: new Dictionary<string, object?>
                    {
                        ["source_window_handle"] = previous.Context.WindowHandle,
                        ["stage"] = stage,
                        ["success"] = false,
                        ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds
                    });
                return false;
            }

            var refreshedContext = previous.Context with
            {
                CurrentDirectory = refreshed.CurrentDirectory,
                HostContextId = refreshed.HostContextId
            };
            var changed = _autoQuickSwitch.RefreshDirectorySource(
                refreshedContext,
                DirectorySourceDisplayName(foreground.ProcessName, refreshedContext));
            _log.Write(
                "info",
                changed
                    ? "quick_launch.directory_opus_source_refresh_succeeded"
                    : "quick_launch.directory_opus_source_refresh_unchanged",
                correlationId,
                fields: new Dictionary<string, object?>
                {
                    ["source_window_handle"] = refreshed.WindowHandle,
                    ["stage"] = stage,
                    ["success"] = true,
                    ["path_changed"] = changed,
                    ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds
                });
            if (changed &&
                _fileDialogSearchHostVisible &&
                _activeFileDialogSearchHost is { } snapshot)
            {
                PublishFileDialogSearchHost(snapshot, force: true);
            }
            return true;
        }

        private void QueueDirectoryOpusSourceRefresh(
            long eventRootWindowHandle,
            uint eventType,
            int objectId)
        {
            var source = _autoQuickSwitch.LatestSource;
            if (source is null)
            {
                return;
            }
            var isDirectoryOpus = ThirdPartyFileManagerAdapter.IsDirectoryOpusSource(
                source.Context.WindowHandle,
                source.Context.HostContextId);
            var refreshWindow = DirectoryOpusSourceRefresh.PendingFocusRefreshWindow(
                source.Context.WindowHandle,
                isDirectoryOpus,
                eventRootWindowHandle,
                eventType,
                objectId);
            if (refreshWindow == 0)
            {
                return;
            }
            Volatile.Write(ref _pendingDirectoryOpusSourceRefreshWindow, refreshWindow);
            if (Interlocked.Exchange(ref _directoryOpusSourceRefreshPosted, 1) == 0 &&
                !NativeMethods.PostMessage(
                    Handle,
                    WmDirectoryOpusSourceRefresh,
                    new IntPtr(refreshWindow),
                    IntPtr.Zero))
            {
                Interlocked.Exchange(ref _directoryOpusSourceRefreshPosted, 0);
                Volatile.Write(ref _pendingDirectoryOpusSourceRefreshWindow, 0);
            }
        }

        private void SchedulePendingDirectoryOpusSourceRefresh()
        {
            var pendingWindow = Volatile.Read(ref _pendingDirectoryOpusSourceRefreshWindow);
            var source = _autoQuickSwitch.LatestSource;
            var latestWindow = source?.Context.WindowHandle ?? 0;
            var isDirectoryOpus = source is not null &&
                ThirdPartyFileManagerAdapter.IsDirectoryOpusSource(
                    source.Context.WindowHandle,
                    source.Context.HostContextId);
            var foreground = _foregroundContextProvider.Capture();
            var foregroundRoot = NativeMethods.GetRootWindowHandle(
                new IntPtr(foreground.WindowHandle));
            if (pendingWindow == 0 ||
                !DirectoryOpusSourceRefresh.ShouldRefreshPending(
                    pendingWindow,
                    foregroundRoot,
                    isDirectoryOpus,
                    latestWindow) ||
                source is null)
            {
                Volatile.Write(ref _pendingDirectoryOpusSourceRefreshWindow, 0);
                return;
            }
            if (_directoryOpusSourceRefreshTimerActive)
            {
                return;
            }
            if (NativeMethods.SetTimer(
                    Handle,
                    (UIntPtr)DirectoryOpusSourceRefreshTimerId,
                    DirectoryOpusSourceRefreshIntervalMs,
                    IntPtr.Zero) != UIntPtr.Zero)
            {
                _directoryOpusSourceRefreshTimerActive = true;
                return;
            }
            _log.Write(
                "warning",
                "quick_launch.directory_opus_source_refresh_failed",
                fields: new Dictionary<string, object?>
                {
                    ["source_window_handle"] = pendingWindow,
                    ["stage"] = "focus_timer_unavailable",
                    ["success"] = false,
                    ["native_error_code"] = Marshal.GetLastWin32Error()
                });
            Volatile.Write(ref _pendingDirectoryOpusSourceRefreshWindow, 0);
        }

        private void RefreshPendingDirectoryOpusSource()
        {
            var pendingWindow = Interlocked.Exchange(
                ref _pendingDirectoryOpusSourceRefreshWindow,
                0);
            var source = _autoQuickSwitch.LatestSource;
            var latestWindow = source?.Context.WindowHandle ?? 0;
            var isDirectoryOpus = source is not null &&
                ThirdPartyFileManagerAdapter.IsDirectoryOpusSource(
                    source.Context.WindowHandle,
                    source.Context.HostContextId);
            var foreground = _foregroundContextProvider.Capture();
            var foregroundRoot = NativeMethods.GetRootWindowHandle(
                new IntPtr(foreground.WindowHandle));
            if (!DirectoryOpusSourceRefresh.ShouldRefreshPending(
                    pendingWindow,
                    foregroundRoot,
                    isDirectoryOpus,
                    latestWindow) ||
                source is null)
            {
                return;
            }
            _ = RefreshDirectoryOpusSourceFromWindow(
                source,
                "lister_focus_change");
        }


        internal void ProcessRecognizedFileDialog(FileDialogContext fileDialog)
        {
            if (_explorerReturn is { } pending && pending.Candidate.Target.WindowHandle != fileDialog.WindowHandle)
            {
                ClearExplorerReturn("target_superseded");
            }
            var target = new DirectoryNavigationContext(
                DirectoryNavigationAdapter.FileDialogHost,
                fileDialog.WindowHandle,
                fileDialog.CurrentDirectory);
            var candidate = DirectoryOpusDialogReturnRefresh.Observe(
                _autoQuickSwitch,
                target,
                IsDialogReturnRefreshableSource,
                source => RefreshDialogReturnSourceFromWindow(
                    source,
                    "dialog_return"));
            if (candidate is not null)
            {
                QueueAutoQuickSwitch(candidate);
            }
        }

        private void QueueExplorerDirectoryResolution(long windowHandle)
        {
            if (_explorerCaptureStopped || _explorerCapture is not null ||
                _explorerSource is not { } source || source.WindowHandle != windowHandle ||
                (!_explorerSourceNeedsCapture && _explorerReturn is null))
            {
                return;
            }
            var intent = _explorerReturn;
            var operation = new ExplorerCaptureOperation(_explorerSourceEpoch, windowHandle,
                intent is not null, intent?.CorrelationId ?? Guid.NewGuid(), intent?.StartedAt ?? Stopwatch.GetTimestamp());
            _explorerCapture = operation; // Install ownership before dispatch, including immediate completions.
            _explorerSourceNeedsCapture = false;
            if (intent is null) LogExplorerCapture(operation.CorrelationId, operation.StartedAt, "accepted", "activation");
            _runExplorerWork(() =>
            {
                LogExplorerCapture(operation.CorrelationId, operation.StartedAt, "start", operation.ForReturn ? "return" : "activation");
                string? directory = null;
                string? failure = null;
                try
                {
                    directory = _captureExplorerDirectory(windowHandle);
                    if (string.IsNullOrWhiteSpace(directory)) failure = "capture_failed";
                }
                catch (Exception error)
                {
                    failure = error.GetType().Name; // Never a raw COM message/path.
                }
                _resolvedDirectorySources.Enqueue(new(operation, directory, failure));
                _deferExplorerDelivery(DrainResolvedDirectorySources);
            });
        }

        internal void DrainResolvedDirectorySources()
        {
            var changed = false;
            while (_resolvedDirectorySources.TryDequeue(out var completion))
            {
                var operation = completion.Operation;
                if (!ReferenceEquals(_explorerCapture, operation)) continue;
                _explorerCapture = null;
                // Cancellation already emitted this return's terminal. A late completion cannot
                // borrow a newer intent or emit a second terminal for the retired correlation.
                if (operation.ForReturn && _explorerReturn?.CorrelationId != operation.CorrelationId) continue;
                if (_explorerCaptureStopped || operation.Epoch != _explorerSourceEpoch ||
                    _explorerSource?.WindowHandle != operation.WindowHandle)
                {
                    if (operation.ForReturn) ClearExplorerReturn("stale");
                    else LogExplorerCapture(operation.CorrelationId, operation.StartedAt, "terminal", "stale");
                    continue;
                }
                if (completion.FailureKind is not null || string.IsNullOrWhiteSpace(completion.Directory))
                {
                    if (operation.ForReturn) ClearExplorerReturn(completion.FailureKind ?? "capture_failed");
                    else
                    {
                        LogExplorerCapture(operation.CorrelationId, operation.StartedAt, "terminal", completion.FailureKind ?? "capture_failed");
                        ClearExplorerReturn("source_failed");
                    }
                    continue;
                }
                LogExplorerCapture(operation.CorrelationId, operation.StartedAt, "ready", operation.ForReturn ? "return" : "activation");
                changed |= _autoQuickSwitch.ResolveDirectorySource(operation.WindowHandle, completion.Directory,
                    DirectorySourceDisplayName("explorer", _explorerSource with { CurrentDirectory = completion.Directory }));
                if (operation.ForReturn && _explorerReturn is { } intent)
                {
                    _explorerReturn = null;
                    var candidate = intent.Candidate;
                    var current = _autoQuickSwitch.IsCurrent(candidate) &&
                        _isExplorerReturnForeground(candidate.Target.WindowHandle);
                    var published = current && _events.TryWrite(new QuickLaunchAutoSwitchRequestedEvent(
                        candidate.Target, completion.Directory, intent.RequestedAtUnixMs));
                    LogExplorerCapture(intent.CorrelationId, intent.StartedAt, "terminal",
                        published ? "requested" : current ? "event_queue_full" : "stale_target");
                }
                else
                {
                    LogExplorerCapture(operation.CorrelationId, operation.StartedAt, "terminal", "source_published");
                }
            }
            if (_explorerReturn is { } pending &&
                (!_autoQuickSwitch.IsCurrent(pending.Candidate) || !_isExplorerReturnForeground(pending.Candidate.Target.WindowHandle)))
            {
                ClearExplorerReturn("stale_target");
            }
            if (_explorerSource is { } next) QueueExplorerDirectoryResolution(next.WindowHandle);
            if (changed && _fileDialogSearchHostVisible && _activeFileDialogSearchHost is { } snapshot)
            {
                PublishFileDialogSearchHost(snapshot, force: true);
            }
        }

        private void LogExplorerCapture(Guid correlationId, long startedAt, string stage, string outcome)
        {
            // Diagnostic failure cannot change admission/completion. No paths, titles or raw errors.
            try
            {
                _log.Write("info", "quick_launch.explorer_source_" + stage, correlationId,
                    new Dictionary<string, object?>
                    {
                        ["source_epoch"] = _explorerSourceEpoch,
                        ["elapsed_ms"] = Stopwatch.GetElapsedTime(startedAt).TotalMilliseconds,
                        ["outcome"] = outcome
                    });
            }
            catch { }
        }

        private void ClearExplorerReturn(string reason)
        {
            if (_explorerReturn is not { } intent) return;
            _explorerReturn = null;
            LogExplorerCapture(intent.CorrelationId, intent.StartedAt, "terminal", reason);
        }

        internal void CancelExplorerDirectoryCapture(string reason, bool stop = false)
        {
            ClearExplorerReturn(reason);
            _explorerSourceEpoch++;
            _explorerSource = null;
            _explorerSourceNeedsCapture = false;
            _explorerCaptureStopped |= stop;
        }

        internal void ExplorerCaptureWindowUnavailable(long windowHandle)
        {
            if (_explorerSource?.WindowHandle == windowHandle) CancelExplorerDirectoryCapture("source_destroyed");
            else if (_explorerReturn?.Candidate.Target.WindowHandle == windowHandle) ClearExplorerReturn("target_unavailable");
        }

        private static string DirectorySourceDisplayName(
            string processName,
            DirectoryNavigationContext source)
        {
            var provider = source.Host switch
            {
                DirectoryNavigationAdapter.ExplorerHost => "File Explorer",
                DirectoryNavigationAdapter.DesktopHost => "Desktop",
                DirectoryNavigationAdapter.ThirdPartyFileManagerHost =>
                    Path.GetFileNameWithoutExtension(processName)
                        .ToLowerInvariant() switch
                    {
                        "dopus" => "Directory Opus",
                        "totalcmd" or "totalcmd64" => "Total Commander",
                        "onecommander" => "OneCommander",
                        "files" => "Files",
                        "rustyfiles" => "RustyFiles",
                        _ => "File Manager"
                    },
                _ => "File Manager"
            };
            var directory = source.CurrentDirectory?
                .TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
            var folder = string.IsNullOrWhiteSpace(directory)
                ? null
                : Path.GetFileName(directory);
            if (string.IsNullOrWhiteSpace(folder))
            {
                folder = directory;
            }
            return string.IsNullOrWhiteSpace(folder)
                ? provider
                : $"{folder} ({provider})";
        }

        private void ScheduleFileDialogRecognition(long windowHandle)
        {
            if (!_fileDialogRecognitionRetry.Begin(windowHandle))
            {
                return;
            }
            if (_fileDialogRecognitionWindowHandle != windowHandle)
            {
                _fileDialogRecognitionWindowHandle = windowHandle;
                _fileDialogRecognitionStartedAt = Stopwatch.GetTimestamp();
            }
            if (NativeMethods.SetTimer(
                    Handle,
                    (UIntPtr)FileDialogRecognitionTimerId,
                    FileDialogRecognitionIntervalMs,
                    IntPtr.Zero) == UIntPtr.Zero)
            {
                _fileDialogRecognitionRetry.Cancel();
            }
        }

        private void RetryFileDialogRecognition()
        {
            var foreground = _foregroundContextProvider.Capture();
            if (!_fileDialogRecognitionRetry.TryBeginAttempt(
                    foreground.WindowHandle,
                    out var windowHandle))
            {
                if (windowHandle != 0 &&
                    _fileDialogRecognitionRetry.HasPendingAttempt(windowHandle))
                {
                    ScheduleFileDialogRecognition(windowHandle);
                }
                return;
            }
            var targetContext = foreground.WindowHandle == windowHandle
                ? foreground
                : _foregroundContextProvider.Capture(new IntPtr(windowHandle));
            var fileDialog = FileDialogWindowAdapter.TryCapture(targetContext);
            if (fileDialog is not null)
            {
                CompleteFileDialogRecognition(windowHandle);
                ProcessFileDialogSearchHost(foreground, fileDialog);
                ProcessRecognizedFileDialog(fileDialog);
                return;
            }
            if (_fileDialogRecognitionRetry.HasPendingAttempt(windowHandle))
            {
                ScheduleFileDialogRecognition(windowHandle);
                return;
            }
        }

        private void CompleteFileDialogRecognition(long windowHandle)
        {
            _fileDialogRecognitionRetry.Complete(windowHandle);
            if (_fileDialogRecognitionWindowHandle == windowHandle)
            {
                _log.Write(
                    "info",
                    "quick_launch.file_dialog_recognized",
                    fields: new Dictionary<string, object?>
                    {
                        ["window_handle"] = windowHandle,
                        ["elapsed_ms"] = Stopwatch
                            .GetElapsedTime(_fileDialogRecognitionStartedAt)
                            .TotalMilliseconds
                    });
                _fileDialogRecognitionWindowHandle = 0;
                _fileDialogRecognitionStartedAt = 0;
            }
            _ = NativeMethods.KillTimer(
                Handle,
                (UIntPtr)FileDialogRecognitionTimerId);
        }

        private void CancelFileDialogRecognition()
        {
            _fileDialogRecognitionRetry.Cancel();
            _fileDialogRecognitionWindowHandle = 0;
            _fileDialogRecognitionStartedAt = 0;
            _ = NativeMethods.KillTimer(
                Handle,
                (UIntPtr)FileDialogRecognitionTimerId);
        }

        private void SyncOptionalWindowEventHooks()
        {
            if (_optionalHooksStopped) return;
            if (Handle == IntPtr.Zero && _installOptionalHookForTest is null) return;
            var dialogOrSwitch = _fileDialogSearchEnabled || _autoQuickSwitchEnabled;
            var taskbarOverlay = Volatile.Read(ref _taskbarOverlayPlacement) is not null;
            var resizeRecovery = _centeredResizeRecovery.HasPending;
            var needWindowHooks = dialogOrSwitch || taskbarOverlay;
            var needDirectoryOpusHooks = dialogOrSwitch;
            var needMoveSizeEndHook = taskbarOverlay || resizeRecovery;
            SyncOptionalHook(ref _fileDialogCreateHook, needWindowHooks, EventObjectCreate);
            SyncOptionalHook(ref _fileDialogDestroyHook, needWindowHooks, EventObjectDestroy);
            SyncOptionalHook(ref _fileDialogShowHook, needWindowHooks, EventObjectShow);
            SyncOptionalHook(ref _fileDialogHideHook, needWindowHooks, EventObjectHide);
            SyncOptionalHook(ref _fileDialogLocationHook, needWindowHooks, EventObjectLocationChange);
            SyncOptionalHook(ref _directoryOpusSelectionHook, needDirectoryOpusHooks, EventObjectSelection);
            SyncOptionalHook(ref _fileDialogNameHook, needWindowHooks, EventObjectNameChange);
            SyncOptionalHook(ref _directoryOpusFocusHook, needDirectoryOpusHooks, EventObjectFocus);
            SyncOptionalHook(ref _taskbarOverlayMoveSizeEndHook, needMoveSizeEndHook, EventSystemMoveSizeEnd);
        }

        private void SyncOptionalHook(ref IntPtr hook, bool needed, uint eventType)
        {
            if (needed)
            {
                if (hook == IntPtr.Zero)
                {
                    hook = InstallOptionalWindowEventHook(eventType);
                }
                return;
            }
            if (hook != IntPtr.Zero)
            {
                UninstallOptionalWindowEventHook(hook);
                hook = IntPtr.Zero;
            }
        }

        private void UninstallOptionalWindowEventHook(IntPtr hook)
        {
            if (hook == IntPtr.Zero) return;
            if (_uninstallOptionalHookForTest is not null)
            {
                _uninstallOptionalHookForTest(hook);
                return;
            }
            _ = NativeMethods.UnhookWinEvent(hook);
        }

        private IntPtr InstallOptionalWindowEventHook(uint eventType)
        {
            if (_installOptionalHookForTest is not null)
            {
                return _installOptionalHookForTest(eventType);
            }
            var hook = NativeMethods.SetWinEventHook(
                eventType,
                eventType,
                IntPtr.Zero,
                _fileDialogWindowCallback,
                0,
                0,
                WineventOutOfContext);
            if (hook == IntPtr.Zero)
            {
                _log.Write("warning", "quick_launch.file_dialog_window_hook_failed", null,
                    new Dictionary<string, object?>
                    {
                        ["event_type"] = eventType,
                        ["win32_error"] = Marshal.GetLastWin32Error()
                    });
            }
            return hook;
        }

        private void ProcessFileDialogSearchHost(
            ForegroundContext foreground,
            FileDialogContext? fileDialog)
        {
            if (!_fileDialogSearchEnabled)
            {
                return;
            }
            if (fileDialog is not null)
            {
                if (_autoQuickSwitch.LatestSource is { } latest &&
                    ThirdPartyFileManagerAdapter.IsRustyFilesSource(
                        latest.Context.WindowHandle,
                        latest.Context.HostContextId))
                {
                    _ = RefreshRustyFilesSourceFromWindow(latest, "dialog_open");
                }
                PublishFileDialogSearchHost(fileDialog);
                return;
            }
            if (IsNxToolsDesktopProcess(foreground.ProcessName))
            {
                return;
            }
            HideFileDialogSearchHost();
        }

        private static bool IsNxToolsDesktopProcess(string processName)
        {
            var name = Path.GetFileNameWithoutExtension(processName);
            return name.Equals("NxTools", StringComparison.OrdinalIgnoreCase) ||
                name.Equals("nxtools-desktop", StringComparison.OrdinalIgnoreCase);
        }

        private void PublishFileDialogSearchHost(FileDialogContext fileDialog)
        {
            var snapshot = FileDialogSearchHost.TryCapture(fileDialog);
            if (snapshot is null)
            {
                HideFileDialogSearchHost();
                return;
            }
            PublishFileDialogSearchHost(snapshot);
        }

        private void PublishFileDialogSearchHost(
            FileDialogSearchHostSnapshot snapshot,
            bool force = false)
        {
            var source = _autoQuickSwitch.LatestSource;
            if (_fileDialogSearchHostVisible &&
                _activeFileDialogSearchHost == snapshot &&
                _publishedFileDialogSearchSource == source &&
                !force)
            {
                return;
            }
            _activeFileDialogSearchHost = snapshot;
            _publishedFileDialogSearchSource = source;
            _fileDialogSearchHostVisible = true;
            _events.TryWrite(new QuickLaunchFileDialogSearchHostChangedEvent(
                snapshot.WindowHandle,
                snapshot.CurrentDirectory,
                snapshot.Left,
                snapshot.Top,
                snapshot.Width,
                snapshot.Height,
                snapshot.MonitorDpi,
                true,
                DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(),
                source));
        }

        private void HideFileDialogSearchHost(bool forget = false)
        {
            var snapshot = _activeFileDialogSearchHost;
            if (snapshot is null)
            {
                return;
            }
            if (_fileDialogSearchHostVisible)
            {
                _events.TryWrite(new QuickLaunchFileDialogSearchHostChangedEvent(
                    snapshot.WindowHandle,
                    snapshot.CurrentDirectory,
                    snapshot.Left,
                    snapshot.Top,
                    snapshot.Width,
                    snapshot.Height,
                    snapshot.MonitorDpi,
                    false,
                    DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(),
                    _autoQuickSwitch.LatestSource));
            }
            _fileDialogSearchHostVisible = false;
            if (forget)
            {
                _fileDialogGeometryUpdateGate.Cancel(snapshot.WindowHandle);
                var placement = Volatile.Read(ref _fileDialogSearchPlacement);
                if (placement?.OwnerWindowHandle == snapshot.WindowHandle)
                {
                    AnchoredWindowPlacement.Forget(new IntPtr(placement.WindowHandle));
                    Volatile.Write(ref _fileDialogSearchPlacement, null);
                }
                _activeFileDialogSearchHost = null;
                _publishedFileDialogSearchSource = null;
            }
        }

        private void OnFileDialogWindowChanged(
            IntPtr hook,
            uint eventType,
            IntPtr window,
            int objectId,
            int childId,
            uint eventThread,
            uint eventTime)
        {
            try
            {
                OnFileDialogWindowChangedCore(
                    hook,
                    eventType,
                    window,
                    objectId,
                    childId,
                    eventThread,
                    eventTime);
            }
            catch (Exception error)
            {
                PlatformExceptionDiagnostics.Record(
                    _log,
                    "platform.file_dialog_callback_failed",
                    error);
            }
        }

        private void OnFileDialogWindowChangedCore(
            IntPtr hook,
            uint eventType,
            IntPtr window,
            int objectId,
            int childId,
            uint eventThread,
            uint eventTime)
        {
            if (eventType == EventSystemMoveSizeEnd)
            {
                var moveSizeRoot = new IntPtr(NativeMethods.GetRootWindowHandle(window));
                RetryCenteredResizeForRoot(moveSizeRoot);
                var overlay = Volatile.Read(ref _taskbarOverlayPlacement);
                if (overlay is not null && window.ToInt64() == overlay.WindowHandle)
                {
                    _events.TryWrite(new TaskbarOverlayEditGestureFinishedEvent(
                        overlay.WindowHandle));
                }
                return;
            }
            if (eventType == EventObjectDestroy && objectId == ObjIdWindow && childId == 0)
            {
                ThirdPartyFileManagerAdapter.RetireWindow(window.ToInt64());
                _windowMaterials?.RetireWindow(window.ToInt64());
                RetirePointerMonitorWindow(window.ToInt64());
            }

            var rootWindowHandle = NativeMethods.GetRootWindowHandle(window);
            if ((eventType is EventObjectDestroy or EventObjectHide) && objectId == ObjIdWindow)
            {
                ExplorerCaptureWindowUnavailable(window.ToInt64());
            }
            if (TaskbarOverlayPlacement.IsTaskbarWindow(window) ||
                TaskbarOverlayPlacement.IsTaskbarWindow(new IntPtr(rootWindowHandle)))
            {
                _ = NativeMethods.PostMessage(
                    Handle,
                    WmTaskbarOverlayChanged,
                    IntPtr.Zero,
                    IntPtr.Zero);
            }

            if (eventType == EventObjectDestroy &&
                objectId == ObjIdWindow &&
                window.ToInt64() == _directorySourceRecognitionWindowHandle)
            {
                FailDirectorySourceRecognition("target_destroyed", null);
                return;
            }

            if (eventType is EventObjectFocus or EventObjectNameChange or EventObjectSelection)
            {
                QueueDirectoryOpusSourceRefresh(rootWindowHandle, eventType, objectId);
            }


            if ((eventType is EventObjectCreate or EventObjectShow) &&
                (_fileDialogRecognitionRetry.ShouldRetryForStructureChange(rootWindowHandle) ||
                 ((_fileDialogSearchEnabled || _autoQuickSwitchEnabled) &&
                  NativeMethods.IsForegroundWindowForTarget(new IntPtr(rootWindowHandle)))) &&
                Interlocked.Exchange(ref _fileDialogStructureRetryPosted, 1) == 0)
            {
                if (!NativeMethods.PostMessage(
                        Handle,
                        WmFileDialogStructureChanged,
                        IntPtr.Zero,
                        new IntPtr(rootWindowHandle)))
                {
                    Interlocked.Exchange(ref _fileDialogStructureRetryPosted, 0);
                }
                return;
            }

            var snapshot = _activeFileDialogSearchHost;
            if (!_fileDialogSearchEnabled ||
                snapshot is null ||
                rootWindowHandle != snapshot.WindowHandle)
            {
                return;
            }
            if ((eventType is EventObjectDestroy or EventObjectHide) &&
                objectId == ObjIdWindow &&
                window.ToInt64() == snapshot.WindowHandle)
            {
                HideFileDialogSearchHost(forget: eventType == EventObjectDestroy);
                return;
            }
            if (eventType == EventObjectLocationChange)
            {
                if (_fileDialogGeometryUpdateGate.TrySchedule(
                        snapshot.WindowHandle,
                        rootWindowHandle,
                        window.ToInt64(),
                        objectId,
                        eventType) &&
                    !NativeMethods.PostMessage(
                        Handle,
                        WmFileDialogGeometryChanged,
                        IntPtr.Zero,
                        new IntPtr(snapshot.WindowHandle)))
                {
                    _fileDialogGeometryUpdateGate.Cancel(snapshot.WindowHandle);
                }
                return;
            }
            if (eventType == EventObjectNameChange)
            {
                var foreground = _foregroundContextProvider.Capture(
                    new IntPtr(snapshot.WindowHandle));
                var dialog = FileDialogWindowAdapter.TryCapture(foreground);
                if (dialog is not null)
                {
                    PublishFileDialogSearchHost(dialog);
                }
            }
        }

        private void ReapplyTaskbarOverlayPlacement()
        {
            var placement = Volatile.Read(ref _taskbarOverlayPlacement);
            if (placement is null)
            {
                return;
            }
            var result = TaskbarOverlayPlacement.Place(placement);
            if (result.Success && result.Data == _taskbarOverlayAppliedBounds)
            {
                return;
            }
            _taskbarOverlayAppliedBounds = result.Data;
            _log.Write(
                result.Success ? "info" : "warning",
                result.Success
                    ? "download.taskbar_overlay.repositioned"
                    : "download.taskbar_overlay.reposition_failed",
                _taskbarOverlayCorrelationId,
                new Dictionary<string, object?>
                {
                    ["window_handle"] = placement.WindowHandle,
                    ["applied_bounds"] = result.Data,
                    ["error"] = result.Error
                });
            if (!result.Success)
            {
                ForgetTaskbarOverlayPlacement(placement.WindowHandle);
            }
        }

        private void OnSystemDisplaySettingsChanged(object? sender, EventArgs eventArgs)
        {
            _desktopEnvironment?.Signal();
            RequestTaskbarOverlayReposition();
        }

        private void OnSystemUserPreferenceChanged(
            object? sender,
            UserPreferenceChangedEventArgs eventArgs)
        {
            _desktopEnvironment?.Signal();
            RequestTaskbarOverlayReposition();
            // SystemEvents owns a broadcast window; marshal motion/theme reads to our STA.
            if (!_systemMotionStopped)
            {
                _ = NativeMethods.PostMessage(Handle, WmRefreshSystemMotion, IntPtr.Zero, IntPtr.Zero);
            }
        }

        private void OnSystemPowerModeChanged(object? sender, PowerModeChangedEventArgs eventArgs) =>
            RequestSystemPreferenceRefresh();
        private void OnSystemSessionSwitch(object? sender, SessionSwitchEventArgs eventArgs) =>
            RequestSystemPreferenceRefresh();
        private void RequestSystemPreferenceRefresh()
        {
            if (!_systemMotionStopped)
                _ = NativeMethods.PostMessage(Handle, WmRefreshSystemMotion, IntPtr.Zero, IntPtr.Zero);
        }

        private void RefreshSystemMotionPreference()
        {
            if (_systemMotionStopped) return;
            if (_systemMotion.Refresh(out var snapshot)) _pendingMotion.Stage(snapshot);
            if (_systemTheme.Refresh(out var themeSnapshot)) _pendingTheme.Stage(themeSnapshot);
            if (_systemMaterial.Refresh(out var materialSnapshot))
                _pendingMaterial.Stage(_windowMaterials?.UpdateCapabilities(materialSnapshot));
            PublishPendingSystemMotion();
        }

        private void PublishPendingSystemMotion()
        {
            if (_systemMotionStopped) return;
            var themeStarted = Stopwatch.GetTimestamp();
            var themeDelivered = _pendingTheme.TryPublish(value => _events.TryWrite(value));
            var delivered = _pendingMotion.TryPublish(value => _events.TryWrite(value));
            var materialDelivered = _pendingMaterial.TryPublish(
                _windowMaterials?.SnapshotEvent()?.SessionId ?? Guid.Empty, value => _events.TryWrite(value));
            if (_pendingMotion.HasPending || _pendingTheme.HasPending || _pendingMaterial.HasPending)
            {
                var timer = NativeMethods.SetTimer(Handle, (UIntPtr)SystemMotionRetryTimerId, 250, IntPtr.Zero);
                if (timer == UIntPtr.Zero)
                {
                    var nativeError = Marshal.GetLastWin32Error();
                    if (!_systemMotionRetryFailed)
                    {
                        _systemMotionRetryFailed = true;
                        try
                        {
                            _log.Write("warning", "system.preference.retry_timer_failed",
                                _pendingMaterial.PendingCorrelationId ?? _pendingTheme.PendingCorrelationId ?? _pendingMotion.PendingCorrelationId ?? Guid.Empty,
                                new Dictionary<string, object?>
                                {
                                    ["native_error_code"] = nativeError == 0 ? -1 : nativeError,
                                    ["pending_retained"] = true
                                });
                        }
                        catch { /* Diagnostics never retire the pending preference. */ }
                    }
                }
                else _systemMotionRetryFailed = false;
            }
            else
            {
                _ = NativeMethods.KillTimer(Handle, (UIntPtr)SystemMotionRetryTimerId);
                _systemMotionRetryFailed = false;
            }
            if (materialDelivered is not null)
            {
                try
                {
                    _log.Write(materialDelivered.NativeErrorCode == 0 ? "info" : "warning",
                        "system.material.capabilities_published", materialDelivered.CorrelationId,
                        new Dictionary<string, object?>
                        {
                            ["session_id"] = materialDelivered.SessionId, ["revision"] = materialDelivered.Revision,
                            ["supported"] = materialDelivered.Supported, ["transparency_enabled"] = materialDelivered.TransparencyEnabled,
                            ["high_contrast"] = materialDelivered.HighContrast, ["energy_saver"] = materialDelivered.EnergySaver,
                            ["remote_session"] = materialDelivered.RemoteSession, ["native_error_code"] = materialDelivered.NativeErrorCode,
                            ["system_backdrop"] = materialDelivered.SystemBackdrop, ["rounded_corners"] = materialDelivered.RoundedCorners,
                            ["elapsed_ms"] = Stopwatch.GetElapsedTime(themeStarted).TotalMilliseconds
                        });
                }
                catch { /* Diagnostics cannot alter preference delivery. */ }
            }
            if (themeDelivered is not null)
            {
                try
                {
                    _log.Write(themeDelivered.NativeErrorCode == 0 ? "info" : "warning",
                        "system.theme.preference_changed", themeDelivered.CorrelationId,
                        new Dictionary<string, object?>
                        {
                            ["dark"] = themeDelivered.Dark,
                            ["native_error_code"] = themeDelivered.NativeErrorCode,
                            ["elapsed_ms"] = Stopwatch.GetElapsedTime(themeStarted).TotalMilliseconds
                        });
                }
                catch { /* Diagnostic delivery cannot affect preference state. */ }
            }
            if (delivered is not null)
            {
                var started = Stopwatch.StartNew();
                try
                {
                    _log.Write(delivered.NativeErrorCode == 0 ? "info" : "warning",
                        "system.motion.preference_changed", delivered.CorrelationId,
                        new Dictionary<string, object?>
                        {
                            ["reduced_motion"] = delivered.ReducedMotion,
                            ["native_error_code"] = delivered.NativeErrorCode,
                            ["elapsed_ms"] = started.ElapsedMilliseconds
                        });
                }
                catch { /* Diagnostic delivery cannot affect preference state. */ }
            }
        }

        private void RequestTaskbarOverlayReposition()
        {
            _ = NativeMethods.PostMessage(
                Handle,
                WmTaskbarOverlayChanged,
                IntPtr.Zero,
                IntPtr.Zero);
        }

        private void FollowFileDialogSearchWindow(long rootWindowHandle)
        {
            var snapshot = _activeFileDialogSearchHost;
            var placement = Volatile.Read(ref _fileDialogSearchPlacement);
            if (!_fileDialogSearchEnabled ||
                !_fileDialogSearchHostVisible ||
                snapshot is null ||
                snapshot.WindowHandle != rootWindowHandle ||
                placement is null ||
                placement.OwnerWindowHandle != rootWindowHandle)
            {
                return;
            }
            var result = AnchoredWindowPlacement.Follow(
                new IntPtr(placement.WindowHandle),
                new IntPtr(placement.OwnerWindowHandle),
                placement.VisibleWidth,
                placement.VisibleHeight,
                placement.BottomOverlap,
                out var ownerVisible);
            if (!result.Success)
            {
                _log.Write(
                    "warning",
                    "quick_launch.file_dialog_search_follow_failed",
                    fields: new Dictionary<string, object?>
                    {
                        ["window_handle"] = placement.WindowHandle,
                        ["owner_window_handle"] = placement.OwnerWindowHandle,
                        ["error"] = result.Error
                    });
                return;
            }
            var refreshed = FileDialogSearchHost.RefreshGeometry(snapshot, ownerVisible);
            if (refreshed.MonitorDpi != snapshot.MonitorDpi)
            {
                PublishFileDialogSearchHost(refreshed);
            }
            else
            {
                _activeFileDialogSearchHost = refreshed;
            }
        }

        private void QueueAutoQuickSwitch(AutoQuickSwitchCandidate candidate)
        {
            if (candidate.Source.Host.Equals(DirectoryNavigationAdapter.ExplorerHost, StringComparison.Ordinal))
            {
                if (_explorerCaptureStopped || !_autoQuickSwitch.IsCurrent(candidate) ||
                    _explorerSource?.WindowHandle != candidate.SourceWindowHandle) return;
                ClearExplorerReturn("superseded");
                _explorerReturn = new(candidate, Guid.NewGuid(), Stopwatch.GetTimestamp(), DateTimeOffset.UtcNow.ToUnixTimeMilliseconds());
                LogExplorerCapture(_explorerReturn.CorrelationId, _explorerReturn.StartedAt, "accepted", "return");
                // Even a ready activation snapshot may predate Explorer navigation. Serialize one fresh
                // return read AFTER any in-flight activation read, rather than racing the same runner key.
                QueueExplorerDirectoryResolution(candidate.SourceWindowHandle);
                return;
            }
            var requestedAtUnixMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            _runExplorerWork(() =>
            {
                if (!_autoQuickSwitch.IsCurrent(candidate))
                {
                    return;
                }
                var sourceDirectory = candidate.Source.CurrentDirectory;
                if (string.IsNullOrWhiteSpace(sourceDirectory))
                {
                    _log.Write("warning", "quick_launch.auto_switch_source_failed", null,
                        new Dictionary<string, object?>
                        {
                            ["source_window_handle"] = candidate.SourceWindowHandle,
                            ["target_window_handle"] = candidate.Target.WindowHandle,
                            ["failure_kind"] = "capture_failed"
                        });
                    return;
                }
                if (!_autoQuickSwitch.IsCurrent(candidate) ||
                    !_isExplorerReturnForeground(candidate.Target.WindowHandle))
                {
                    return;
                }
                _events.TryWrite(new QuickLaunchAutoSwitchRequestedEvent(
                    candidate.Target,
                    sourceDirectory,
                    requestedAtUnixMs));
            });
        }

        private void PublishForeground(ForegroundContext context)
        {
            _events.TryWrite(new ForegroundChangedEvent(context));
            var (quiet, reason) = context.ProcessId != 0 &&
                (context.ProcessId == _consumerProcessId || context.ProcessId == (uint)Environment.ProcessId)
                    ? (false, "own_process")
                    : QuickLaunchSummonGate.EvaluateNotificationQuietMode(
                        QuickLaunchSummonGate.QueryWindowsFullscreenState());
            if (quiet != _lastNotificationFullscreenQuiet)
            {
                _lastNotificationFullscreenQuiet = quiet;
                _events.TryWrite(new FullscreenStateChangedEvent(quiet, reason, context.ProcessId));
            }
        }

        internal void FlushContextMenuPointerPress()
        {
            // Worker-only, bounded message barrier; no buffers whose lifetime can outlive timeout.
            _ = SendMessageTimeoutW(Handle, WmFlushContextMenuPointer, IntPtr.Zero, IntPtr.Zero,
                0x0002, 200, out _);
        }

        [DllImport("user32.dll", SetLastError = true)]
        private static extern IntPtr SendMessageTimeoutW(IntPtr window, int message, IntPtr wParam,
            IntPtr lParam, uint flags, uint timeout, out UIntPtr result);

        private void MonitorPointerPress()
        {
            PruneHiddenPointerMonitorSurfaces();
            var primaryDown = NativeMethods.IsPointerButtonDown(0x01);
            var secondaryDown = NativeMethods.IsPointerButtonDown(0x02);
            var pressed = (primaryDown && !_primaryPointerDown) ||
                          (secondaryDown && !_secondaryPointerDown);
            _primaryPointerDown = primaryDown;
            _secondaryPointerDown = secondaryDown;
            if (!pressed)
            {
                return;
            }

            var sampledAtUnixMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            var target = NativeMethods.GetPointerTarget();
            PublishPointerPress(target.WindowHandle, target.RootWindowHandle, target.ProcessId, sampledAtUnixMs);
        }

        internal void MonitorPointerPressForTest() => MonitorPointerPress();

        private void PruneHiddenPointerMonitorSurfaces()
        {
            var removed = false;
            lock (_pointerMonitorGate)
            {
                if (_pointerMonitoredSurfaces.Count > 0)
                {
                    var isVisible = _isWindowVisibleForTest ?? (Func<long, bool>)(static handle =>
                        NativeMethods.IsWindowVisibleForSurface(new IntPtr(handle)));
                    foreach (var surface in _pointerMonitoredSurfaces.ToArray())
                    {
                        if (!isVisible(surface))
                        {
                            _pointerMonitoredSurfaces.Remove(surface);
                            removed = true;
                        }
                    }
                }
            }
            if (removed)
            {
                SyncPointerMonitor();
            }
        }

        private bool IsForegroundHotkeysDisabled(out ForegroundContext foreground)
        {
            foreground = _foregroundContextProvider.Capture();
            return _clipboardAppRules.IsHotkeysDisabled(foreground.ProcessName);
        }

        private void PublishPanelRequest()
        {
            if (IsForegroundHotkeysDisabled(out _))
            {
                return;
            }
            var decision = QuickLaunchSummonGate.DispatchObserved(
                triggerEnabled: _clipboardPause.IsEnabled,
                suppressInFullscreen: _clipboardSuppressInFullscreen,
                trigger: QuickLaunchSummonTrigger.ClipboardHotKey,
                queryFullscreenState: QuickLaunchSummonGate.QueryWindowsFullscreenState,
                publish: correlationId => PublishPanelRequestCore(correlationId));
            if (!_quickLaunchSummonDiagnosticGate.TryAcquire(decision, out var suppressedFailureCount))
            {
                return;
            }
            try
            {
                _log.Write(
                    decision.QueryHresult is null && decision.ForegroundHresult is null ? "info" : "warning",
                    "clipboard.summon_decision",
                    decision.CorrelationId,
                    new Dictionary<string, object?>
                    {
                        ["decision"] = decision.Suppressed ? "suppressed" : "published",
                        ["fullscreen_kind"] = decision.FullscreenKind.ToString(),
                        ["fullscreen_reason"] = decision.FullscreenReason,
                        ["notification_state"] = decision.NotificationState,
                        ["native_hresult"] = decision.QueryHresult,
                        ["foreground_native_error_code"] = decision.ForegroundHresult,
                        ["elapsed_ms"] = decision.ElapsedMilliseconds,
                        ["suppressed_failure_count"] = suppressedFailureCount
                    });
            }
            catch
            {
                // Logging must never change clipboard capture or panel publication.
            }
        }

        private void PublishClipboardQueueHotKeyRequest(string action)
        {
            if (!_clipboardPause.IsEnabled || IsForegroundHotkeysDisabled(out var target))
            {
                return;
            }
            var correlationId = Guid.NewGuid();
            var cursor = NativeMethods.GetCursorLocation();
            var requestedAtUnixMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            _events.TryWrite(new ClipboardQueueHotKeyRequestedEvent(
                action,
                target,
                cursor.Monitor,
                requestedAtUnixMs,
                correlationId));
        }

        private void HandleQuickPasteTriggerHotKey()
        {
            if (!_clipboardPause.IsEnabled)
            {
                return;
            }
            if (!_quickPasteSession.IsActive)
            {
                if (IsForegroundHotkeysDisabled(out _))
                {
                    return;
                }
                _ = QuickLaunchSummonGate.DispatchObserved(
                    triggerEnabled: _clipboardPause.IsEnabled,
                    suppressInFullscreen: _clipboardSuppressInFullscreen,
                    trigger: QuickLaunchSummonTrigger.ClipboardHotKey,
                    queryFullscreenState: QuickLaunchSummonGate.QueryWindowsFullscreenState,
                    publish: correlationId =>
                    {
                        var action = _quickPasteSession.OnTriggerHotKey(vk => NativeMethods.IsKeyDown((ushort)vk));
                        if (_quickPasteSession.RetireIfReleased(vk => NativeMethods.IsKeyDown((ushort)vk)))
                        {
                            // A tap shorter than the hotkey dispatch ends on the cancel row.
                            return;
                        }
                        _quickPasteWheel?.Start();
                        PublishClipboardQuickPasteEvent(action, correlationId);
                    });
                return;
            }
            var stepAction = _quickPasteSession.OnTriggerHotKey(vk => NativeMethods.IsKeyDown((ushort)vk));
            PublishClipboardQuickPasteEvent(stepAction, Guid.NewGuid());
        }

        private void HandleQuickPasteHookAction(int actionCode)
        {
            var action = actionCode switch
            {
                1 => "step_next",
                2 => "step_previous",
                3 => "switch_tab",
                4 => "commit",
                5 => "cancel",
                6 => "commit_image_path",
                _ => null
            };
            if (action is null)
            {
                return;
            }
            if (!_quickPasteSession.IsActive)
            {
                _quickPasteWheel?.Stop();
            }
            PublishClipboardQuickPasteEvent(action, Guid.NewGuid());
        }

        private void PublishClipboardQuickPasteEvent(string action, Guid correlationId)
        {
            var target = _foregroundContextProvider.Capture();
            var cursor = NativeMethods.GetCursorLocation();
            var requestedAtUnixMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            _events.TryWrite(new ClipboardQuickPastePlatformEvent(
                action,
                target,
                cursor.Position.X,
                cursor.Position.Y,
                cursor.Dpi,
                cursor.Monitor,
                requestedAtUnixMs,
                correlationId));
        }

        private void PublishClipboardNumberKeyRequest(byte index)
        {
            if (!_clipboardPause.IsEnabled || !_globalNumberKeysEnabled)
            {
                return;
            }
            if (IsForegroundHotkeysDisabled(out var target))
            {
                return;
            }
            _ = QuickLaunchSummonGate.DispatchObserved(
                triggerEnabled: _clipboardPause.IsEnabled && _globalNumberKeysEnabled,
                suppressInFullscreen: _clipboardSuppressInFullscreen,
                trigger: QuickLaunchSummonTrigger.ClipboardHotKey,
                queryFullscreenState: QuickLaunchSummonGate.QueryWindowsFullscreenState,
                publish: correlationId =>
                {
                    var requestedAtUnixMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
                    _events.TryWrite(new ClipboardNumberKeyRequestedEvent(
                        index,
                        target,
                        requestedAtUnixMs,
                        correlationId));
                });
        }

        private void SampleMiddleMouseTrigger()
        {
            if (!_clipboardMiddleMouse.IsEnabled || !_clipboardPause.IsEnabled)
            {
                return;
            }
            var middleDown = NativeMethods.IsPointerButtonDown(0x04);
            var ctrlDown = NativeMethods.IsKeyDown(ActivationModifierReleaser.VkControl);
            var altDown = NativeMethods.IsKeyDown(ActivationModifierReleaser.VkMenu);
            var shiftDown = NativeMethods.IsKeyDown(ActivationModifierReleaser.VkShift);
            var winDown = NativeMethods.IsKeyDown(ActivationModifierReleaser.VkLWin) ||
                          NativeMethods.IsKeyDown(ActivationModifierReleaser.VkRWin);
            if (_clipboardMiddleMouse.Sample(middleDown, ctrlDown, altDown, shiftDown, winDown, Environment.TickCount64) &&
                _clipboardHotKeyDebouncer.TryAccept(Environment.TickCount64))
            {
                PublishPanelRequest();
            }
        }

        private void PublishPanelRequestCore(Guid correlationId)
        {
            var target = _foregroundContextProvider.Capture();
            var cursor = NativeMethods.GetCursorLocation();
            var requestedAtUnixMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            var eventSequence = NextPlatformEventSequence();
            _events.TryWrite(new ClipboardPanelRequestedEvent(
                target,
                cursor.Position.X,
                cursor.Position.Y,
                cursor.DisplayIndex,
                cursor.Dpi,
                requestedAtUnixMs,
                eventSequence,
                correlationId, cursor.Monitor));
        }

        private void PublishQuickLaunchPanelRequest(QuickLaunchSummonTrigger trigger)
        {
            var decision = QuickLaunchSummonGate.DispatchObserved(
                _quickLaunchTriggerEnabled && !_quickLaunchRecording,
                _quickLaunchSuppressInExclusiveFullscreen,
                trigger,
                QuickLaunchSummonGate.QueryWindowsFullscreenState,
                correlationId => PublishQuickLaunchPanelRequestCore(correlationId));
            if (!_quickLaunchSummonDiagnosticGate.TryAcquire(decision, out var suppressedFailureCount))
            {
                return;
            }
            try
            {
                _log.Write(
                    decision.QueryHresult is null && decision.ForegroundHresult is null ? "info" : "warning",
                    "quick_launch.summon_decision",
                    decision.CorrelationId,
                    new Dictionary<string, object?>
                    {
                        ["trigger"] = decision.Trigger == QuickLaunchSummonTrigger.HotKey
                            ? "registered_hotkey"
                            : "double_control",
                        ["decision"] = !decision.TriggerEnabled
                            ? "disabled"
                            : decision.Suppressed ? "suppressed" : "published",
                        ["fullscreen_kind"] = decision.FullscreenKind.ToString(),
                        ["fullscreen_reason"] = decision.FullscreenReason,
                        ["notification_state"] = decision.NotificationState,
                        ["native_hresult"] = decision.QueryHresult,
                        ["foreground_native_error_code"] = decision.ForegroundHresult,
                        ["elapsed_ms"] = decision.ElapsedMilliseconds,
                        ["suppressed_failure_count"] = suppressedFailureCount
                    });
            }
            catch
            {
                // Logging must never change whether the panel summon is dispatched.
            }
        }

        private void PublishQuickLaunchPanelRequestCore(Guid correlationId)
        {
            var target = _foregroundContextProvider.Capture();
            var cursor = NativeMethods.GetCursorLocation();
            var requestedAtUnixMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            var deferDirectoryCapture =
                DirectoryNavigationAdapter.RequiresElevatedHelper(target);
            var oneCommander = Path.GetFileNameWithoutExtension(target.ProcessName)
                .Equals("OneCommander", StringComparison.OrdinalIgnoreCase);
            var directoryNavigationContext = deferDirectoryCapture
                ? oneCommander ? _elevatedDirectoryNavigation.TryCapture(target) : null
                : DirectoryNavigationAdapter.TryCaptureLocal(target);
            _events.TryWrite(new QuickLaunchPanelRequestedEvent(
                target,
                cursor.Position.X,
                cursor.Position.Y,
                cursor.DisplayIndex,
                cursor.Dpi,
                requestedAtUnixMs,
                directoryNavigationContext,
                correlationId, cursor.Monitor));
            if (directoryNavigationContext is null && !oneCommander &&
                deferDirectoryCapture)
            {
                _ = Task.Run(() =>
                {
                    if (!IsQuickLaunchContextRequestCurrent(
                            requestedAtUnixMs,
                            DateTimeOffset.UtcNow.ToUnixTimeMilliseconds()))
                    {
                        return;
                    }
                    var resolved =
                        _elevatedDirectoryNavigation.TryCapture(target);
                    if (resolved is not null &&
                        IsQuickLaunchContextRequestCurrent(
                            requestedAtUnixMs,
                            DateTimeOffset.UtcNow.ToUnixTimeMilliseconds()))
                    {
                        _events.TryWrite(
                            new QuickLaunchDirectoryContextResolvedEvent(
                                target.WindowHandle,
                                requestedAtUnixMs,
                                resolved));
                    }
                });
            }
        }

        private bool RetireReleasedQuickPaste()
        {
            if (!_quickPasteSession.RetireIfReleased(vk => NativeMethods.IsKeyDown((ushort)vk)))
            {
                return false;
            }
            PostQuickPasteHookAction("cancel");
            return true;
        }

        private bool OnQuickPasteWheel(int delta)
        {
            if (RetireReleasedQuickPaste() || !_quickPasteSession.IsActive)
            {
                return false;
            }
            if (_quickPasteSession.OnWheel(delta) is { } action)
            {
                PostQuickPasteHookAction(action);
            }
            return true;
        }

        private bool OnGlobalKeyDownSwallow(int virtualKey, uint timestamp)
        {
            if (RetireReleasedQuickPaste())
            {
                return false;
            }
            var qpAction = _quickPasteSession.OnHookKeyDown(virtualKey);
            if (qpAction is not null)
            {
                PostQuickPasteHookAction(qpAction);
                return true;
            }
            return false;
        }

        private void OnGlobalKeyDown(int virtualKey, uint timestamp)
        {
            if (_quickLaunchKeyboardGesture.OnKeyDown(virtualKey, timestamp))
                PostOrdinaryQuickLaunchGesture();
            var tick = unchecked((uint)Environment.TickCount);
            _clipboardDoubleTap.OnKeyDown(virtualKey, tick);
        }

        private void OnGlobalKeyUp(int virtualKey)
        {
            if (_quickLaunchKeyboardGesture.OnKeyUp(virtualKey))
                PostOrdinaryQuickLaunchGesture();
            var tick = unchecked((uint)Environment.TickCount);
            if (_clipboardDoubleTap.OnKeyUp(virtualKey, tick))
            {
                _ = NativeMethods.PostMessage(_quickLaunchGestureWindow, WmClipboardDoubleTap, IntPtr.Zero, IntPtr.Zero);
            }
            var qpAction = _quickPasteSession.OnHookKeyUp(virtualKey, vk => NativeMethods.IsKeyDown((ushort)vk));
            if (qpAction is not null)
            {
                PostQuickPasteHookAction(qpAction);
            }
        }

        private void PostQuickPasteHookAction(string action)
        {
            var code = action switch
            {
                "step_next" => 1,
                "step_previous" => 2,
                "switch_tab" => 3,
                "commit" => 4,
                "cancel" => 5,
                "commit_image_path" => 6,
                _ => 0
            };
            if (code != 0)
            {
                _ = NativeMethods.PostMessage(_quickLaunchGestureWindow, WmClipboardQuickPasteHookAction, new IntPtr(code), IntPtr.Zero);
            }
        }

        private void PostOrdinaryQuickLaunchGesture() =>
            _ = NativeMethods.PostMessage(_quickLaunchGestureWindow, WmQuickLaunchGesture,
                new IntPtr(_quickLaunchKeyboardGesture.Timestamp),
                new IntPtr(_quickLaunchKeyboardGesture.Generation));

        private void ResetQuickLaunchGesture()
        {
            var configuration = new QuickLaunchKeyboardConfiguration(
                _quickLaunchTriggerEnabled,
                _quickLaunchRecording,
                _quickLaunchTrigger.Kind,
                ++_quickLaunchGestureResetGeneration);
            _quickLaunchKeyboardGesture.Publish(configuration);
            (_elevatedDirectoryNavigation as IElevatedInputChannel)?.ConfigureInput(
                new ElevatedInputConfiguration(Handle.ToInt64(), configuration, Guid.NewGuid()));
        }


        private void DrainPasteRequests()
        {
            // A paste owns the clipboard and the target foreground until it ends, so requests run
            // one at a time in arrival order. Each paste posts WmExecutePaste again when it ends.
            if (Volatile.Read(ref _pasteRunning) != 0)
            {
                return;
            }
            while (_pasteRequests.TryDequeue(out var request))
            {
                if (request.CancellationToken.IsCancellationRequested)
                {
                    request.Completion.TrySetCanceled(request.CancellationToken);
                    continue;
                }
                var targetProcessName = request.Command.PasteAfterWrite && request.Command.TargetWindowHandle != 0
                    ? ForegroundContextProvider.TryCaptureProcessName(new IntPtr(request.Command.TargetWindowHandle))
                    : string.Empty;
                var pasteKey = ClipboardPasteKeyResolver.Resolve(
                    _pasteKeyMode,
                    targetProcessName,
                    _ctrlVHotkeyConflict,
                    _shiftInsertHotkeyConflict);
                var imageFallbackMode = _imagePasteFallbackMode;
                var forceImagePath = _clipboardAppRules.ShouldPasteImageAsPath(targetProcessName);
                Volatile.Write(ref _pasteRunning, 1);
                // Activation retries, modifier release and the elevated helper can wait for seconds.
                // Off this thread, hotkeys, tray and clipboard messages keep dispatching meanwhile.
                _ = Task.Run(() =>
                {
                    try
                    {
                        request.Completion.TrySetResult(
                            new WindowsPasteCoordinator(this, _log,
                                _elevatedDirectoryNavigation as IElevatedPasteInput).Execute(
                                request.Command,
                                request.CorrelationId,
                                pasteKey,
                                imageFallbackMode,
                                forceImagePath,
                                targetProcessName));
                    }
                    catch (Exception error)
                    {
                        request.Completion.TrySetException(error);
                    }
                    finally
                    {
                        Volatile.Write(ref _pasteRunning, 0);
                        _ = NativeMethods.PostMessage(
                            Handle, WmExecutePaste, IntPtr.Zero, IntPtr.Zero);
                    }
                });
                return;
            }
            // A following paste replaces the clipboard, so the listener waits for the last one.
            _delayedImageProbeActive = false;
            if (_clipboardUpdateDeferred)
            {
                _clipboardUpdateDeferred = false;
                HandleClipboardUpdate();
            }
            if (_queueStepDuringPaste is { } step)
            {
                _queueStepDuringPaste = null;
                PublishClipboardQueueHotKeyRequest(step);
            }
        }

        private void RequestClipboardQueueStep(string action)
        {
            if (Volatile.Read(ref _pasteRunning) != 0)
            {
                _queueStepDuringPaste ??= action;
                return;
            }
            PublishClipboardQueueHotKeyRequest(action);
        }

        /// <summary>
        /// Runs one clipboard step of the running paste on this window's thread, which owns the
        /// clipboard and serves its delayed formats. Called from the paste worker only; false means
        /// the window stopped before the step could run.
        /// </summary>
        private bool RunPasteClipboardStep(Action run)
        {
            var step = new PasteClipboardStep(run, new TaskCompletionSource<bool>(
                TaskCreationOptions.RunContinuationsAsynchronously));
            lock (_pasteStepGate)
            {
                if (_pasteStepsStopped)
                {
                    return false;
                }
                Volatile.Write(ref _pasteClipboardStep, step);
                if (!NativeMethods.PostMessage(
                        Handle, WmPasteClipboardStep, IntPtr.Zero, IntPtr.Zero))
                {
                    Volatile.Write(ref _pasteClipboardStep, null);
                    return false;
                }
            }
            return step.Completion.Task.GetAwaiter().GetResult();
        }

        private void RunPendingPasteClipboardStep()
        {
            if (Interlocked.Exchange(ref _pasteClipboardStep, null) is not { } step)
            {
                return;
            }
            try
            {
                step.Run();
                step.Completion.TrySetResult(true);
            }
            catch (Exception error)
            {
                step.Completion.TrySetException(error);
            }
        }

        private void DrainClipboardConfigurationRequests()
        {
            while (_configurationRequests.TryDequeue(out var request))
            {
                if (request.CancellationToken.IsCancellationRequested)
                {
                    request.Completion.TrySetCanceled(request.CancellationToken);
                    continue;
                }
                var started = Stopwatch.GetTimestamp();
                WriteClipboardConfigurationDiagnostic("started", request, started, null);
                var result = ApplyClipboardConfiguration(request.Command);
                WriteClipboardConfigurationDiagnostic("completed", request, started, result);
                request.Completion.TrySetResult(result);
            }
        }

        private void DrainClipboardHotKeyRecordingRequests()
        {
            while (_hotKeyRecordingRequests.TryDequeue(out var request))
            {
                if (request.CancellationToken.IsCancellationRequested)
                {
                    request.Completion.TrySetCanceled(request.CancellationToken);
                    continue;
                }
                var result = request.Command.Recording
                    ? _hotKeyRegistration.BeginRecording()
                    : _hotKeyRegistration.CancelRecording();
                _clipboardDoubleTap.SetSuspended(request.Command.Recording);
                SuspendAuxiliaryClipboardHotKeys(request.Command.Recording);
                request.Completion.TrySetResult(result);
            }
        }

        private void DrainQuickLaunchConfigurationRequests()
        {
            while (_quickLaunchConfigurationRequests.TryDequeue(out var request))
            {
                if (request.CancellationToken.IsCancellationRequested)
                {
                    request.Completion.TrySetCanceled(request.CancellationToken);
                    continue;
                }

                var startedAt = Stopwatch.GetTimestamp();
                WriteQuickLaunchDiagnostic("info", "quick_launch.configuration.started", request.CorrelationId,
                    new Dictionary<string, object?>
                    {
                        ["stage"] = "windows_apply",
                        ["suppress_in_exclusive_fullscreen"] = request.Command.SuppressInExclusiveFullscreen
                    });
                var result = ApplyQuickLaunchConfiguration(request.Command, request.CorrelationId);
                if (result.Success)
                {
                    _quickLaunchSuppressInExclusiveFullscreen = request.Command.SuppressInExclusiveFullscreen;
                }
                WriteQuickLaunchDiagnostic(result.Success ? "info" : "error",
                    result.Success ? "quick_launch.configuration.applied" : "quick_launch.configuration.failed",
                    request.CorrelationId,
                    new Dictionary<string, object?>
                    {
                        ["stage"] = result.Data ?? "windows_apply",
                        ["success"] = result.Success,
                        ["native_hresult"] = result.NativeErrorCode,
                        ["elapsed_ms"] = Stopwatch.GetElapsedTime(startedAt).TotalMilliseconds
                    });
                request.Completion.TrySetResult(result);
            }
        }

        private void DrainQuickLaunchHotKeyRecordingRequests()
        {
            while (_quickLaunchHotKeyRecordingRequests.TryDequeue(out var request))
            {
                if (request.CancellationToken.IsCancellationRequested)
                {
                    request.Completion.TrySetCanceled(request.CancellationToken);
                    continue;
                }
                var result = SetQuickLaunchRecording(request.Command.Recording);
                request.Completion.TrySetResult(result);
            }
        }

        private void WriteQuickLaunchDiagnostic(
            string level,
            string eventName,
            Guid correlationId,
            IReadOnlyDictionary<string, object?> fields)
        {
            try
            {
                _log.Write(level, eventName, correlationId, fields);
            }
            catch
            {
                // Diagnostics cannot change hotkey registration or summon results.
            }
        }

        private WindowsCommandResult ApplyClipboardConfiguration(ConfigureClipboardCommand command)
        {
            var combinedExclusions = ClipboardAppRuleSet.CombineCaptureExclusions(
                command.ExcludedProcesses,
                command.AppRules);
            var requestedExclusions = ClipboardCaptureExclusions.Create(combinedExclusions);
            var requestedLimits = ClipboardCaptureLimits.From(command);
            if (!ClipboardHotKeyBinding.TryCreate(command, out var binding, out var error))
            {
                return new WindowsCommandResult(false, error);
            }

            // Privacy exclusions do not depend on whether the requested global hotkey is available.
            _captureExclusions = requestedExclusions;
            _clipboardAppRules = ClipboardAppRuleSet.Create(command.AppRules);
            _pasteKeyMode = ClipboardPasteKeyResolver.ParseMode(command.PasteKeyMode);
            _imagePasteFallbackMode = ClipboardImagePathFallback.ParseMode(command.ImagePasteFallbackMode);
            _ctrlVHotkeyConflict = command.CtrlVHotkeyConflict;
            _shiftInsertHotkeyConflict = command.ShiftInsertHotkeyConflict;

            var capture = ApplyClipboardCaptureEnabled(command.Enabled);
            var registration = _hotKeyRegistration.Apply(binding, command.Enabled && capture.Success);
            if (!capture.Success) return capture;
            _captureLimits = requestedLimits;
            _clipboardSuppressInFullscreen = command.SuppressInFullscreen;
            var active = command.Enabled && capture.Success;
            ApplyOptionalQueueHotKey(_queueCollectHotKeyRegistration, command.QueueCollectHotkey, "clipboard-queue-collect", active);
            ApplyOptionalQueueHotKey(_queuePasteNextHotKeyRegistration, command.QueuePasteNextHotkey, "clipboard-queue-next", active);
            ApplyOptionalQueueHotKey(_queuePastePreviousHotKeyRegistration, command.QueuePastePreviousHotkey, "clipboard-queue-previous", active);
            ApplyClipboardDoubleTapConfiguration(command.DoubleTap, active);
            ApplyClipboardMiddleMouseConfiguration(command.MiddleMouse, active);
            ApplyClipboardQuickPasteConfiguration(command.QuickPasteHotkey, active);
            ApplyClipboardGlobalNumberKeys(command.GlobalNumberKeysEnabled, active);
            return registration.Success ? new WindowsCommandResult(true) : registration;
        }

        private void SuspendAuxiliaryClipboardHotKeys(bool recording)
        {
            if (recording)
            {
                _quickPasteSession.Cancel();
                _quickPasteWheel?.Stop();
                _ = _quickPasteHotKeyRegistration?.BeginRecording();
                _ = _queueCollectHotKeyRegistration?.BeginRecording();
                _ = _queuePasteNextHotKeyRegistration?.BeginRecording();
                _ = _queuePastePreviousHotKeyRegistration?.BeginRecording();
                foreach (var reg in _numberKeyHotKeyRegistrations)
                {
                    _ = reg?.BeginRecording();
                }
            }
            else
            {
                _ = _quickPasteHotKeyRegistration?.CancelRecording();
                _ = _queueCollectHotKeyRegistration?.CancelRecording();
                _ = _queuePasteNextHotKeyRegistration?.CancelRecording();
                _ = _queuePastePreviousHotKeyRegistration?.CancelRecording();
                foreach (var reg in _numberKeyHotKeyRegistrations)
                {
                    _ = reg?.CancelRecording();
                }
            }
        }

        private void ApplyClipboardDoubleTapConfiguration(ClipboardDoubleTapSpec? spec, bool enabled)
        {
            _clipboardDoubleTap.Configure(spec, enabled);
            if (_clipboardDoubleTap.IsEnabled)
            {
                _ = _quickLaunchKeyboardMonitor?.TryInstall(Guid.NewGuid());
            }
        }

        private void ApplyClipboardMiddleMouseConfiguration(ClipboardMiddleMouseSpec? spec, bool enabled)
        {
            _clipboardMiddleMouse.Configure(spec, enabled);
            if (_clipboardMiddleMouse.IsEnabled && !_middleMouseTimerActive && Handle != IntPtr.Zero)
            {
                if (NativeMethods.SetTimer(Handle, (UIntPtr)MiddleMouseTimerId, MiddleMouseIntervalMs, IntPtr.Zero) != UIntPtr.Zero)
                {
                    _middleMouseTimerActive = true;
                }
            }
            else if (!_clipboardMiddleMouse.IsEnabled && _middleMouseTimerActive && Handle != IntPtr.Zero)
            {
                _ = NativeMethods.KillTimer(Handle, (UIntPtr)MiddleMouseTimerId);
                _middleMouseTimerActive = false;
            }
        }

        private void ApplyClipboardQuickPasteConfiguration(ClipboardQueueHotKeySpec? spec, bool enabled)
        {
            _quickPasteWheel?.Stop();
            if (_quickPasteHotKeyRegistration is null)
            {
                return;
            }
            if (!enabled || spec is null)
            {
                _quickPasteSession.Configure(0);
                _ = _quickPasteHotKeyRegistration.Apply(_quickPasteHotKeyRegistration.Current, enabled: false);
                return;
            }
            if (!ClipboardHotKeyBinding.TryCreate(spec, "clipboard-quick-paste", out var binding, out var parseError))
            {
                _quickPasteSession.Configure(0);
                _log.Write("warning", "clipboard.quick_paste.hotkey_invalid", Guid.NewGuid(),
                    new Dictionary<string, object?> { ["reason"] = parseError });
                _ = _quickPasteHotKeyRegistration.Apply(_quickPasteHotKeyRegistration.Current, enabled: false);
                return;
            }
            var applied = _quickPasteHotKeyRegistration.Apply(binding, enabled: true);
            if (!applied.Success)
            {
                _quickPasteSession.Configure(0);
                _log.Write("warning", "clipboard.quick_paste.hotkey_conflict", Guid.NewGuid(),
                    new Dictionary<string, object?>
                    {
                        ["native_error_code"] = applied.NativeErrorCode,
                        ["reason"] = applied.Error
                    });
                return;
            }
            _quickPasteSession.Configure(binding.Modifiers);
            _ = _quickLaunchKeyboardMonitor?.TryInstall(Guid.NewGuid());
        }

        private void ApplyClipboardGlobalNumberKeys(bool globalEnabled, bool clipboardActive)
        {
            _globalNumberKeysEnabled = globalEnabled && clipboardActive;
            for (var index = 0; index < _numberKeyHotKeyRegistrations.Length; index++)
            {
                var reg = _numberKeyHotKeyRegistrations[index];
                if (reg is null) continue;
                var applied = reg.Apply(reg.Current, enabled: _globalNumberKeysEnabled);
                if (!applied.Success && _globalNumberKeysEnabled)
                {
                    _log.Write("warning", "clipboard.number_key.hotkey_conflict", Guid.NewGuid(),
                        new Dictionary<string, object?>
                        {
                            ["index"] = index + 1,
                            ["native_error_code"] = applied.NativeErrorCode,
                            ["reason"] = applied.Error
                        });
                }
            }
        }

        private void ApplyOptionalQueueHotKey(
            ClipboardHotKeyRegistration? registration,
            ClipboardQueueHotKeySpec? spec,
            string feature,
            bool enabled)
        {
            if (registration is null) return;
            if (!enabled || spec is null)
            {
                _ = registration.Apply(registration.Current, enabled: false);
                return;
            }
            if (!ClipboardHotKeyBinding.TryCreate(spec, feature, out var binding, out var parseError))
            {
                _log.Write("warning", "clipboard.queue.hotkey_invalid", Guid.NewGuid(),
                    new Dictionary<string, object?> { ["feature"] = feature, ["reason"] = parseError });
                _ = registration.Apply(registration.Current, enabled: false);
                return;
            }
            var applied = registration.Apply(binding, enabled: true);
            if (!applied.Success)
            {
                _log.Write("warning", "clipboard.queue.hotkey_conflict", Guid.NewGuid(),
                    new Dictionary<string, object?>
                    {
                        ["feature"] = feature,
                        ["native_error_code"] = applied.NativeErrorCode,
                        ["reason"] = applied.Error
                    });
            }
        }

        private void WriteClipboardConfigurationDiagnostic(string stage, ClipboardConfigurationRequest request,
            long started, WindowsCommandResult? result)
        {
            try
            {
                _log.Write(result?.Success == false ? "warning" : "info", "clipboard.configuration." + stage,
                    request.CorrelationId, new Dictionary<string, object?>
                    {
                        ["enabled"] = request.Command.Enabled,
                        ["success"] = result?.Success,
                        ["native_error_code"] = result?.NativeErrorCode,
                        ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds
                    });
            }
            catch { /* Diagnostics do not alter applied feature availability. */ }
        }


        private void WriteDesktopShellDiagnostic(
            string level,
            string eventName,
            Guid correlationId,
            IReadOnlyDictionary<string, object?> fields)
        {
            try
            {
                _log.Write(level, eventName, correlationId, fields);
            }
            catch
            {
                // Diagnostics must not affect desktop-shell configuration results.
            }
        }

        private void DrainDesktopShellConfigurationRequests()
        {
            while (_desktopShellConfigurationRequests.TryDequeue(out var request))
            {
                if (request.CancellationToken.IsCancellationRequested)
                {
                    request.Completion.TrySetCanceled(request.CancellationToken);
                    continue;
                }

                var started = Stopwatch.GetTimestamp();
                WriteDesktopShellDiagnostic("info", "desktop_shell.started", request.CorrelationId,
                    new Dictionary<string, object?> { ["stage"] = "windows_apply" });
                var result = ApplyDesktopShellConfiguration(request.Command, request.CorrelationId);
                WriteDesktopShellDiagnostic(result.Success ? "info" : "error",
                    result.Success ? "desktop_shell.applied" : "desktop_shell.apply_failed",
                    request.CorrelationId,
                    new Dictionary<string, object?>
                    {
                        ["stage"] = result.Data ?? "unknown",
                        ["success"] = result.Success,
                        ["native_error_code"] = result.NativeErrorCode,
                        ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds
                    });
                request.Completion.TrySetResult(result);
            }
        }


        private WindowsCommandResult ApplyDesktopShellConfiguration(
            ConfigureDesktopShellCommand command,
            Guid correlationId)
        {
            var failureStage = "desktop_executable_lookup";
            try
            {
                var requiresDesktopExecutable =
                    command.StartOnLoginSilently || command.TrayIconVisible;
                var desktopExecutable = requiresDesktopExecutable
                    ? WindowsPlatformAdapter.ResolveApprovedDesktopExecutablePath()
                    : null;
                if (requiresDesktopExecutable && desktopExecutable is null)
                {
                    return new WindowsCommandResult(
                        false,
                        "The approved protected NxTools desktop executable is unavailable.",
                        Data: "desktop_executable_unavailable");
                }

                failureStage = "startup_registration";
                using (var runKey = Registry.CurrentUser.CreateSubKey(
                           @"Software\Microsoft\Windows\CurrentVersion\Run",
                           writable: true))
                {
                    if (runKey is null)
                    {
                        return new WindowsCommandResult(
                            false,
                            "Windows startup registry is unavailable.",
                            Data: "startup_registration_failed");
                    }
                    var startup = ApplyStartupRegistration(
                        runKey,
                        desktopExecutable ?? string.Empty,
                        command.StartOnLoginSilently);
                    if (!startup.Success)
                    {
                        WriteDesktopShellDiagnostic("error", "desktop_shell.startup_registration_failed", correlationId,
                            new Dictionary<string, object?>
                            {
                                ["stage"] = startup.Data ?? "startup_registration_failed",
                                ["native_error_code"] = startup.NativeErrorCode
                            });
                        return startup;
                    }
                    WriteDesktopShellDiagnostic("info", "desktop_shell.startup_registration_applied", correlationId,
                        new Dictionary<string, object?>
                        {
                            ["stage"] = "startup_registration_applied",
                            ["start_on_login_silently"] = command.StartOnLoginSilently
                        });
                }

                failureStage = "tray_icon";
                var tray = ConfigureTrayIcon(
                    command.TrayIconVisible,
                    desktopExecutable ?? string.Empty,
                    command.DownloadMenuState,
                    command.UseCustomContextMenu);
                WriteDesktopShellDiagnostic(tray.Success ? "info" : "error",
                    tray.Success ? "desktop_shell.tray_icon_applied" : "desktop_shell.tray_icon_failed",
                    correlationId,
                    new Dictionary<string, object?>
                    {
                        ["stage"] = tray.Data ?? (tray.Success ? "tray_icon_applied" : "tray_icon_failed"),
                        ["visible"] = command.TrayIconVisible,
                        ["native_error_code"] = tray.NativeErrorCode
                    });
                return tray.Success
                    ? tray with { Data = "windows_shell_apply_succeeded" }
                    : tray;
            }
            catch (Exception error)
            {
                var result = WindowsPlatformAdapter.CreateDesktopShellApplyFailure(error, failureStage);
                WriteDesktopShellDiagnostic("error", "desktop_shell.native_exception", correlationId,
                    new Dictionary<string, object?>
                    {
                        ["stage"] = failureStage,
                        ["exception_type"] = error.GetType().FullName,
                        ["native_error_code"] = result.NativeErrorCode
                    });
                return result;
            }
        }

        private WindowsCommandResult ConfigureTrayIcon(
            bool visible,
            string desktopExecutable,
            TrayDownloadMenuState? downloadMenuState = null,
            bool useCustomContextMenu = false)
        {
            return _desktopTray.Configure(
                visible,
                desktopExecutable,
                new DesktopTrayActions(
                    Open: () => _events.TryWrite(new TrayActionRequestedEvent(Guid.NewGuid(), "open")),
                    PauseAllDownloads: () => _events.TryWrite(new TrayActionRequestedEvent(Guid.NewGuid(), "pause_all_downloads")),
                    ResumeAllDownloads: () => _events.TryWrite(new TrayActionRequestedEvent(Guid.NewGuid(), "resume_all_downloads")),
                    ToggleDownloadSpeedLimit: () => _events.TryWrite(new TrayActionRequestedEvent(Guid.NewGuid(), "toggle_download_speed_limit")),
                    OpenNewDownload: () => _events.TryWrite(new TrayActionRequestedEvent(Guid.NewGuid(), "open_new_download")),
                    Exit: () => _events.TryWrite(new TrayActionRequestedEvent(Guid.NewGuid(), "exit")),
                    ContextMenuRequested: () =>
                    {
                        var desktopProcessId = Volatile.Read(ref _desktopProcessId);
                        if (desktopProcessId != 0)
                        {
                            _ = NativeMethods.AllowProcessSetForeground(desktopProcessId);
                        }
                        var cursor = NativeMethods.GetCursorLocation();
                        var workLeft = cursor.Monitor?.WorkLeft ?? 0;
                        var workTop = cursor.Monitor?.WorkTop ?? 0;
                        var workRight = cursor.Monitor is { } m ? m.WorkLeft + (int)m.WorkWidth : 1920;
                        var workBottom = cursor.Monitor is { } m2 ? m2.WorkTop + (int)m2.WorkHeight : 1040;
                        _events.TryWrite(new TrayContextMenuRequestedEvent(
                            Guid.NewGuid(),
                            cursor.Position.X,
                            cursor.Position.Y,
                            workLeft,
                            workTop,
                            workRight,
                            workBottom,
                            cursor.Dpi));
                    }),
                downloadMenuState,
                useCustomContextMenu);
        }

        private WindowsCommandResult ApplyQuickLaunchConfiguration(ConfigureQuickLaunchCommand command, Guid correlationId)
        {
            CancelExplorerDirectoryCapture("configuration_changed");
            _autoQuickSwitchEnabled = command.Enabled && command.AutoQuickSwitchEnabled;
            var fileDialogSearchEnabled =
                command.Enabled && command.FileDialogSearchEnabled;
            _autoQuickSwitch.Configure(
                _autoQuickSwitchEnabled,
                _autoQuickSwitchEnabled || fileDialogSearchEnabled);
            if (_fileDialogSearchEnabled && !fileDialogSearchEnabled)
            {
                HideFileDialogSearchHost(forget: true);
            }
            _fileDialogSearchEnabled = fileDialogSearchEnabled;
            if (_fileDialogSearchEnabled || _autoQuickSwitchEnabled)
            {
                ProcessForeground(_foregroundContextProvider.Capture());
            }
            else
            {
                ThirdPartyFileManagerAdapter.ObserveForeground(EmptyClipboardCaptureSource);
                CancelFileDialogRecognition();
            }
            if (!command.Enabled)
            {
                _quickLaunchHotKeyRegistration.Stop();
                _quickLaunchTriggerEnabled = false;
                _quickLaunchRecording = false;
                ResetQuickLaunchGesture();
                SyncOptionalWindowEventHooks();
                return new WindowsCommandResult(true);
            }
            if (!QuickLaunchTriggerBinding.TryCreate(command, out var binding, out var error))
            {
                SyncOptionalWindowEventHooks();
                return new WindowsCommandResult(false, error);
            }

            var previous = _quickLaunchTrigger;
            var previousEnabled = _quickLaunchTriggerEnabled;
            WindowsCommandResult registration;
            if (binding.Kind == QuickLaunchTriggerKind.DoubleControl)
            {
                ResetQuickLaunchGesture();
                if (_quickLaunchKeyboardMonitor?.TryInstall(correlationId) != true)
                {
                    SyncOptionalWindowEventHooks();
                    return new WindowsCommandResult(
                        false,
                        "The global keyboard monitor required by double Ctrl is unavailable.",
                        NativeErrorCode: _quickLaunchKeyboardMonitor?.LastNativeErrorCode ?? 0);
                }
                if (previous.Kind == QuickLaunchTriggerKind.HotKey)
                {
                    _quickLaunchHotKeyRegistration.Stop();
                }
                _quickLaunchTrigger = binding;
                _quickLaunchTriggerEnabled = true;
                _quickLaunchRecording = false;
                ResetQuickLaunchGesture();
                MaybeEnsureElevatedDemand(_foregroundContextProvider.Capture());
                registration = new WindowsCommandResult(true);
            }
            else
            {
                _quickLaunchTriggerEnabled = false;
                ResetQuickLaunchGesture();
                registration = _quickLaunchHotKeyRegistration.Apply(binding.HotKey!);
                if (registration.Success)
                {
                    _quickLaunchTrigger = binding;
                    _quickLaunchTriggerEnabled = true;
                    _quickLaunchRecording = false;
                }
                else
                {
                    _quickLaunchTrigger = previous;
                    _quickLaunchTriggerEnabled = previousEnabled;
                }
            }
            ResetQuickLaunchGesture();
            SyncOptionalWindowEventHooks();
            return registration;
        }

        private WindowsCommandResult SetQuickLaunchRecording(bool recording)
        {
            if (_quickLaunchRecording == recording)
            {
                return new WindowsCommandResult(true);
            }

            if (recording)
            {
                var suspended = _quickLaunchTrigger.Kind == QuickLaunchTriggerKind.HotKey
                    ? _quickLaunchHotKeyRegistration.BeginRecording()
                    : new WindowsCommandResult(true);
                if (!suspended.Success)
                {
                    return suspended;
                }
                _quickLaunchRecording = true;
                _quickLaunchTriggerEnabled = false;
                ResetQuickLaunchGesture();
                return new WindowsCommandResult(true);
            }

            var restored = _quickLaunchTrigger.Kind == QuickLaunchTriggerKind.HotKey
                ? _quickLaunchHotKeyRegistration.CancelRecording()
                : _quickLaunchKeyboardMonitor?.IsInstalled == true
                    ? new WindowsCommandResult(true)
                    : new WindowsCommandResult(false, "The global keyboard monitor is unavailable.");
            if (restored.Success)
            {
                _quickLaunchRecording = false;
                _quickLaunchTriggerEnabled = true;
                ResetQuickLaunchGesture();
            }
            return restored;
        }

        private ClipboardWriteResult WriteClipboard(ClipboardPastePayload payload)
        {
            Interlocked.Exchange(ref _delayedClipboardRender, null)?.Dispose();
            var attempts = new List<ClipboardWriteAttempt>();
            for (var attempt = 0; attempt < 5; attempt++)
            {
                var sequenceBefore = _clipboardCapture.Sequence();
                try
                {
                    bool written;
                    string? writeError;
                    int writeHresult;
                    switch (payload)
                    {
                        case TextClipboardPastePayload text:
                            written = NativeClipboardFormats.TryWriteUnicodeText(
                                Handle, text.Text, out writeError, out writeHresult);
                            break;
                        case FilesClipboardPastePayload files:
                            if (!files.Paths.Any(static path =>
                                    !string.IsNullOrWhiteSpace(path) && (File.Exists(path) || Directory.Exists(path))))
                            {
                                return new ClipboardWriteResult(false, "No pasted file paths still exist.", attempts);
                            }
                            written = NativeClipboardFormats.TryWriteFileDrop(
                                Handle, files.Paths, out writeError, out writeHresult);
                            break;
                        case ImageClipboardPastePayload imagePayload:
                            if (string.IsNullOrWhiteSpace(imagePayload.ImagePath) || !File.Exists(imagePayload.ImagePath))
                            {
                                return new ClipboardWriteResult(false, "原图片文件已不存在或已被移动。", attempts);
                            }
                            written = NativeClipboardFormats.TryWriteImageFile(
                                Handle,
                                imagePayload.ImagePath,
                                imagePayload.IncludeFileDropFallback,
                                out writeError,
                                out writeHresult);
                            break;
                        case NativeFormatsClipboardPastePayload native:
                            written = NativeClipboardFormats.TryWrite(
                                Handle, native.Formats, native.ImagePathFallback,
                                out writeError, out writeHresult);
                            break;
                        default:
                            return new ClipboardWriteResult(false, "Unsupported clipboard paste payload.", attempts);
                    }

                    RecordSuppressedClipboardSequence(sequenceBefore, _clipboardCapture.Sequence());
                    if (written)
                    {
                        attempts.Add(new ClipboardWriteAttempt(attempt + 1, true, 0, null));
                        return new ClipboardWriteResult(true, null, attempts);
                    }

                    attempts.Add(new ClipboardWriteAttempt(
                        attempt + 1,
                        false,
                        writeHresult,
                        writeError));
                    // Retry only when the failure came from a native clipboard contention error.
                    if (writeHresult == 0 || attempt == 4)
                    {
                        return new ClipboardWriteResult(
                            false,
                            writeError ?? "Could not write the Windows clipboard.",
                            attempts);
                    }
                    Thread.Sleep(20);
                }
                catch (ExternalException exception)
                {
                    RecordSuppressedClipboardSequence(sequenceBefore, _clipboardCapture.Sequence());
                    attempts.Add(new ClipboardWriteAttempt(
                        attempt + 1,
                        false,
                        exception.ErrorCode,
                        exception.Message));
                    if (attempt == 4)
                    {
                        return new ClipboardWriteResult(
                            false,
                            $"Could not open the Windows clipboard: {exception.Message}",
                            attempts);
                    }
                    Thread.Sleep(20);
                }
                catch (Exception exception)
                {
                    RecordSuppressedClipboardSequence(sequenceBefore, _clipboardCapture.Sequence());
                    attempts.Add(new ClipboardWriteAttempt(
                        attempt + 1,
                        false,
                        exception.HResult,
                        exception.Message));
                    return new ClipboardWriteResult(false, exception.Message, attempts);
                }
            }
            return new ClipboardWriteResult(false, "Could not open the Windows clipboard.", attempts);
        }

        bool IWindowsPasteOperations.IsWindow(long windowHandle) =>
            NativeMethods.IsWindow(new IntPtr(windowHandle));

        uint IWindowsPasteOperations.GetClipboardSequenceNumber() =>
            NativeMethods.GetClipboardSequenceNumber();

        ClipboardWriteResult IWindowsPasteOperations.WriteClipboard(ClipboardPastePayload payload)
        {
            ClipboardWriteResult? result = null;
            var ran = RunPasteClipboardStep(() => result = WriteClipboard(payload));
            return ran && result is not null
                ? result
                : new ClipboardWriteResult(false, "Windows adapter is stopping.", []);
        }

        ImageTargetProbeContext IWindowsPasteOperations.ProbeImagePasteTarget(
            long targetWindowHandle,
            long targetFocusWindowHandle,
            string targetProcessName) =>
            ClipboardImagePathFallback.ProbeTargetFocus(
                targetWindowHandle,
                targetFocusWindowHandle,
                targetProcessName,
                allowUiaProbe: _imagePasteFallbackMode != ClipboardImagePasteFallbackMode.Off);

        ClipboardWriteResult IWindowsPasteOperations.WriteClipboardDelayedProbe(
            ClipboardPastePayload payload,
            out IDisposable? probeHandle)
        {
            ClipboardWriteResult? result = null;
            IDisposable? written = null;
            var ran = RunPasteClipboardStep(() =>
            {
                result = WriteClipboardDelayedProbe(payload, out written);
                _delayedImageProbeActive = written is not null;
            });
            probeHandle = written;
            return ran && result is not null
                ? result
                : new ClipboardWriteResult(false, "Windows adapter is stopping.", []);
        }

        private ClipboardWriteResult WriteClipboardDelayedProbe(
            ClipboardPastePayload payload,
            out IDisposable? probeHandle)
        {
            probeHandle = null;
            Interlocked.Exchange(ref _delayedClipboardRender, null)?.Dispose();
            var attempts = new List<ClipboardWriteAttempt>();
            for (var attempt = 0; attempt < 5; attempt++)
            {
                var sequenceBefore = _clipboardCapture.Sequence();
                try
                {
                    bool written;
                    DelayedImageClipboardSession? session;
                    string? writeError;
                    int writeHresult;
                    switch (payload)
                    {
                        case ImageClipboardPastePayload imagePayload:
                            written = NativeClipboardFormats.TryWriteImageFileDelayed(
                                Handle,
                                imagePayload.ImagePath,
                                imagePayload.IncludeFileDropFallback,
                                out session,
                                out writeError,
                                out writeHresult);
                            break;
                        case NativeFormatsClipboardPastePayload nativePayload:
                            written = NativeClipboardFormats.TryWriteNativeFormatsDelayed(
                                Handle,
                                nativePayload.Formats,
                                nativePayload.ImagePathFallback,
                                out session,
                                out writeError,
                                out writeHresult);
                            break;
                        default:
                            return WriteClipboard(payload);
                    }
                    RecordSuppressedClipboardSequence(sequenceBefore, _clipboardCapture.Sequence());
                    if (written && session is not null)
                    {
                        _delayedClipboardRender = session;
                        probeHandle = session;
                        attempts.Add(new ClipboardWriteAttempt(attempt + 1, true, 0, null));
                        return new ClipboardWriteResult(true, null, attempts);
                    }
                    attempts.Add(new ClipboardWriteAttempt(attempt + 1, false, writeHresult, writeError));
                    if (writeHresult == 0 || attempt == 4)
                    {
                        return new ClipboardWriteResult(
                            false,
                            writeError ?? "Could not register delayed clipboard formats.",
                            attempts);
                    }
                    Thread.Sleep(20);
                }
                catch (Exception exception)
                {
                    RecordSuppressedClipboardSequence(sequenceBefore, _clipboardCapture.Sequence());
                    attempts.Add(new ClipboardWriteAttempt(attempt + 1, false, exception.HResult, exception.Message));
                    return new ClipboardWriteResult(false, exception.Message, attempts);
                }
            }
            return new ClipboardWriteResult(false, "Could not open the Windows clipboard.", attempts);
        }

        bool IWindowsPasteOperations.WaitForDelayedImageConsumption(
            IDisposable probeHandle,
            int timeoutMs)
        {
            if (probeHandle is not DelayedImageClipboardSession session)
            {
                return false;
            }
            if (session.WaitForImageConsumption(timeoutMs))
            {
                return true;
            }
            // Formats render on the window thread. Deciding and retiring there keeps a late request
            // from still receiving the image after the caller has moved on to pasting the path.
            var consumed = false;
            _ = RunPasteClipboardStep(() =>
            {
                consumed = session.WasImageConsumed;
                if (!consumed)
                {
                    RetireDelayedImageProbe(session);
                }
            });
            return consumed;
        }

        void IWindowsPasteOperations.ClearDelayedImageProbe(IDisposable probeHandle)
        {
            if (probeHandle is DelayedImageClipboardSession session)
            {
                _ = RunPasteClipboardStep(() => RetireDelayedImageProbe(session));
            }
            else
            {
                probeHandle.Dispose();
            }
        }

        private void RetireDelayedImageProbe(DelayedImageClipboardSession session)
        {
            if (ReferenceEquals(_delayedClipboardRender, session))
            {
                _delayedClipboardRender = null;
            }
            session.Dispose();
        }

        bool IWindowsPasteOperations.TryActivateWindow(
            long targetWindowHandle,
            long focusWindowHandle) =>
            NativeMethods.ActivateWindow(
                new IntPtr(targetWindowHandle),
                new IntPtr(focusWindowHandle));

        bool IWindowsPasteOperations.IsForegroundWindowForTarget(long targetWindowHandle) =>
            NativeMethods.IsForegroundWindowForTarget(new IntPtr(targetWindowHandle));

        PasteWindowSnapshot IWindowsPasteOperations.CaptureWindowState(long targetWindowHandle) =>
            NativeMethods.CaptureWindowState(new IntPtr(targetWindowHandle));

        ModifierReleaseResult IWindowsPasteOperations.PrepareActivationModifiers() =>
            NativeMethods.ReleaseActivationModifiers();

        ModifierReleaseResult IWindowsPasteOperations.ReleaseActivationModifiers() =>
            NativeMethods.ReleaseActivationModifiers();

        PasteShortcutResult IWindowsPasteOperations.SendPasteShortcut() =>
            NativeMethods.SendPasteShortcut();

        PasteShortcutResult IWindowsPasteOperations.SendPasteShortcut(ClipboardPasteKey pasteKey) =>
            NativeMethods.SendPasteShortcut(pasteKey);

        PostPasteResult IWindowsPasteOperations.PostPaste(long targetWindowHandle) =>
            NativeMethods.PostPaste(new IntPtr(targetWindowHandle));

        void IWindowsPasteOperations.Delay(int milliseconds) => Thread.Sleep(milliseconds);

        private void Stop()
        {
            Interlocked.Exchange(ref _delayedClipboardRender, null)?.Dispose();
            StopClipboardCapture();
            StopFileDropReads();
            CancelExplorerDirectoryCapture("stopped", stop: true);
            ConfigureTrayIcon(false, string.Empty);
            _desktopEnvironment?.Dispose();
            _desktopShortcuts?.Dispose();
            _systemMotionStopped = true;
            _optionalHooksStopped = true;
            _pointerMonitorStopped = true;
            _pointerMonitorTimerActive = false;
            _pendingMotion.Stop();
            _pendingTheme.Stop();
            _pendingMaterial.Stop();
            _ = NativeMethods.KillTimer(Handle, (UIntPtr)SystemMotionRetryTimerId);
            SystemEvents.DisplaySettingsChanged -= OnSystemDisplaySettingsChanged;
            SystemEvents.UserPreferenceChanged -= OnSystemUserPreferenceChanged;
            SystemEvents.PowerModeChanged -= OnSystemPowerModeChanged;
            SystemEvents.SessionSwitch -= OnSystemSessionSwitch;
            _ = _killTimerForTest is not null
                ? _killTimerForTest(PointerMonitorTimerId)
                : NativeMethods.KillTimer(Handle, (UIntPtr)PointerMonitorTimerId);
            _ = NativeMethods.KillTimer(
                Handle,
                (UIntPtr)FileDialogRecognitionTimerId);
            _ = NativeMethods.KillTimer(
                Handle,
                (UIntPtr)DirectorySourceRecognitionTimerId);
            _ = NativeMethods.KillTimer(Handle, (UIntPtr)CenteredResizeRecoveryTimerId);
            _ = NativeMethods.KillTimer(Handle, (UIntPtr)DirectoryOpusSourceRefreshTimerId);
            if (_middleMouseTimerActive)
            {
                _ = NativeMethods.KillTimer(Handle, (UIntPtr)MiddleMouseTimerId);
                _middleMouseTimerActive = false;
            }
            _ = NativeMethods.RemoveClipboardFormatListener(Handle);
            _hotKeyRegistration.Stop();
            _quickLaunchHotKeyRegistration.Stop();
            _queueCollectHotKeyRegistration?.Stop();
            _queuePasteNextHotKeyRegistration?.Stop();
            _queuePastePreviousHotKeyRegistration?.Stop();
            _quickPasteHotKeyRegistration?.Stop();
            _quickPasteSession.Cancel();
            _quickPasteWheel?.Dispose();
            foreach (var numReg in _numberKeyHotKeyRegistrations)
            {
                numReg?.Stop();
            }
            _quickLaunchTriggerEnabled = false;
            _quickLaunchKeyboardMonitor?.Dispose();
            _quickLaunchKeyboardMonitor = null;
            ResetQuickLaunchGesture();
            if (_foregroundHook != IntPtr.Zero)
            {
                _ = NativeMethods.UnhookWinEvent(_foregroundHook);
                _foregroundHook = IntPtr.Zero;
            }
            if (_desktopWindowDestroyHook != IntPtr.Zero)
            {
                _ = NativeMethods.UnhookWinEvent(_desktopWindowDestroyHook);
                _desktopWindowDestroyHook = IntPtr.Zero;
            }
            CancelFileDialogRecognition();
            foreach (var hook in new[]
                     {
                         _fileDialogCreateHook,
                         _fileDialogDestroyHook,
                         _fileDialogShowHook,
                         _fileDialogHideHook,
                         _fileDialogLocationHook,
                         _fileDialogNameHook,
                        _directoryOpusFocusHook,
                        _directoryOpusSelectionHook,
                        _taskbarOverlayMoveSizeEndHook
                     })
            {
                UninstallOptionalWindowEventHook(hook);
            }
            _fileDialogCreateHook = IntPtr.Zero;
            _fileDialogDestroyHook = IntPtr.Zero;
            _fileDialogShowHook = IntPtr.Zero;
            _fileDialogHideHook = IntPtr.Zero;
            _fileDialogLocationHook = IntPtr.Zero;
            _fileDialogNameHook = IntPtr.Zero;
            _directoryOpusFocusHook = IntPtr.Zero;
            _directoryOpusSelectionHook = IntPtr.Zero;
            _taskbarOverlayMoveSizeEndHook = IntPtr.Zero;
            lock (_pasteStepGate)
            {
                _pasteStepsStopped = true;
            }
            Interlocked.Exchange(ref _pasteClipboardStep, null)?.Completion.TrySetResult(false);
            while (_pasteRequests.TryDequeue(out var request))
            {
                request.Completion.TrySetResult(new WindowsCommandResult(false, "Windows adapter is stopping."));
            }
            while (_configurationRequests.TryDequeue(out var request))
            {
                request.Completion.TrySetResult(new WindowsCommandResult(
                    false, "Windows adapter is stopping."));
            }
            while (_hotKeyRecordingRequests.TryDequeue(out var request))
            {
                request.Completion.TrySetResult(new WindowsCommandResult(
                    false, "Windows adapter is stopping."));
            }
            while (_quickLaunchConfigurationRequests.TryDequeue(out var request))
            {
                request.Completion.TrySetResult(new WindowsCommandResult(
                    false, "Windows adapter is stopping."));
            }
            while (_quickLaunchHotKeyRecordingRequests.TryDequeue(out var request))
            {
                request.Completion.TrySetResult(new WindowsCommandResult(
                    false, "Windows adapter is stopping."));
            }
            while (_desktopShellConfigurationRequests.TryDequeue(out var request))
            {
                request.Completion.TrySetResult(new WindowsCommandResult(
                    false, "Windows adapter is stopping."));
            }
            DestroyHandle();
            Application.ExitThread();
        }

        private sealed class NativeClipboardHotKeyRegistrar(Func<IntPtr> windowHandle, int hotKeyId, bool allowRepeat = false)
            : IClipboardHotKeyRegistrar
        {
            public int LastError => Marshal.GetLastWin32Error();

            public bool Register(uint modifiers, uint virtualKey) =>
                NativeMethods.RegisterHotKey(
                    windowHandle(), hotKeyId, allowRepeat ? modifiers : (modifiers | ModNoRepeat), virtualKey);

            public bool Unregister() =>
                NativeMethods.UnregisterHotKey(windowHandle(), hotKeyId);
        }
    }

    private sealed record PasteRequest(
        ClipboardPastePayload Command,
        Guid CorrelationId,
        CancellationToken CancellationToken,
        TaskCompletionSource<WindowsCommandResult> Completion);

    private sealed record ClipboardConfigurationRequest(
        ConfigureClipboardCommand Command,
        Guid CorrelationId,
        CancellationToken CancellationToken,
        TaskCompletionSource<WindowsCommandResult> Completion);

    private sealed record ClipboardHotKeyRecordingRequest(
        SetClipboardHotKeyRecordingCommand Command,
        CancellationToken CancellationToken,
        TaskCompletionSource<WindowsCommandResult> Completion);

    private sealed record QuickLaunchConfigurationRequest(
        ConfigureQuickLaunchCommand Command,
        Guid CorrelationId,
        CancellationToken CancellationToken,
        TaskCompletionSource<WindowsCommandResult> Completion);

    private sealed record QuickLaunchHotKeyRecordingRequest(
        SetQuickLaunchHotKeyRecordingCommand Command,
        CancellationToken CancellationToken,
        TaskCompletionSource<WindowsCommandResult> Completion);

    private sealed record DesktopShellConfigurationRequest(
        ConfigureDesktopShellCommand Command,
        Guid CorrelationId,
        CancellationToken CancellationToken,
        TaskCompletionSource<WindowsCommandResult> Completion);

}
internal readonly record struct ClipboardCaptureLimits(
    ulong MaxTextBytes,
    ulong MaxImageBytes,
    ulong MaxImagePixels)
{
    public const ulong MinTextBytes = 64 * 1024;
    public const ulong MaxAllowedTextBytes = 64 * 1024 * 1024;
    public const ulong MinImageBytes = 1024 * 1024;
    public const ulong MaxAllowedImageBytes = 256 * 1024 * 1024;
    public const ulong MinImagePixels = 1_000_000;
    public const ulong MaxAllowedImagePixels = 500_000_000;

    public static ClipboardCaptureLimits Default => new(
        8 * 1024 * 1024,
        64 * 1024 * 1024,
        100_000_000);

    public static ClipboardCaptureLimits From(ConfigureClipboardCommand command) => new(
        Clamp(command.MaxTextBytes, MinTextBytes, MaxAllowedTextBytes),
        Clamp(command.MaxImageBytes, MinImageBytes, MaxAllowedImageBytes),
        Clamp(command.MaxImagePixels, MinImagePixels, MaxAllowedImagePixels));

    public bool AllowsText(ulong utf8Bytes) => utf8Bytes <= MaxTextBytes;

    public string? ImageRejectionReason(uint width, uint height, ulong outputBytes)
    {
        var pixels = (ulong)width * height;
        if (pixels > MaxImagePixels)
        {
            return "max_image_pixels";
        }
        return outputBytes > MaxImageBytes ? "max_image_bytes" : null;
    }

    private static ulong Clamp(ulong value, ulong minimum, ulong maximum) =>
        Math.Clamp(value, minimum, maximum);
}
