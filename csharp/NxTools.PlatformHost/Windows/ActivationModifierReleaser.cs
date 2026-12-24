namespace NxTools.PlatformHost.Windows;

internal readonly record struct KeyboardInputSpec(
    string Name,
    ushort VirtualKey,
    uint Flags);

internal static class ActivationModifierReleaser
{
    internal const uint KeyeventfExtendedKey = 0x0001;
    internal const uint KeyeventfKeyup = 0x0002;
    internal const ushort VkShift = 0x10;
    internal const ushort VkControl = 0x11;
    internal const ushort VkMenu = 0x12;
    internal const ushort VkInsert = 0x2D;
    internal const ushort VkV = 0x56;
    internal const ushort VkLWin = 0x5B;
    internal const ushort VkRWin = 0x5C;
    internal const ushort VkLShift = 0xA0;
    internal const ushort VkRShift = 0xA1;
    internal const ushort VkLControl = 0xA2;
    internal const ushort VkRControl = 0xA3;
    internal const ushort VkLMenu = 0xA4;
    internal const ushort VkRMenu = 0xA5;
    // Unassigned virtual key injected before Alt/Win KEYUP to suppress SC_KEYMENU / Start Menu.
    internal const ushort VkMenuMask = 0xE8;

    private static readonly ushort[] AllModifierKeys =
    [
        VkShift, VkControl, VkMenu,
        VkLShift, VkRShift, VkLControl, VkRControl, VkLMenu, VkRMenu,
        VkLWin, VkRWin
    ];

    private static readonly ushort[] NonControlModifierKeys =
    [
        VkShift, VkMenu,
        VkLShift, VkRShift, VkLMenu, VkRMenu,
        VkLWin, VkRWin
    ];

    private static readonly ushort[] NonShiftModifierKeys =
    [
        VkControl, VkMenu,
        VkLControl, VkRControl, VkLMenu, VkRMenu,
        VkLWin, VkRWin
    ];

    internal static ModifierReleaseResult Release(
        Func<ushort, bool> isKeyDown,
        Func<IReadOnlyList<KeyboardInputSpec>, IReadOnlyList<KeyboardInputStep>> sendBatch,
        Action<int> delay)
    {
        var initiallyPressed = QueryPressed(AllModifierKeys, isKeyDown);
        var inputSteps = new List<KeyboardInputStep>();
        var attempts = 0;
        for (; attempts < 12; attempts++)
        {
            var pressed = QueryPressed(AllModifierKeys, isKeyDown);
            if (pressed.Length == 0)
            {
                return new ModifierReleaseResult(true, initiallyPressed, [], attempts, inputSteps);
            }
            var batch = BuildReleaseBatch(pressed);
            inputSteps.AddRange(sendBatch(batch));
            delay(3);
        }
        var finallyPressed = QueryPressed(AllModifierKeys, isKeyDown);
        return new ModifierReleaseResult(
            finallyPressed.Length == 0,
            initiallyPressed,
            finallyPressed,
            attempts,
            inputSteps);
    }

    internal static PasteShortcutResult SendPasteShortcut(
        Func<ushort, bool> isKeyDown,
        Func<IReadOnlyList<KeyboardInputSpec>, IReadOnlyList<KeyboardInputStep>> sendBatch,
        Action<int> delay,
        int inputStructSize,
        ClipboardPasteKey pasteKey = ClipboardPasteKey.CtrlV)
    {
        if (pasteKey == ClipboardPasteKey.ShiftInsert)
        {
            return SendShiftInsertShortcut(isKeyDown, sendBatch, delay, inputStructSize);
        }
        // Pack any reasserted non-Ctrl modifier release with ctrl_down and v_down into one
        // atomic SendInput batch so physical Alt auto-repeat cannot interleave before V.
        var pressBatch = new List<KeyboardInputSpec>(6);
        var reasserted = QueryPressed(NonControlModifierKeys, isKeyDown);
        if (reasserted.Length > 0)
        {
            pressBatch.AddRange(BuildReleaseBatch(reasserted));
        }
        var ctrlDownIndex = pressBatch.Count;
        pressBatch.Add(new KeyboardInputSpec("ctrl_down", VkControl, 0));
        var vDownIndex = pressBatch.Count;
        pressBatch.Add(new KeyboardInputSpec("v_down", VkV, 0));

        var pressSteps = sendBatch(pressBatch);
        var ctrlDown = ExtractStep(pressSteps, ctrlDownIndex, "ctrl_down", VkControl, 0);
        var vDown = ExtractStep(pressSteps, vDownIndex, "v_down", VkV, 0);

        delay(10);

        var releaseSteps = sendBatch(
        [
            new KeyboardInputSpec("v_up", VkV, KeyeventfKeyup),
            new KeyboardInputSpec("ctrl_up", VkControl, KeyeventfKeyup)
        ]);
        var vUp = ExtractStep(releaseSteps, 0, "v_up", VkV, KeyeventfKeyup);
        var ctrlUp = ExtractStep(releaseSteps, 1, "ctrl_up", VkControl, KeyeventfKeyup);

        KeyboardInputStep[] steps = [ctrlDown, vDown, vUp, ctrlUp];
        return new PasteShortcutResult(
            steps.Aggregate(0U, static (sent, step) => sent + step.Sent),
            inputStructSize,
            steps);
    }

    private static PasteShortcutResult SendShiftInsertShortcut(
        Func<ushort, bool> isKeyDown,
        Func<IReadOnlyList<KeyboardInputSpec>, IReadOnlyList<KeyboardInputStep>> sendBatch,
        Action<int> delay,
        int inputStructSize)
    {
        var pressBatch = new List<KeyboardInputSpec>(6);
        var reasserted = QueryPressed(NonShiftModifierKeys, isKeyDown);
        if (reasserted.Length > 0)
        {
            pressBatch.AddRange(BuildReleaseBatch(reasserted));
        }
        var shiftDownIndex = pressBatch.Count;
        pressBatch.Add(new KeyboardInputSpec("shift_down", VkShift, 0));
        var insertDownIndex = pressBatch.Count;
        pressBatch.Add(new KeyboardInputSpec("insert_down", VkInsert, KeyeventfExtendedKey));

        var pressSteps = sendBatch(pressBatch);
        var shiftDown = ExtractStep(pressSteps, shiftDownIndex, "shift_down", VkShift, 0);
        var insertDown = ExtractStep(pressSteps, insertDownIndex, "insert_down", VkInsert, KeyeventfExtendedKey);

        delay(10);

        var releaseSteps = sendBatch(
        [
            new KeyboardInputSpec("insert_up", VkInsert, KeyeventfExtendedKey | KeyeventfKeyup),
            new KeyboardInputSpec("shift_up", VkShift, KeyeventfKeyup)
        ]);
        var insertUp = ExtractStep(releaseSteps, 0, "insert_up", VkInsert, KeyeventfExtendedKey | KeyeventfKeyup);
        var shiftUp = ExtractStep(releaseSteps, 1, "shift_up", VkShift, KeyeventfKeyup);

        KeyboardInputStep[] steps = [shiftDown, insertDown, insertUp, shiftUp];
        return new PasteShortcutResult(
            steps.Aggregate(0U, static (sent, step) => sent + step.Sent),
            inputStructSize,
            steps);
    }

    internal static IReadOnlyList<KeyboardInputSpec> BuildReleaseBatch(IReadOnlyList<ushort> pressed)
    {
        var batch = new List<KeyboardInputSpec>(pressed.Count + 2);
        var hasLShift = Contains(pressed, VkLShift);
        var hasRShift = Contains(pressed, VkRShift);
        var hasShift = Contains(pressed, VkShift);
        var hasLControl = Contains(pressed, VkLControl);
        var hasRControl = Contains(pressed, VkRControl);
        var hasControl = Contains(pressed, VkControl);
        var hasLMenu = Contains(pressed, VkLMenu);
        var hasRMenu = Contains(pressed, VkRMenu);
        var hasMenu = Contains(pressed, VkMenu);
        var hasLWin = Contains(pressed, VkLWin);
        var hasRWin = Contains(pressed, VkRWin);

        if (hasMenu || hasLMenu || hasRMenu || hasLWin || hasRWin)
        {
            batch.Add(new KeyboardInputSpec("menu_mask_down", VkMenuMask, 0));
            batch.Add(new KeyboardInputSpec("menu_mask_up", VkMenuMask, KeyeventfKeyup));
        }

        if (hasLShift) batch.Add(new KeyboardInputSpec("modifier_up", VkLShift, KeyeventfKeyup));
        if (hasRShift) batch.Add(new KeyboardInputSpec("modifier_up", VkRShift, KeyeventfKeyup));
        if (!hasLShift && !hasRShift && hasShift)
        {
            batch.Add(new KeyboardInputSpec("modifier_up", VkShift, KeyeventfKeyup));
        }

        if (hasLControl) batch.Add(new KeyboardInputSpec("modifier_up", VkLControl, KeyeventfKeyup));
        if (hasRControl) batch.Add(new KeyboardInputSpec("modifier_up", VkRControl, KeyeventfKeyup | KeyeventfExtendedKey));
        if (!hasLControl && !hasRControl && hasControl)
        {
            batch.Add(new KeyboardInputSpec("modifier_up", VkControl, KeyeventfKeyup));
        }

        if (hasLMenu) batch.Add(new KeyboardInputSpec("modifier_up", VkLMenu, KeyeventfKeyup));
        if (hasRMenu) batch.Add(new KeyboardInputSpec("modifier_up", VkRMenu, KeyeventfKeyup | KeyeventfExtendedKey));
        if (!hasLMenu && !hasRMenu && hasMenu)
        {
            batch.Add(new KeyboardInputSpec("modifier_up", VkMenu, KeyeventfKeyup));
        }

        if (hasLWin) batch.Add(new KeyboardInputSpec("modifier_up", VkLWin, KeyeventfKeyup | KeyeventfExtendedKey));
        if (hasRWin) batch.Add(new KeyboardInputSpec("modifier_up", VkRWin, KeyeventfKeyup | KeyeventfExtendedKey));

        return batch;
    }

    private static KeyboardInputStep ExtractStep(
        IReadOnlyList<KeyboardInputStep> steps,
        int index,
        string name,
        ushort key,
        uint flags) =>
        index >= 0 && index < steps.Count
            ? steps[index]
            : new KeyboardInputStep(name, key, flags, 0, 0);

    private static ushort[] QueryPressed(ushort[] keys, Func<ushort, bool> isKeyDown)
    {
        var pressed = new List<ushort>(keys.Length);
        foreach (var key in keys)
        {
            if (isKeyDown(key))
            {
                pressed.Add(key);
            }
        }
        return [.. pressed];
    }

    private static bool Contains(IReadOnlyList<ushort> keys, ushort target)
    {
        for (var i = 0; i < keys.Count; i++)
        {
            if (keys[i] == target)
            {
                return true;
            }
        }
        return false;
    }
}
