using System.Buffers.Binary;
using System.Drawing;
using System.Text;
using System.Threading.Channels;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;

namespace NxTools.PlatformHost.Tests;

// Safe fixture covering Windows standard clipboard privacy formats and GetClipboardOwner()
// process exclusion on the actual NativeClipboardFormats + EventWindow boundaries.
// No live OS clipboard, HWND, hooks, registry, service or user files are touched.
internal static class ClipboardPrivacyTests
{
    private const int UpdateMessage = 0x031D;

    private sealed class RecordingLog : IPlatformLog
    {
        internal readonly List<(string Level, string Name, Guid? Correlation, IReadOnlyDictionary<string, object?> Fields)> Entries = [];

        public void Write(
            string level,
            string eventName,
            Guid? correlationId = null,
            IReadOnlyDictionary<string, object?>? fields = null) =>
            Entries.Add((level, eventName, correlationId, fields ?? new Dictionary<string, object?>()));
    }

    internal static Task PrivacyFormatsBlockCaptureWithoutReadingContentOrStaging()
    {
        var cases = new (string Label, (uint Id, string Name, byte[]? Data)[] Formats, string ExpectedRule)[]
        {
            (
                "ExcludeClipboardContentFromMonitorProcessing empty data",
                [
                    (13u, string.Empty, Encoding.Unicode.GetBytes("TOP_SECRET_PASSWORD_1\0")),
                    (0xC100u, "ExcludeClipboardContentFromMonitorProcessing", null)
                ],
                NativeClipboardFormats.ExcludeFromMonitorFormatName
            ),
            (
                "ExcludeClipboardContentFromMonitorProcessing non-zero DWORD",
                [
                    (13u, string.Empty, Encoding.Unicode.GetBytes("TOP_SECRET_PASSWORD_2\0")),
                    (0xC101u, "excludeclipboardcontentfrommonitorprocessing", Dword(1))
                ],
                NativeClipboardFormats.ExcludeFromMonitorFormatName
            ),
            (
                "Clipboard Viewer Ignore",
                [
                    (13u, string.Empty, Encoding.Unicode.GetBytes("TOP_SECRET_PASSWORD_3\0")),
                    (0xC102u, "Clipboard Viewer Ignore", [])
                ],
                NativeClipboardFormats.ClipboardViewerIgnoreFormatName
            ),
            (
                "CanIncludeInClipboardHistory == 0",
                [
                    (13u, string.Empty, Encoding.Unicode.GetBytes("TOP_SECRET_PASSWORD_4\0")),
                    (0xC103u, "CanIncludeInClipboardHistory", Dword(0))
                ],
                NativeClipboardFormats.CanIncludeInClipboardHistoryFormatName
            ),
            (
                "CanIncludeInClipboardHistory == 1 combined with ExcludeClipboardContentFromMonitorProcessing",
                [
                    (0xC104u, "CanIncludeInClipboardHistory", Dword(1)),
                    (13u, string.Empty, Encoding.Unicode.GetBytes("TOP_SECRET_PASSWORD_5\0")),
                    (0xC105u, "ExcludeClipboardContentFromMonitorProcessing", Dword(1))
                ],
                NativeClipboardFormats.ExcludeFromMonitorFormatName
            )
        };

        foreach (var testCase in cases)
        {
            var log = new RecordingLog();
            var payloadReads = 0;
            var fileReads = 0;
            var imageReads = 0;
            var textReads = 0;
            var formatWrites = 0;
            var imageSaves = 0;
            var formatList = testCase.Formats;
            var map = formatList.ToDictionary(static entry => entry.Id);

            using var fixture = new ClipboardStagingTests.Fixture(
                content => content with
                {
                    CaptureFormats = (_, _) => RunSyntheticNativeCapture(
                        formatList,
                        map,
                        onPayloadRead: () => payloadReads++),
                    Files = () => { fileReads++; return []; },
                    Image = () => { imageReads++; return new Bitmap(2, 2); },
                    Text = () => { textReads++; return "TOP_SECRET_PASSWORD_TEXT"; },
                    SaveImage = (_, _, _) => { imageSaves++; },
                    WriteFormat = (_, _) => { formatWrites++; }
                },
                log: log);

            fixture.Capture();
            fixture.Window.ClipboardPublication.GetAwaiter().GetResult();

            Assert(payloadReads == 0, $"{testCase.Label}: normal native format payload must not be read");
            Assert(fileReads == 0, $"{testCase.Label}: Files() must not be called");
            Assert(imageReads == 0, $"{testCase.Label}: Image() must not be called");
            Assert(textReads == 0, $"{testCase.Label}: Text() must not be called");
            Assert(imageSaves == 0, $"{testCase.Label}: SaveImage() must not be called");
            Assert(formatWrites == 0, $"{testCase.Label}: WriteFormat() must not be called");
            Assert(!fixture.PayloadFiles().Any(), $"{testCase.Label}: no staging files may be written");
            Assert(!fixture.Events.Reader.TryRead(out _), $"{testCase.Label}: no clipboard event may be published");

            var privacyLogs = log.Entries.Where(static entry => entry.Name == "clipboard.capture_privacy_excluded").ToList();
            Assert(privacyLogs.Count == 1, $"{testCase.Label}: expected one privacy exclusion log");
            Assert(Equals(privacyLogs[0].Fields["rule"], testCase.ExpectedRule),
                $"{testCase.Label}: expected rule {testCase.ExpectedRule}");
            foreach (var value in privacyLogs[0].Fields.Values)
            {
                var serialized = value?.ToString() ?? string.Empty;
                Assert(!serialized.Contains("TOP_SECRET_PASSWORD", StringComparison.Ordinal),
                    $"{testCase.Label}: diagnostic log must never contain clipboard payload");
            }
        }

        return Task.CompletedTask;
    }

    internal static Task CanIncludeInClipboardHistoryEnabledAllowsCaptureAndSkipsMarkerFormat()
    {
        Assert(NativeClipboardFormats.ShouldSkip(0xC100, "ExcludeClipboardContentFromMonitorProcessing"),
            "ShouldSkip must skip ExcludeClipboardContentFromMonitorProcessing");
        Assert(NativeClipboardFormats.ShouldSkip(0xC101, "Clipboard Viewer Ignore"),
            "ShouldSkip must skip Clipboard Viewer Ignore");
        Assert(NativeClipboardFormats.ShouldSkip(0xC102, "canincludeinclipboardhistory"),
            "ShouldSkip must skip CanIncludeInClipboardHistory case-insensitively");
        Assert(!NativeClipboardFormats.ShouldSkip(0xC103, "HTML Format"),
            "ShouldSkip must preserve ordinary custom native formats");

        var log = new RecordingLog();
        var formats = new (uint Id, string Name, byte[]? Data)[]
        {
            (0xC103u, "CanIncludeInClipboardHistory", Dword(1)),
            (0xC200u, "HTML Format", Encoding.UTF8.GetBytes("<b>hello</b>"))
        };
        var map = formats.ToDictionary(static entry => entry.Id);
        var payloadReadFormats = new List<uint>();

        using var fixture = new ClipboardStagingTests.Fixture(
            content => content with
            {
                CaptureFormats = (_, _) => RunSyntheticNativeCapture(
                    formats,
                    map,
                    onPayloadReadFormat: id => payloadReadFormats.Add(id)),
                Files = () => [],
                Image = () => null,
                Text = () => "allowed clipboard text"
            },
            log: log);

        fixture.Capture();
        fixture.Window.ClipboardPublication.GetAwaiter().GetResult();

        Assert(payloadReadFormats.SequenceEqual(new uint[] { 0xC200u }),
            "privacy marker format must be skipped while ordinary custom format is captured");
        Assert(fixture.Events.Reader.TryRead(out var published), "allowed capture must publish an event");
        var captured = published as ClipboardCapturedEvent;
        Assert(captured is not null, "expected ClipboardCapturedEvent");
        Assert(captured!.Text == "allowed clipboard text", "allowed text must be captured");
        Assert(captured.NativeFormats is { Count: 1 } && captured.NativeFormats[0].FormatName == "HTML Format",
            "only non-privacy native formats may be staged and published");
        Assert(!log.Entries.Any(static entry => entry.Name == "clipboard.capture_privacy_excluded"),
            "allowed capture must not emit privacy exclusion log");

        return Task.CompletedTask;
    }

    internal static Task ClipboardOwnerProcessExcludesCaptureEvenWhenForegroundIsAllowed()
    {
        // Case 1: Foreground process is allowed ("notepad"), but GetClipboardOwner() is excluded ("KeePass.exe").
        {
            var log = new RecordingLog();
            var contentReads = 0;
            var window = new WindowsPlatformAdapter.EventWindow(
                Channel.CreateBounded<WindowsPlatformEvent>(4).Writer,
                log,
                new ClipboardCaptureOperations(
                    () => 0,
                    () => 10u,
                    () => new ForegroundContext(100, 100, 1000, "notepad", "Notes"),
                    (_, _) => contentReads++,
                    () => { },
                    () => { })
                {
                    ClipboardOwnerProcessName = () => "KeePass.exe"
                });

            window.DispatchClipboardMessage(UpdateMessage);
            window.StopClipboardCapture();

            Assert(contentReads == 0, "excluded clipboard owner must block capture before reading content");
            var excluded = log.Entries.Single(static entry => entry.Name == "clipboard.capture_excluded");
            Assert(Equals(excluded.Fields["match_source"], "clipboard_owner"),
                "exclusion diagnostic should attribute clipboard_owner");
            Assert(Equals(excluded.Fields["source_process_name"], "KeePass.exe"),
                "exclusion diagnostic should record excluded owner process name");
        }

        // Case 2: GetClipboardOwner() returns IntPtr.Zero (empty process name), foreground is excluded ("Bitwarden").
        {
            var log = new RecordingLog();
            var contentReads = 0;
            var window = new WindowsPlatformAdapter.EventWindow(
                Channel.CreateBounded<WindowsPlatformEvent>(4).Writer,
                log,
                new ClipboardCaptureOperations(
                    () => 0,
                    () => 11u,
                    () => new ForegroundContext(200, 200, 2000, "Bitwarden", "Vault"),
                    (_, _) => contentReads++,
                    () => { },
                    () => { })
                {
                    ClipboardOwnerProcessName = () => string.Empty
                });

            window.DispatchClipboardMessage(UpdateMessage);
            window.StopClipboardCapture();

            Assert(contentReads == 0, "null clipboard owner must fall back to foreground process exclusion");
            var excluded = log.Entries.Single(static entry => entry.Name == "clipboard.capture_excluded");
            Assert(Equals(excluded.Fields["match_source"], "foreground"),
                "fallback exclusion diagnostic should attribute foreground");
        }

        // Case 3: Both foreground and clipboard owner are allowed (or owner is empty).
        {
            var log = new RecordingLog();
            var contentReads = 0;
            var window = new WindowsPlatformAdapter.EventWindow(
                Channel.CreateBounded<WindowsPlatformEvent>(4).Writer,
                log,
                new ClipboardCaptureOperations(
                    () => 0,
                    () => 12u,
                    () => new ForegroundContext(300, 300, 3000, "notepad", "Notes"),
                    (_, _) => contentReads++,
                    () => { },
                    () => { })
                {
                    ClipboardOwnerProcessName = () => string.Empty
                });

            window.DispatchClipboardMessage(UpdateMessage);
            window.StopClipboardCapture();

            Assert(contentReads == 1, "non-excluded foreground with empty clipboard owner must capture normally");
            Assert(!log.Entries.Any(static entry => entry.Name == "clipboard.capture_excluded"),
                "non-excluded capture must not emit exclusion log");
        }

        return Task.CompletedTask;
    }

    internal static Task SequenceChangeMidReadDiscardsTornSnapshotAndCleansStaging()
    {
        var log = new RecordingLog();
        uint currentSequence = 10u;
        var rewriteCalls = 0;
        var formats = new (uint Id, string Name, byte[]? Data)[]
        {
            (0xC200u, "HTML Format", Encoding.UTF8.GetBytes("<b>before-change</b>"))
        };
        var map = formats.ToDictionary(static entry => entry.Id);

        using var fixture = new ClipboardStagingTests.Fixture(
            content => content with
            {
                CaptureFormats = (_, _) => RunSyntheticNativeCapture(formats, map),
                Files = () => [],
                Image = () => new Bitmap(2, 2),
                Text = () =>
                {
                    // Simulate another app (e.g. password manager) replacing clipboard mid-read.
                    currentSequence = 11u;
                    return "TOP_SECRET_PASSWORD_MID_READ";
                },
                RewriteImage = (IntPtr _, IReadOnlyList<CapturedClipboardNativeFormat> _, ReadOnlyMemory<byte> _,
                    string _, uint _, ClipboardNativeBuffers _, out IReadOnlyList<CapturedClipboardNativeFormat> rewritten,
                    out string? error, out int hresult) =>
                {
                    rewriteCalls++;
                    rewritten = [];
                    error = null;
                    hresult = 0;
                    return false;
                }
            },
            log: log,
            sequence: () => currentSequence);

        fixture.Capture(sequenceBefore: 10u);
        fixture.Window.ClipboardPublication.GetAwaiter().GetResult();

        Assert(rewriteCalls == 0, "changed sequence mid-read must skip image compatibility fallback rewrite");
        Assert(!fixture.Events.Reader.TryRead(out _), "changed sequence mid-read must not publish a torn clipboard event");
        Assert(!fixture.PayloadFiles().Any(), "changed sequence mid-read must clean up any staged temporary files");

        var skippedLogs = log.Entries
            .Where(static entry => entry.Name == "clipboard.capture_skipped"
                && Equals(entry.Fields.GetValueOrDefault("reason"), "sequence_changed"))
            .ToList();
        Assert(skippedLogs.Count == 1, "expected one sanitized sequence_changed skip log");
        Assert(Equals(skippedLogs[0].Fields["sequence_before"], 10u), "expected sequence_before == 10");
        Assert(Equals(skippedLogs[0].Fields["sequence_after"], 11u), "expected sequence_after == 11");
        foreach (var value in skippedLogs[0].Fields.Values)
        {
            var serialized = value?.ToString() ?? string.Empty;
            Assert(!serialized.Contains("TOP_SECRET_PASSWORD", StringComparison.Ordinal),
                "sequence_changed diagnostic log must never contain clipboard payload");
        }

        return Task.CompletedTask;
    }

    private static ClipboardNativeCaptureResult RunSyntheticNativeCapture(
        (uint Id, string Name, byte[]? Data)[] formats,
        Dictionary<uint, (uint Id, string Name, byte[]? Data)> map,
        Action? onPayloadRead = null,
        Action<uint>? onPayloadReadFormat = null)
    {
        var ids = formats.Select(static entry => entry.Id).ToArray();
        return NativeClipboardFormats.CaptureCore(
            openClipboard: static () => true,
            closeClipboard: static () => { },
            getLastHr: static () => 0,
            enumClipboardFormats: current =>
            {
                if (current == 0)
                {
                    return ids.Length > 0 ? ids[0] : 0u;
                }
                var index = Array.IndexOf(ids, current);
                return index >= 0 && index + 1 < ids.Length ? ids[index + 1] : 0u;
            },
            getFormatName: id => map.TryGetValue(id, out var entry) ? entry.Name : string.Empty,
            readPrivacyDword: id => map.TryGetValue(id, out var entry) ? entry.Data : null,
            readFormatPayload: (id, _) =>
            {
                onPayloadRead?.Invoke();
                onPayloadReadFormat?.Invoke(id);
                if (!map.TryGetValue(id, out var entry) || entry.Data is null || entry.Data.Length == 0)
                {
                    return null;
                }
                return entry.Data;
            });
    }

    private static byte[] Dword(uint value)
    {
        var bytes = new byte[4];
        BinaryPrimitives.WriteUInt32LittleEndian(bytes, value);
        return bytes;
    }

    private static void Assert(bool condition, string message)
    {
        if (!condition)
        {
            throw new InvalidOperationException(message);
        }
    }
}
