using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using NxTools.PlatformHost.Diagnostics;

namespace NxTools.PlatformHost.Windows.MouseGestures;

internal static class MouseGestureActionExecutor
{
    private const uint InputKeyboard = 1;
    private const uint KeyEventFExtendedKey = 0x0001;
    private const uint KeyEventFKeyUp = 0x0002;
    private const uint WmClose = 0x0010;
    private const int SwMinimize = 6;

    public static WindowsCommandResult Execute(
        MouseGestureExecuteRequest request,
        Guid correlationId,
        IPlatformLog log)
    {
        var started = Stopwatch.GetTimestamp();
        WindowsCommandResult result = request.NativeActionKind switch
        {
            "shortcut" => ExecuteShortcut(request),
            "window_operation" => ExecuteWindowOperation(request),
            _ => new WindowsCommandResult(false, $"Unsupported action kind '{request.NativeActionKind}'.")
        };

        log.Write(
            result.Success ? "info" : "warning",
            "mouse_gestures.action.completed",
            correlationId,
            new Dictionary<string, object?>
            {
                ["session_id"] = request.SessionId,
                ["kind"] = request.NativeActionKind,
                ["success"] = result.Success,
                ["native_error_code"] = result.NativeErrorCode ?? 0,
                ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds
            });
        return result;
    }

    internal static bool TryMapVirtualKey(string key, out ushort virtualKey, out bool extended)
    {
        extended = false;
        virtualKey = 0;
        if (string.IsNullOrWhiteSpace(key)) return false;
        var trimmed = key.Trim();
        if (trimmed.Length == 1)
        {
            var ch = char.ToUpperInvariant(trimmed[0]);
            if (ch is >= 'A' and <= 'Z' or >= '0' and <= '9')
            {
                virtualKey = ch;
                return true;
            }
        }
        if ((trimmed[0] is 'F' or 'f') && int.TryParse(trimmed[1..], out var fn) && fn is >= 1 and <= 24)
        {
            virtualKey = (ushort)(0x70 + (fn - 1));
            return true;
        }
        switch (trimmed.ToLowerInvariant())
        {
            case "left": virtualKey = 0x25; extended = true; return true;
            case "up": virtualKey = 0x26; extended = true; return true;
            case "right": virtualKey = 0x27; extended = true; return true;
            case "down": virtualKey = 0x28; extended = true; return true;
            case "home": virtualKey = 0x24; extended = true; return true;
            case "end": virtualKey = 0x23; extended = true; return true;
            case "pageup": virtualKey = 0x21; extended = true; return true;
            case "pagedown": virtualKey = 0x22; extended = true; return true;
            case "insert": virtualKey = 0x2D; extended = true; return true;
            case "delete": virtualKey = 0x2E; extended = true; return true;
            case "tab": virtualKey = 0x09; return true;
            case "enter": virtualKey = 0x0D; return true;
            case "escape": virtualKey = 0x1B; return true;
            case "backspace": virtualKey = 0x08; return true;
            case "space": virtualKey = 0x20; return true;
            case "printscreen": virtualKey = 0x2C; extended = true; return true;
            case "pause": virtualKey = 0x13; return true;
            case "-":
            case "minus": virtualKey = 0xBD; return true;
            case "=":
            case "equal":
            case "+": virtualKey = 0xBB; return true;
            case "[":
            case "bracketleft": virtualKey = 0xDB; return true;
            case "]":
            case "bracketright": virtualKey = 0xDD; return true;
            case "\\":
            case "backslash": virtualKey = 0xDC; return true;
            case ";":
            case "semicolon": virtualKey = 0xBA; return true;
            case "'":
            case "quote": virtualKey = 0xDE; return true;
            case ",":
            case "comma": virtualKey = 0xBC; return true;
            case ".":
            case "period": virtualKey = 0xBE; return true;
            case "/":
            case "slash": virtualKey = 0xBF; return true;
            case "`":
            case "backquote": virtualKey = 0xC0; return true;
            case "browserback": virtualKey = 0xA6; extended = true; return true;
            case "browserforward":
            case "forward": virtualKey = 0xA7; extended = true; return true;
            case "browserrefresh": virtualKey = 0xA8; extended = true; return true;
            case "volumemute": virtualKey = 0xAD; extended = true; return true;
            case "volumedown": virtualKey = 0xAE; extended = true; return true;
            case "volumeup": virtualKey = 0xAF; extended = true; return true;
            case "medianexttrack": virtualKey = 0xB0; extended = true; return true;
            case "mediaprevtrack": virtualKey = 0xB1; extended = true; return true;
            case "mediaplaypause": virtualKey = 0xB3; extended = true; return true;
            default: return false;
        }
    }

    internal static ushort MapModifierVirtualKey(string modifier) =>
        modifier switch
        {
            "Ctrl" => 0x11,  // VK_CONTROL
            "Alt" => 0x12,   // VK_MENU
            "Shift" => 0x10, // VK_SHIFT
            "Win" => 0x5B,   // VK_LWIN
            _ => 0
        };

    private static WindowsCommandResult ExecuteShortcut(MouseGestureExecuteRequest request)
    {
        if (request.Key is null || !TryMapVirtualKey(request.Key, out var vk, out var extended))
        {
            return new WindowsCommandResult(false, $"Unsupported shortcut key '{request.Key}'.");
        }

        if (request.ActivateStartWindow && request.TargetWindowHandle != 0)
        {
            var target = new IntPtr(request.TargetWindowHandle);
            if (IsWindow(target) && IsWindowVisible(target) && !IsProtectedShellWindow(target))
            {
                if (GetForegroundWindow() != target)
                {
                    var focus = request.TargetFocusWindowHandle != 0
                        ? new IntPtr(request.TargetFocusWindowHandle)
                        : target;
                    _ = WindowsPlatformAdapter.TryActivateTargetWindow(target, focus);
                }
            }
        }

        var modifierVks = new List<ushort>(request.Modifiers.Count);
        foreach (var mod in request.Modifiers)
        {
            var modVk = MapModifierVirtualKey(mod);
            if (modVk == 0)
            {
                return new WindowsCommandResult(false, $"Unsupported shortcut modifier '{mod}'.");
            }
            modifierVks.Add(modVk);
        }

        var inputs = new List<NativeInput>(modifierVks.Count * 2 + 2);
        foreach (var modVk in modifierVks)
        {
            inputs.Add(KeyInput(modVk, keyUp: false, extended: modVk == 0x5B));
        }
        inputs.Add(KeyInput(vk, keyUp: false, extended));
        inputs.Add(KeyInput(vk, keyUp: true, extended));
        for (var i = modifierVks.Count - 1; i >= 0; i--)
        {
            var modVk = modifierVks[i];
            inputs.Add(KeyInput(modVk, keyUp: true, extended: modVk == 0x5B));
        }

        var sent = SendInput((uint)inputs.Count, inputs.ToArray(), Marshal.SizeOf<NativeInput>());
        if (sent != inputs.Count)
        {
            var err = Marshal.GetLastPInvokeError();
            return new WindowsCommandResult(false, $"SendInput sent {sent}/{inputs.Count} events.", NativeErrorCode: err);
        }
        return new WindowsCommandResult(true);
    }

    private static WindowsCommandResult ExecuteWindowOperation(MouseGestureExecuteRequest request)
    {
        var target = new IntPtr(request.TargetWindowHandle);
        if (target == IntPtr.Zero || !IsWindow(target) || !IsWindowVisible(target))
        {
            return new WindowsCommandResult(false, "Target window is no longer available.");
        }
        if (IsProtectedShellWindow(target))
        {
            return new WindowsCommandResult(false, "Cannot apply window operation to desktop or taskbar shell.");
        }

        return request.WindowOperation switch
        {
            MouseGestureWindowOperationKind.ToggleMaximize =>
                WindowsPlatformAdapter.ToggleTargetWindowMaximized(target),
            MouseGestureWindowOperationKind.Minimize =>
                MinimizeExternalWindow(target),
            MouseGestureWindowOperationKind.Close =>
                PostMessageW(target, WmClose, IntPtr.Zero, IntPtr.Zero)
                    ? new WindowsCommandResult(true)
                    : new WindowsCommandResult(false, "Failed to post WM_CLOSE.", NativeErrorCode: Marshal.GetLastPInvokeError()),
            MouseGestureWindowOperationKind.ToggleTopmost =>
                WindowsPlatformAdapter.ToggleTargetWindowTopmost(target),
            _ => new WindowsCommandResult(false, "Unknown window operation.")
        };
    }

    private static WindowsCommandResult MinimizeExternalWindow(IntPtr target)
    {
        _ = ShowWindow(target, SwMinimize);
        return IsIconic(target)
            ? new WindowsCommandResult(true)
            : new WindowsCommandResult(false, "Target window did not minimize.");
    }

    private static bool IsProtectedShellWindow(IntPtr window)
    {
        var builder = new StringBuilder(64);
        var len = GetClassNameW(window, builder, builder.Capacity);
        if (len <= 0) return false;
        var cls = builder.ToString();
        return cls is "Progman" or "WorkerW" or "Shell_TrayWnd" or "Shell_SecondaryTrayWnd";
    }

    private static NativeInput KeyInput(ushort vk, bool keyUp, bool extended)
    {
        uint flags = 0;
        if (extended) flags |= KeyEventFExtendedKey;
        if (keyUp) flags |= KeyEventFKeyUp;
        var scanCode = (ushort)(MapVirtualKeyW(vk, 0) & 0xFF);
        return new NativeInput
        {
            Type = InputKeyboard,
            Union = new InputUnion
            {
                Keyboard = new KeybdInput
                {
                    VirtualKey = vk,
                    ScanCode = scanCode,
                    Flags = flags,
                    ExtraInfo = MouseGestureStateMachine.SyntheticClickMarker
                }
            }
        };
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativeInput
    {
        public uint Type;
        public InputUnion Union;
    }

    [StructLayout(LayoutKind.Explicit)]
    private struct InputUnion
    {
        [FieldOffset(0)] public MouseInput Mouse;
        [FieldOffset(0)] public KeybdInput Keyboard;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MouseInput
    {
        public int Dx;
        public int Dy;
        public uint MouseData;
        public uint Flags;
        public uint Time;
        public nuint ExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct KeybdInput
    {
        public ushort VirtualKey;
        public ushort ScanCode;
        public uint Flags;
        public uint Time;
        public nuint ExtraInfo;
    }

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsWindow(IntPtr hWnd);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsWindowVisible(IntPtr hWnd);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsIconic(IntPtr hWnd);

    [DllImport("user32.dll")]
    private static extern IntPtr GetForegroundWindow();

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PostMessageW(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetClassNameW(IntPtr hWnd, StringBuilder lpClassName, int nMaxCount);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint SendInput(uint nInputs, NativeInput[] pInputs, int cbSize);

    [DllImport("user32.dll")]
    private static extern uint MapVirtualKeyW(uint uCode, uint uMapType);
}
