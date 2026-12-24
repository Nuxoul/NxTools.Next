using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows;

internal sealed class ClipboardAppRuleSet
{
    private readonly HashSet<string> _disableHotkeys;
    private readonly HashSet<string> _imagePasteAsPath;

    private ClipboardAppRuleSet(HashSet<string> disableHotkeys, HashSet<string> imagePasteAsPath)
    {
        _disableHotkeys = disableHotkeys;
        _imagePasteAsPath = imagePasteAsPath;
    }

    public static ClipboardAppRuleSet Empty { get; } = new(
        new HashSet<string>(StringComparer.OrdinalIgnoreCase),
        new HashSet<string>(StringComparer.OrdinalIgnoreCase));

    public static ClipboardAppRuleSet Create(IReadOnlyList<ClipboardAppRuleSpec>? rules)
    {
        if (rules is null || rules.Count == 0)
        {
            return Empty;
        }
        var disableHotkeys = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var imagePasteAsPath = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var rule in rules)
        {
            var stem = ClipboardPasteKeyResolver.NormalizeStem(rule.Process);
            if (stem.Length == 0)
            {
                continue;
            }
            if (rule.DisableHotkeys)
            {
                disableHotkeys.Add(stem);
            }
            if (rule.ImagePasteAsPath)
            {
                imagePasteAsPath.Add(stem);
            }
        }
        return new ClipboardAppRuleSet(disableHotkeys, imagePasteAsPath);
    }

    public bool IsHotkeysDisabled(string? processName)
    {
        if (_disableHotkeys.Count == 0)
        {
            return false;
        }
        var stem = ClipboardPasteKeyResolver.NormalizeStem(processName);
        return stem.Length > 0 && _disableHotkeys.Contains(stem);
    }

    public bool ShouldPasteImageAsPath(string? processName)
    {
        if (_imagePasteAsPath.Count == 0)
        {
            return false;
        }
        var stem = ClipboardPasteKeyResolver.NormalizeStem(processName);
        return stem.Length > 0 && _imagePasteAsPath.Contains(stem);
    }

    public static IReadOnlyList<string> CombineCaptureExclusions(
        IEnumerable<string> excludedProcesses,
        IReadOnlyList<ClipboardAppRuleSpec>? appRules)
    {
        if (appRules is null || appRules.Count == 0)
        {
            return excludedProcesses.ToArray();
        }
        var merged = new List<string>(excludedProcesses);
        foreach (var rule in appRules)
        {
            if (rule.DisableCapture && !string.IsNullOrWhiteSpace(rule.Process))
            {
                merged.Add(rule.Process);
            }
        }
        return merged;
    }
}

internal enum ClipboardDoubleTapTargetKey
{
    None,
    Control,
    ControlLeft,
    ControlRight,
    Shift,
    ShiftLeft,
    ShiftRight,
    Alt,
    AltLeft,
    AltRight
}

/// <summary>
/// Recognizes a clean single-side or either-side modifier double-tap on the second key release.
/// Any intervening non-target key press cancels the pending first tap.
/// </summary>
internal sealed class ClipboardDoubleTapTracker
{
    internal const int VkLShift = 0xA0;
    internal const int VkRShift = 0xA1;
    internal const int VkLControl = 0xA2;
    internal const int VkRControl = 0xA3;
    internal const int VkLMenu = 0xA4;
    internal const int VkRMenu = 0xA5;

    private readonly object _gate = new();
    private ClipboardDoubleTapTargetKey _target = ClipboardDoubleTapTargetKey.None;
    private uint _intervalMs = 300;
    private bool _suspended;
    private int _heldKey;
    private bool _hasFirstRelease;
    private uint _firstReleaseTick;

    public bool IsEnabled
    {
        get { lock (_gate) return _target != ClipboardDoubleTapTargetKey.None && !_suspended; }
    }

    public void Configure(ClipboardDoubleTapSpec? spec, bool enabled)
    {
        lock (_gate)
        {
            _target = enabled && spec is not null ? ParseKey(spec.Key) : ClipboardDoubleTapTargetKey.None;
            _intervalMs = spec is not null ? Math.Clamp(spec.IntervalMs, 100U, 1000U) : 300U;
            ResetLocked();
        }
    }

    public void SetSuspended(bool suspended)
    {
        lock (_gate)
        {
            _suspended = suspended;
            if (suspended)
            {
                ResetLocked();
            }
        }
    }

    public void Reset()
    {
        lock (_gate)
        {
            ResetLocked();
        }
    }

    public void OnKeyDown(int virtualKey, uint timestamp)
    {
        lock (_gate)
        {
            if (_target == ClipboardDoubleTapTargetKey.None || _suspended)
            {
                return;
            }
            if (!Matches(_target, virtualKey))
            {
                ResetLocked();
                return;
            }
            if (_heldKey == virtualKey)
            {
                // Auto-repeat while the modifier is physically held.
                return;
            }
            if (_heldKey != 0 && _heldKey != virtualKey)
            {
                // Simultaneous opposite side press cancels the clean tap sequence.
                ResetLocked();
                return;
            }
            if (_hasFirstRelease && unchecked(timestamp - _firstReleaseTick) > _intervalMs)
            {
                _hasFirstRelease = false;
            }
            _heldKey = virtualKey;
        }
    }

    public bool OnKeyUp(int virtualKey, uint timestamp)
    {
        lock (_gate)
        {
            if (_target == ClipboardDoubleTapTargetKey.None || _suspended)
            {
                return false;
            }
            if (!Matches(_target, virtualKey))
            {
                ResetLocked();
                return false;
            }
            if (_heldKey != virtualKey)
            {
                ResetLocked();
                return false;
            }
            _heldKey = 0;
            if (_hasFirstRelease)
            {
                var elapsed = unchecked(timestamp - _firstReleaseTick);
                _hasFirstRelease = false;
                if (elapsed <= _intervalMs)
                {
                    return true;
                }
            }
            _hasFirstRelease = true;
            _firstReleaseTick = timestamp;
            return false;
        }
    }

    internal static ClipboardDoubleTapTargetKey ParseKey(string? raw) =>
        (raw?.Trim().ToLowerInvariant()) switch
        {
            "control" => ClipboardDoubleTapTargetKey.Control,
            "control_left" => ClipboardDoubleTapTargetKey.ControlLeft,
            "control_right" => ClipboardDoubleTapTargetKey.ControlRight,
            "shift" => ClipboardDoubleTapTargetKey.Shift,
            "shift_left" => ClipboardDoubleTapTargetKey.ShiftLeft,
            "shift_right" => ClipboardDoubleTapTargetKey.ShiftRight,
            "alt" => ClipboardDoubleTapTargetKey.Alt,
            "alt_left" => ClipboardDoubleTapTargetKey.AltLeft,
            "alt_right" => ClipboardDoubleTapTargetKey.AltRight,
            _ => ClipboardDoubleTapTargetKey.None
        };

    private static bool Matches(ClipboardDoubleTapTargetKey target, int vk) =>
        target switch
        {
            ClipboardDoubleTapTargetKey.Control => vk is VkLControl or VkRControl,
            ClipboardDoubleTapTargetKey.ControlLeft => vk == VkLControl,
            ClipboardDoubleTapTargetKey.ControlRight => vk == VkRControl,
            ClipboardDoubleTapTargetKey.Shift => vk is VkLShift or VkRShift,
            ClipboardDoubleTapTargetKey.ShiftLeft => vk == VkLShift,
            ClipboardDoubleTapTargetKey.ShiftRight => vk == VkRShift,
            ClipboardDoubleTapTargetKey.Alt => vk is VkLMenu or VkRMenu,
            ClipboardDoubleTapTargetKey.AltLeft => vk == VkLMenu,
            ClipboardDoubleTapTargetKey.AltRight => vk == VkRMenu,
            _ => false
        };

    private void ResetLocked()
    {
        _heldKey = 0;
        _hasFirstRelease = false;
        _firstReleaseTick = 0;
    }
}

/// <summary>
/// Tracks middle-mouse hold duration with optional single-modifier constraint,
/// firing at most once per continuous physical press.
/// </summary>
internal sealed class ClipboardMiddleMouseTracker
{
    private bool _enabled;
    private string? _requiredModifier;
    private long _holdThresholdMs = 200;
    private long? _pressedSinceMs;
    private bool _firedForCurrentPress;

    public bool IsEnabled => _enabled;

    public void Configure(ClipboardMiddleMouseSpec? spec, bool enabled)
    {
        _enabled = enabled && spec is not null;
        _requiredModifier = string.IsNullOrWhiteSpace(spec?.Modifier)
            ? null
            : spec!.Modifier!.Trim().ToLowerInvariant();
        _holdThresholdMs = spec is not null ? Math.Clamp(spec.HoldThresholdMs, 10U, 1000U) : 200L;
        _pressedSinceMs = null;
        _firedForCurrentPress = false;
    }

    public bool Sample(
        bool middleDown,
        bool controlDown,
        bool altDown,
        bool shiftDown,
        bool winDown,
        long nowMs)
    {
        if (!_enabled || !middleDown)
        {
            _pressedSinceMs = null;
            _firedForCurrentPress = false;
            return false;
        }
        if (_firedForCurrentPress)
        {
            return false;
        }
        if (!ModifiersMatch(controlDown, altDown, shiftDown, winDown))
        {
            _pressedSinceMs = null;
            return false;
        }
        if (_pressedSinceMs is null)
        {
            _pressedSinceMs = nowMs;
            return false;
        }
        if (nowMs - _pressedSinceMs.Value >= _holdThresholdMs)
        {
            _firedForCurrentPress = true;
            return true;
        }
        return false;
    }

    private bool ModifiersMatch(bool controlDown, bool altDown, bool shiftDown, bool winDown) =>
        _requiredModifier switch
        {
            null => !controlDown && !altDown && !shiftDown && !winDown,
            "control" => controlDown && !altDown && !shiftDown && !winDown,
            "alt" => altDown && !controlDown && !shiftDown && !winDown,
            "shift" => shiftDown && !controlDown && !altDown && !winDown,
            _ => false
        };
}

/// <summary>
/// Coordinates hold-to-scroll Quick Paste keyboard transitions once opened via its registered hotkey.
/// </summary>
internal sealed class ClipboardQuickPasteSessionTracker
{
    private const uint ModAlt = 0x0001;
    private const uint ModControl = 0x0002;
    private const uint ModShift = 0x0004;
    private const uint ModWin = 0x0008;
    private const int WheelDelta = 120;

    private const int VkTab = 0x09;
    private const int VkEscape = 0x1B;
    private const int VkLeft = 0x25;
    private const int VkUp = 0x26;
    private const int VkRight = 0x27;
    private const int VkDown = 0x28;
    private const int VkLWin = 0x5B;
    private const int VkRWin = 0x5C;

    private readonly object _gate = new();
    private uint _requiredModifiers;
    private bool _active;
    private int _wheelRemainder;

    public bool IsActive
    {
        get { lock (_gate) return _active; }
    }

    public void Configure(uint requiredModifiers)
    {
        lock (_gate)
        {
            _requiredModifiers = requiredModifiers;
            _active = false;
        }
    }

    /// <summary>
    /// Called on WM_HOTKEY for the Quick Paste hotkey (registered with repeat enabled).
    /// First press opens the session; subsequent presses/repeats step to the next item.
    /// </summary>
    public string OnTriggerHotKey(Func<int, bool>? isKeyDown = null)
    {
        lock (_gate)
        {
            // If an earlier session was committed/closed by pointer click in Rust while the
            // modifier was already released, recover cleanly instead of getting stuck in step_next.
            if (_active && _requiredModifiers != 0 && isKeyDown is not null
                && !AreRequiredModifiersDown(_requiredModifiers, isKeyDown))
            {
                _active = false;
            }
            if (!_active)
            {
                _active = true;
                _wheelRemainder = 0;
                return "open";
            }
            return "step_next";
        }
    }

    /// <summary>
    /// Ends a session whose modifier is already up. The release never reaches the hook when the
    /// secure desktop or a session lock takes the keyboard.
    /// </summary>
    public bool RetireIfReleased(Func<int, bool> isKeyDown)
    {
        lock (_gate)
        {
            if (!_active || AreRequiredModifiersDown(_requiredModifiers, isKeyDown))
            {
                return false;
            }
            _active = false;
            return true;
        }
    }

    public string? OnHookKeyDown(int virtualKey)
    {
        lock (_gate)
        {
            if (!_active)
            {
                return null;
            }
            switch (virtualKey)
            {
                case VkEscape:
                    _active = false;
                    return "cancel";
                case VkDown:
                    return "step_next";
                case VkUp:
                    return "step_previous";
                case VkLeft:
                case VkRight:
                case VkTab:
                    return "switch_tab";
                default:
                    return null;
            }
        }
    }

    public string? OnHookKeyUp(int virtualKey, Func<int, bool> isKeyDown)
    {
        lock (_gate)
        {
            if (!_active || _requiredModifiers == 0)
            {
                return null;
            }
            if (!IsModifierVirtualKey(virtualKey))
            {
                return null;
            }
            // WH_KEYBOARD_LL runs BEFORE Windows updates GetAsyncKeyState for the releasing key,
            // so treat `virtualKey` itself as already released when checking remaining modifiers.
            bool EffectiveIsDown(int vk) => !IsSameModifierKey(vk, virtualKey) && isKeyDown(vk);
            if (!AreRequiredModifiersDown(_requiredModifiers, EffectiveIsDown))
            {
                _active = false;
                // Shift held at the release asks for the image path instead of the image.
                return (_requiredModifiers & ModShift) == 0 && IsShiftDown(isKeyDown)
                    ? "commit_image_path"
                    : "commit";
            }
            return null;
        }
    }

    /// <summary>
    /// Returns the step this wheel event completes. Wheels that report less than one notch at a
    /// time accumulate until a full notch.
    /// </summary>
    public string? OnWheel(int delta)
    {
        lock (_gate)
        {
            if (!_active)
            {
                return null;
            }
            if (Math.Sign(delta) != Math.Sign(_wheelRemainder))
            {
                _wheelRemainder = 0;
            }
            _wheelRemainder += delta;
            if (Math.Abs(_wheelRemainder) < WheelDelta)
            {
                return null;
            }
            var action = _wheelRemainder < 0 ? "step_next" : "step_previous";
            _wheelRemainder %= WheelDelta;
            return action;
        }
    }

    public void Cancel()
    {
        lock (_gate)
        {
            _active = false;
        }
    }

    private static bool IsShiftDown(Func<int, bool> isKeyDown) =>
        isKeyDown(ClipboardDoubleTapTracker.VkLShift) || isKeyDown(ClipboardDoubleTapTracker.VkRShift);

    private static bool IsSameModifierKey(int queryVk, int releasingVk) =>
        queryVk == releasingVk
        || (releasingVk == 0x11 && queryVk is ClipboardDoubleTapTracker.VkLControl or ClipboardDoubleTapTracker.VkRControl)
        || (releasingVk == 0x10 && queryVk is ClipboardDoubleTapTracker.VkLShift or ClipboardDoubleTapTracker.VkRShift)
        || (releasingVk == 0x12 && queryVk is ClipboardDoubleTapTracker.VkLMenu or ClipboardDoubleTapTracker.VkRMenu);

    private static bool IsModifierVirtualKey(int vk) =>
        vk is ClipboardDoubleTapTracker.VkLControl or ClipboardDoubleTapTracker.VkRControl or 0x11
            or ClipboardDoubleTapTracker.VkLShift or ClipboardDoubleTapTracker.VkRShift or 0x10
            or ClipboardDoubleTapTracker.VkLMenu or ClipboardDoubleTapTracker.VkRMenu or 0x12
            or VkLWin or VkRWin;

    private static bool AreRequiredModifiersDown(uint modifiers, Func<int, bool> isKeyDown)
    {
        if ((modifiers & ModControl) != 0 &&
            !isKeyDown(ClipboardDoubleTapTracker.VkLControl) &&
            !isKeyDown(ClipboardDoubleTapTracker.VkRControl))
        {
            return false;
        }
        if ((modifiers & ModAlt) != 0 &&
            !isKeyDown(ClipboardDoubleTapTracker.VkLMenu) &&
            !isKeyDown(ClipboardDoubleTapTracker.VkRMenu))
        {
            return false;
        }
        if ((modifiers & ModShift) != 0 &&
            !isKeyDown(ClipboardDoubleTapTracker.VkLShift) &&
            !isKeyDown(ClipboardDoubleTapTracker.VkRShift))
        {
            return false;
        }
        if ((modifiers & ModWin) != 0 &&
            !isKeyDown(VkLWin) &&
            !isKeyDown(VkRWin))
        {
            return false;
        }
        return true;
    }
}
