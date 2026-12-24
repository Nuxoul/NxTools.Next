using NxTools.PlatformHost.Windows;

namespace NxTools.PlatformHost.Protocol;

internal static class PlatformEventEnvelopeFactory
{
    public static ProtocolEnvelope Create(WindowsPlatformEvent platformEvent) =>
        platformEvent switch
        {
            DesktopEnvironmentChangedEvent environment => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "desktop_environment_changed",
                Data = new { environment.CorrelationId }
            }, environment.CorrelationId),
            DesktopShortcutsChangedEvent shortcuts => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "desktop_shortcuts_changed",
                Data = new { shortcuts.CorrelationId }
            }, shortcuts.CorrelationId),
            ProcessWindowPickChangedEvent pick => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "process_window_pick_changed",
                Data = pick
            }, pick.SessionId),
            SystemMotionPreferenceChangedEvent motion => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "system_motion_preference_changed",
                Data = new { motion.CorrelationId, motion.ReducedMotion, motion.NativeErrorCode }
            }, motion.CorrelationId),
            SystemThemePreferenceChangedEvent theme => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "system_theme_preference_changed",
                Data = new { theme.CorrelationId, theme.Dark, theme.NativeErrorCode }
            }, theme.CorrelationId),
            SystemMaterialCapabilitiesChangedEvent material => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "system_material_capabilities_changed",
                Data = material
            }, material.CorrelationId),
            QuickLaunchKeyboardHealthChangedEvent health => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "quick_launch_keyboard_health_changed",
                Data = new
                {
                    health.CorrelationId,
                    State = health.State switch
                    {
                        QuickLaunchKeyboardHealthState.InstallFailed => "install_failed",
                        QuickLaunchKeyboardHealthState.ThreadExited => "thread_exited",
                        QuickLaunchKeyboardHealthState.Reinstalled => "reinstalled",
                        _ => throw new ArgumentOutOfRangeException(nameof(health.State))
                    },
                    health.NativeErrorCode
                }
            }, health.CorrelationId),
            TrayActionRequestedEvent tray => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "tray_action_requested",
                Data = new { tray.CorrelationId, tray.Action }
            }, tray.CorrelationId),
            TrayContextMenuRequestedEvent trayMenu => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "tray_context_menu_requested",
                Data = new
                {
                    trayMenu.CorrelationId,
                    trayMenu.CursorX,
                    trayMenu.CursorY,
                    trayMenu.WorkAreaLeft,
                    trayMenu.WorkAreaTop,
                    trayMenu.WorkAreaRight,
                    trayMenu.WorkAreaBottom,
                    trayMenu.Dpi
                }
            }, trayMenu.CorrelationId),
            ForegroundChangedEvent foreground => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "foreground_changed",
                Data = foreground.Context
            }),
            FullscreenStateChangedEvent fullscreen => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "fullscreen_state_changed",
                Data = new
                {
                    fullscreen.IsFullscreen,
                    fullscreen.Reason,
                    fullscreen.ProcessId
                }
            }),
            GlobalPointerPressedEvent pointer => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "global_pointer_pressed",
                Data = new
                {
                    pointer.WindowHandle,
                    pointer.RootWindowHandle,
                    pointer.ProcessId,
                    pointer.SampledAtUnixMs,
                    pointer.EventSequence
                }
            }),
            ClipboardCapturedEvent clipboard => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "clipboard_captured",
                Data = new
                {
                    clipboard.Text,
                    clipboard.Image,
                    clipboard.Paths,
                    NativeFormats = clipboard.NativeFormats ?? [],
                    clipboard.SourceIconStagingPath,
                    clipboard.Source,
                    clipboard.CapturedAtUnixMs
                }
            }),
            ClipboardPanelRequestedEvent panel => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "clipboard_panel_requested",
                Data = new
                {
                    panel.Target,
                    panel.CursorX,
                    panel.CursorY,
                    panel.CursorDisplayIndex,
                    panel.CursorMonitorDpi,
                    panel.CursorMonitor,
                    panel.RequestedAtUnixMs,
                    panel.EventSequence
                }
            }, panel.CorrelationId),
            ClipboardQueueHotKeyRequestedEvent queueHotKey => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "clipboard_queue_hot_key_requested",
                Data = new
                {
                    queueHotKey.Action,
                    queueHotKey.Target,
                    queueHotKey.CursorMonitor,
                    queueHotKey.RequestedAtUnixMs,
                    queueHotKey.CorrelationId
                }
            }, queueHotKey.CorrelationId),
            ClipboardQuickPastePlatformEvent quickPaste => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "clipboard_quick_paste_event",
                Data = new
                {
                    quickPaste.Action,
                    quickPaste.Target,
                    quickPaste.CursorX,
                    quickPaste.CursorY,
                    quickPaste.CursorMonitorDpi,
                    quickPaste.CursorMonitor,
                    quickPaste.RequestedAtUnixMs,
                    quickPaste.CorrelationId
                }
            }, quickPaste.CorrelationId),
            ClipboardNumberKeyRequestedEvent numberKey => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "clipboard_number_key_requested",
                Data = new
                {
                    numberKey.Index,
                    numberKey.Target,
                    numberKey.RequestedAtUnixMs,
                    numberKey.CorrelationId
                }
            }, numberKey.CorrelationId),
            QuickLaunchPanelRequestedEvent panel => ProtocolEnvelope.Create("platform_event", new
            {
                Event = "quick_launch_panel_requested",
                Data = new
                {
                    panel.Target,
                    panel.CursorX,
                    panel.CursorY,
                    panel.CursorDisplayIndex,
                    panel.CursorMonitorDpi,
                    panel.CursorMonitor,
                    panel.RequestedAtUnixMs,
                    panel.DirectoryNavigationContext,
                    panel.CorrelationId
                }
            }, panel.CorrelationId),
            QuickLaunchDirectoryContextResolvedEvent resolved =>
                ProtocolEnvelope.Create("platform_event", new
                {
                    Event = "quick_launch_directory_context_resolved",
                    Data = new
                    {
                        resolved.TargetWindowHandle,
                        resolved.RequestedAtUnixMs,
                        resolved.DirectoryNavigationContext
                    }
                }),
            QuickLaunchAutoSwitchRequestedEvent autoSwitch =>
                ProtocolEnvelope.Create("platform_event", new
                {
                    Event = "quick_launch_auto_switch_requested",
                    Data = new
                    {
                        autoSwitch.Target,
                        autoSwitch.SourceDirectory,
                        autoSwitch.RequestedAtUnixMs
                    }
                }),
            QuickLaunchFileDialogSearchHostChangedEvent searchHost =>
                ProtocolEnvelope.Create("platform_event", new
                {
                    Event = "quick_launch_file_dialog_search_host_changed",
                    Data = new
                    {
                        searchHost.WindowHandle,
                        searchHost.CurrentDirectory,
                        searchHost.Left,
                        searchHost.Top,
                        searchHost.Width,
                        searchHost.Height,
                        searchHost.MonitorDpi,
                        searchHost.Visible,
                        searchHost.ChangedAtUnixMs,
                        searchHost.QuickSwitchSource
                    }
                }),
            TaskbarOverlayEditGestureFinishedEvent gesture =>
                ProtocolEnvelope.Create("platform_event", new
                {
                    Event = "taskbar_overlay_edit_gesture_finished",
                    Data = new
                    {
                        gesture.WindowHandle
                    }
                }),
            ElevatedDirectoryHelperRequestedEvent helper => ProtocolEnvelope.Create(
                "platform_event",
                new
                {
                    Event = "elevated_directory_helper_requested",
                    Data = new
                    {
                        helper.PipeName,
                        helper.AuthenticationToken
                    }
                }),
            _ => throw new ArgumentOutOfRangeException(nameof(platformEvent))
        };
}
