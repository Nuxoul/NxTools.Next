using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;

namespace NxTools.PlatformHost.Tests;

internal static class PasteModifierReleaseTests
{
    public static Task AltReleaseInjectsMenuMaskBeforeKeyUpAndDeduplicatesGenericAlt()
    {
        var down = new HashSet<ushort>
        {
            ActivationModifierReleaser.VkMenu,
            ActivationModifierReleaser.VkLMenu
        };
        var batches = new List<IReadOnlyList<KeyboardInputSpec>>();

        var result = ActivationModifierReleaser.Release(
            key => down.Contains(key),
            specs =>
            {
                batches.Add(specs.ToArray());
                foreach (var spec in specs)
                {
                    if ((spec.Flags & ActivationModifierReleaser.KeyeventfKeyup) != 0)
                    {
                        down.Remove(spec.VirtualKey);
                        if (spec.VirtualKey is ActivationModifierReleaser.VkLMenu or ActivationModifierReleaser.VkRMenu)
                        {
                            down.Remove(ActivationModifierReleaser.VkMenu);
                        }
                    }
                }
                return specs.Select(spec => new KeyboardInputStep(spec.Name, spec.VirtualKey, spec.Flags, 1, 0)).ToArray();
            },
            _ => { });

        Assert(result.Success, "Alt release should converge cleanly");
        Assert(batches.Count == 1, "Alt release must mask and lift Alt in one atomic SendInput batch");
        var batch = batches[0];
        Assert(batch.Count == 3, $"Expected 3 atomic events (mask down/up + left Alt up), got {batch.Count}");
        Assert(batch[0] == new KeyboardInputSpec("menu_mask_down", ActivationModifierReleaser.VkMenuMask, 0),
            "menu mask down must precede Alt keyup");
        Assert(batch[1] == new KeyboardInputSpec("menu_mask_up", ActivationModifierReleaser.VkMenuMask, ActivationModifierReleaser.KeyeventfKeyup),
            "menu mask up must precede Alt keyup");
        Assert(batch[2] == new KeyboardInputSpec("modifier_up", ActivationModifierReleaser.VkLMenu, ActivationModifierReleaser.KeyeventfKeyup),
            "left Alt keyup should not duplicate generic VK_MENU");
        return Task.CompletedTask;
    }

    public static Task RightAltAndWinUseExtendedKeyFlagWithMenuMask()
    {
        var down = new HashSet<ushort>
        {
            ActivationModifierReleaser.VkMenu,
            ActivationModifierReleaser.VkRMenu,
            ActivationModifierReleaser.VkLWin
        };
        var batches = new List<IReadOnlyList<KeyboardInputSpec>>();

        var result = ActivationModifierReleaser.Release(
            key => down.Contains(key),
            specs =>
            {
                batches.Add(specs.ToArray());
                down.Clear();
                return specs.Select(spec => new KeyboardInputStep(spec.Name, spec.VirtualKey, spec.Flags, 1, 0)).ToArray();
            },
            _ => { });

        Assert(result.Success, "Right Alt + Win release should succeed");
        Assert(batches.Count == 1, "Expected single atomic batch");
        var batch = batches[0];
        var extUp = ActivationModifierReleaser.KeyeventfKeyup | ActivationModifierReleaser.KeyeventfExtendedKey;
        Assert(batch.Count == 4, $"Expected 4 events, got {batch.Count}");
        Assert(batch[0].VirtualKey == ActivationModifierReleaser.VkMenuMask && batch[0].Flags == 0, "mask down");
        Assert(batch[1].VirtualKey == ActivationModifierReleaser.VkMenuMask && batch[1].Flags == ActivationModifierReleaser.KeyeventfKeyup, "mask up");
        Assert(batch[2] == new KeyboardInputSpec("modifier_up", ActivationModifierReleaser.VkRMenu, extUp), "right Alt needs extended keyup");
        Assert(batch[3] == new KeyboardInputSpec("modifier_up", ActivationModifierReleaser.VkLWin, extUp), "left Win needs extended keyup");
        return Task.CompletedTask;
    }

    public static Task ShiftAndCtrlOnlyDoNotInjectMenuMask()
    {
        var batch = ActivationModifierReleaser.BuildReleaseBatch(
        [
            ActivationModifierReleaser.VkShift,
            ActivationModifierReleaser.VkLShift,
            ActivationModifierReleaser.VkControl,
            ActivationModifierReleaser.VkRControl
        ]);

        Assert(batch.All(spec => spec.VirtualKey != ActivationModifierReleaser.VkMenuMask),
            "Shift/Ctrl-only release must not inject a menu mask key");
        Assert(batch.Count == 2, $"Expected deduplicated Shift + RightCtrl release, got {batch.Count}");
        Assert(batch[0] == new KeyboardInputSpec("modifier_up", ActivationModifierReleaser.VkLShift, ActivationModifierReleaser.KeyeventfKeyup),
            "left Shift release");
        Assert(batch[1] == new KeyboardInputSpec(
            "modifier_up",
            ActivationModifierReleaser.VkRControl,
            ActivationModifierReleaser.KeyeventfKeyup | ActivationModifierReleaser.KeyeventfExtendedKey),
            "right Ctrl release needs extended flag");
        return Task.CompletedTask;
    }

    public static Task SendPasteShortcutClearsReassertedAltBeforeVDown()
    {
        var down = new HashSet<ushort>
        {
            ActivationModifierReleaser.VkMenu,
            ActivationModifierReleaser.VkLMenu
        };
        var batches = new List<IReadOnlyList<KeyboardInputSpec>>();
        var delays = new List<int>();

        var result = ActivationModifierReleaser.SendPasteShortcut(
            key => down.Contains(key),
            specs =>
            {
                batches.Add(specs.ToArray());
                foreach (var spec in specs)
                {
                    if ((spec.Flags & ActivationModifierReleaser.KeyeventfKeyup) != 0)
                    {
                        down.Remove(spec.VirtualKey);
                        if (spec.VirtualKey == ActivationModifierReleaser.VkLMenu)
                        {
                            down.Remove(ActivationModifierReleaser.VkMenu);
                        }
                    }
                }
                return specs.Select(spec => new KeyboardInputStep(spec.Name, spec.VirtualKey, spec.Flags, 1, 0)).ToArray();
            },
            delayMs => delays.Add(delayMs),
            WindowsPlatformAdapter.NativeInputSize);

        Assert(result.Sent == 4, $"Paste shortcut must still report 4 confirmed paste events, got {result.Sent}");
        Assert(result.Steps.Select(step => step.Name).SequenceEqual(["ctrl_down", "v_down", "v_up", "ctrl_up"]),
            "Paste shortcut diagnostic steps must remain unchanged");
        Assert(batches.Count == 2, $"Expected 2 atomic batches (press + release), got {batches.Count}");
        Assert(delays.SequenceEqual([10]), $"Expected single 10ms delay between press and release batches, got [{string.Join(",", delays)}]");
        Assert(batches[0].Select(spec => (spec.Name, spec.VirtualKey)).SequenceEqual(
        [
            ("menu_mask_down", ActivationModifierReleaser.VkMenuMask),
            ("menu_mask_up", ActivationModifierReleaser.VkMenuMask),
            ("modifier_up", ActivationModifierReleaser.VkLMenu),
            ("ctrl_down", ActivationModifierReleaser.VkControl),
            ("v_down", ActivationModifierReleaser.VkV)
        ]), "Reasserted Alt release must be packed atomically with ctrl_down and v_down");
        Assert(batches[1].Select(spec => (spec.Name, spec.VirtualKey)).SequenceEqual(
        [
            ("v_up", ActivationModifierReleaser.VkV),
            ("ctrl_up", ActivationModifierReleaser.VkControl)
        ]), "Key-up batch must release V then Ctrl atomically");
        return Task.CompletedTask;
    }

    public static Task SendPasteShortcutPairsCtrlAndVDownAtomicallyWhenModifiersClear()
    {
        var batches = new List<IReadOnlyList<KeyboardInputSpec>>();
        var delays = new List<int>();

        var result = ActivationModifierReleaser.SendPasteShortcut(
            _ => false,
            specs =>
            {
                batches.Add(specs.ToArray());
                return specs.Select(spec => new KeyboardInputStep(spec.Name, spec.VirtualKey, spec.Flags, 1, 0)).ToArray();
            },
            delayMs => delays.Add(delayMs),
            WindowsPlatformAdapter.NativeInputSize);

        Assert(result.Sent == 4, $"Expected 4 confirmed paste events, got {result.Sent}");
        Assert(batches.Count == 2, $"Expected 2 atomic batches, got {batches.Count}");
        Assert(delays.SequenceEqual([10]), $"Expected single 10ms hold delay, got [{string.Join(",", delays)}]");
        Assert(batches[0].Select(spec => (spec.Name, spec.VirtualKey, spec.Flags)).SequenceEqual(
        [
            ("ctrl_down", ActivationModifierReleaser.VkControl, 0U),
            ("v_down", ActivationModifierReleaser.VkV, 0U)
        ]), "ctrl_down and v_down must share one atomic SendInput batch with no delay between them");
        Assert(batches[1].Select(spec => (spec.Name, spec.VirtualKey, spec.Flags)).SequenceEqual(
        [
            ("v_up", ActivationModifierReleaser.VkV, ActivationModifierReleaser.KeyeventfKeyup),
            ("ctrl_up", ActivationModifierReleaser.VkControl, ActivationModifierReleaser.KeyeventfKeyup)
        ]), "v_up and ctrl_up must share one atomic release batch");
        return Task.CompletedTask;
    }

    public static Task CoordinatorReleasesHeldModifiersBeforeActivatingTarget()
    {
        var operations = new RecordingPasteOperations();
        var coordinator = new WindowsPasteCoordinator(operations);

        var result = coordinator.Execute(new PasteTextCommand("C:\\image.png", 10, 11, true));

        Assert(result.Success, "Paste with pre-activation Alt release should succeed");
        Assert(operations.Calls.SequenceEqual(
        [
            "write_clipboard",
            "prepare_modifiers",
            "activate",
            "delay:40",
            "release_modifiers",
            "send_paste"
        ]), $"Unexpected paste ordering: {string.Join(", ", operations.Calls)}");
        return Task.CompletedTask;
    }

    private sealed class RecordingPasteOperations : IWindowsPasteOperations
    {
        public List<string> Calls { get; } = [];
        public bool IsWindow(long windowHandle) => windowHandle is 10 or 11;
        public uint GetClipboardSequenceNumber() => 1;
        public ClipboardWriteResult WriteClipboard(ClipboardPastePayload payload)
        {
            Calls.Add("write_clipboard");
            return new(true, null, [new(1, true, 0, null)]);
        }
        public PasteWindowSnapshot CaptureWindowState(long targetWindowHandle) => new(10, 10, 10, 1, 2, 2, 3, 3);
        public bool TryActivateWindow(long targetWindowHandle, long focusWindowHandle)
        {
            Calls.Add("activate");
            return true;
        }
        public bool IsForegroundWindowForTarget(long targetWindowHandle) => true;
        public ModifierReleaseResult PrepareActivationModifiers()
        {
            Calls.Add("prepare_modifiers");
            return new(true, [ActivationModifierReleaser.VkMenu, ActivationModifierReleaser.VkLMenu], [], 1, []);
        }
        public ModifierReleaseResult ReleaseActivationModifiers()
        {
            Calls.Add("release_modifiers");
            return new(true, [], [], 0, []);
        }
        public PasteShortcutResult SendPasteShortcut()
        {
            Calls.Add("send_paste");
            return new(4, WindowsPlatformAdapter.NativeInputSize, []);
        }
        public PostPasteResult PostPaste(long targetWindowHandle) => new(true, 0, null);
        public void Delay(int milliseconds) => Calls.Add($"delay:{milliseconds}");
    }

    private static void Assert(bool condition, string message)
    {
        if (!condition)
        {
            throw new InvalidOperationException(message);
        }
    }
}
