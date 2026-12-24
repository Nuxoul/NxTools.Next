using System.Drawing;
using System.Drawing.Imaging;
using System.Text;
using System.Text.Json;
using System.Threading.Channels;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;

namespace NxTools.PlatformHost.Tests;

// Pure isolated fixtures covering clipboard capture reliability and disk-backed image reference.
// No live OS clipboard, HWND, hooks, registry, service or user files are touched.
internal static class ClipboardCaptureReliabilityTests
{
    private const int UpdateMessage = 0x031D;
    private const int TimerMessage = 0x0113;
    private const int RetryTimer = 1;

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

    public static async Task DiskImagePromotionAvoidsDuplicateCopyAndRewrite()
    {
        var saves = 0;
        var fallbacks = 0;
        var rewrites = 0;
        string source = "";
        using var fixture = new ClipboardStagingTests.Fixture(content => content with
        {
            Files = () => [source],
            Text = () => null,
            Image = () => null,
            SaveImage = (image, path, maximum) => { saves++; ClipboardImageEncoding.SavePng(image, path, maximum); },
            PersistImageFallback = path => { fallbacks++; return path; },
            RewriteImage = (IntPtr _, IReadOnlyList<CapturedClipboardNativeFormat> _, ReadOnlyMemory<byte> _,
                string _, uint _, ClipboardNativeBuffers _, out IReadOnlyList<CapturedClipboardNativeFormat> rewritten,
                out string? error, out int hresult) =>
            {
                rewrites++;
                rewritten = [];
                error = null;
                hresult = 0;
                return true;
            }
        });
        source = Path.Combine(fixture.Root, "disk-photo.png");
        using (var bitmap = new Bitmap(11, 7))
        {
            bitmap.SetPixel(0, 0, Color.FromArgb(255, 12, 34, 56));
            bitmap.Save(source, ImageFormat.Png);
        }

        fixture.Capture();
        await fixture.Window.ClipboardPublication.WaitAsync(TimeSpan.FromSeconds(5));

        Assert(saves == 0, $"disk-backed image must not re-encode into staging (observed saves={saves})");
        Assert(fallbacks == 0, $"disk-backed image must not write clipboard-paste-fallback (observed fallbacks={fallbacks})");
        Assert(rewrites == 0, $"disk-backed image must not rewrite live clipboard CF_HDROP (observed rewrites={rewrites})");
        Assert(!fixture.PayloadFiles().Any(path => Path.GetExtension(path) == ".png"),
            "disk-backed image must not stage a duplicate PNG");
        Assert(fixture.Events.Reader.TryRead(out var item) && item is ClipboardCapturedEvent capture &&
            capture.Image is { Width: 11, Height: 7 } &&
            string.IsNullOrEmpty(capture.Image.StagingPath) &&
            string.Equals(capture.Image.SourcePath, Path.GetFullPath(source), StringComparison.OrdinalIgnoreCase) &&
            capture.Paths.Count == 0,
            "disk-backed image must publish source_path and dimensions without staging path or duplicate file paths");
        var envelope = PlatformEventEnvelopeFactory.Create((ClipboardCapturedEvent)item!);
        var serialized = JsonSerializer.Serialize(envelope, JsonDefaults.Options);
        Assert(serialized.Contains("\"source_path\"", StringComparison.Ordinal),
            "wire envelope must serialize source_path for Rust worker");
        WindowsPlatformAdapter.CleanupClipboardCapturedStaging((ClipboardCapturedEvent)item!);
        Assert(File.Exists(source), "staging cleanup must never delete borrowed disk image");
    }

    public static async Task AtomicNativeSnapshotDecodesTextAndFilesWithoutSecondaryReads()
    {
        var secondaryFileCalls = 0;
        var secondaryTextCalls = 0;
        var secondaryImageCalls = 0;
        var textBytes = Encoding.Unicode.GetBytes("原子读取文本\0");
        using (var textFixture = new ClipboardStagingTests.Fixture(content => content with
        {
            CaptureFormatsWithLimits = (_, _, _) => NativeClipboardFormats.CaptureCore(
                openClipboard: static () => true,
                closeClipboard: static () => { },
                getLastHr: static () => 0,
                enumClipboardFormats: current => current == 0 ? 13u : 0u,
                getFormatName: static _ => string.Empty,
                readPrivacyDword: static _ => null,
                readFormatPayload: (id, _) => id == 13u ? textBytes : null,
                extractAtomicContent: true),
            Files = () => { secondaryFileCalls++; return []; },
            Text = () => { secondaryTextCalls++; return null; },
            Image = () => { secondaryImageCalls++; return null; }
        }))
        {
            textFixture.Capture();
            await textFixture.Window.ClipboardPublication.WaitAsync(TimeSpan.FromSeconds(5));
            Assert(secondaryFileCalls == 0 && secondaryTextCalls == 0 && secondaryImageCalls == 0,
                "atomic text snapshot must not invoke secondary WinForms clipboard reads");
            Assert(textFixture.Events.Reader.TryRead(out var item) && item is ClipboardCapturedEvent { Text: "原子读取文本" },
                "atomic CF_UNICODETEXT must decode directly from captured native snapshot");
            WindowsPlatformAdapter.CleanupClipboardCapturedStaging((ClipboardCapturedEvent)item!);
        }

        var dropPaths = new[] { @"C:\folder\alpha.txt", @"C:\folder\beta.txt" };
        var dropBytes = ClipboardFileDropPayload.Encode(dropPaths);
        using (var fileFixture = new ClipboardStagingTests.Fixture(content => content with
        {
            CaptureFormatsWithLimits = (_, _, _) => NativeClipboardFormats.CaptureCore(
                openClipboard: static () => true,
                closeClipboard: static () => { },
                getLastHr: static () => 0,
                enumClipboardFormats: current => current == 0 ? 15u : 0u,
                getFormatName: static _ => string.Empty,
                readPrivacyDword: static _ => null,
                readFormatPayload: (id, _) => id == 15u ? dropBytes : null,
                extractAtomicContent: true),
            Files = () => { secondaryFileCalls++; return []; },
            Text = () => { secondaryTextCalls++; return null; },
            Image = () => { secondaryImageCalls++; return null; }
        }))
        {
            fileFixture.Capture();
            await fileFixture.Window.ClipboardPublication.WaitAsync(TimeSpan.FromSeconds(5));
            Assert(secondaryFileCalls == 0 && secondaryTextCalls == 0 && secondaryImageCalls == 0,
                "atomic file-drop snapshot must not invoke secondary WinForms clipboard reads");
            Assert(fileFixture.Events.Reader.TryRead(out var item) && item is ClipboardCapturedEvent capture &&
                capture.Paths.SequenceEqual(dropPaths),
                "atomic CF_HDROP must decode all dropped paths directly from captured native snapshot");
            WindowsPlatformAdapter.CleanupClipboardCapturedStaging((ClipboardCapturedEvent)item!);
        }
    }

    public static Task Win32WriteImageTextAndFilesAreCanonicalAndSafe()
    {
        var root = Path.Combine(Environment.GetEnvironmentVariable("PI_SCRATCH_DIR") ?? Path.GetTempPath(),
            "clipboard-write-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        try
        {
            var writeCalls = 0;
            var missingOk = NativeClipboardFormats.TryWriteImageFileCore(
                Path.Combine(root, "does-not-exist.png"),
                includeFileDropFallback: true,
                static _ => 49_201u,
                (IReadOnlyList<NativeClipboardFormats.NativePayload> _, out string? err, out int hr) =>
                {
                    writeCalls++;
                    err = null;
                    hr = 0;
                    return true;
                },
                out var missingError,
                out _);
            Assert(!missingOk && writeCalls == 0 && !string.IsNullOrWhiteSpace(missingError),
                "missing disk image must fail before opening or emptying the clipboard");

            var pngPath = Path.Combine(root, "source.png");
            var originalPng = MakePng(5, 3);
            File.WriteAllBytes(pngPath, originalPng);
            var capturedFormats = new List<(uint Id, int Len, byte[] Bytes)>();
            var pngOk = NativeClipboardFormats.TryWriteImageFileCore(
                pngPath,
                includeFileDropFallback: true,
                static _ => 49_201u,
                (IReadOnlyList<NativeClipboardFormats.NativePayload> payloads, out string? err, out int hr) =>
                {
                    capturedFormats.AddRange(payloads.Select(p => (p.FormatId, p.Data.Length, p.Data.ToArray())));
                    err = null;
                    hr = 0;
                    return true;
                },
                out var pngErr,
                out _);
            Assert(pngOk && pngErr is null, "PNG image file write must succeed");
            Assert(capturedFormats.Select(f => f.Id).Order().SequenceEqual(new uint[] { 8, 15, 17, 49_201 }),
                "image write with file drop fallback must emit canonical DIBV5, DIB, PNG and CF_HDROP");
            Assert(capturedFormats.Single(f => f.Id == 49_201).Bytes.SequenceEqual(originalPng),
                "PNG file write must reuse original PNG bytes verbatim");

            var bmpPath = Path.Combine(root, "source.bmp");
            using (var bmp = new Bitmap(4, 3, PixelFormat.Format32bppArgb))
            {
                bmp.Save(bmpPath, ImageFormat.Bmp);
            }
            capturedFormats.Clear();
            var bmpOk = NativeClipboardFormats.TryWriteImageFileCore(
                bmpPath,
                includeFileDropFallback: false,
                static _ => 49_201u,
                (IReadOnlyList<NativeClipboardFormats.NativePayload> payloads, out string? err, out int hr) =>
                {
                    capturedFormats.AddRange(payloads.Select(p => (p.FormatId, p.Data.Length, p.Data.ToArray())));
                    err = null;
                    hr = 0;
                    return true;
                },
                out var bmpErr,
                out _);
            Assert(bmpOk && bmpErr is null, "non-PNG disk image write must succeed");
            Assert(capturedFormats.Select(f => f.Id).Order().SequenceEqual(new uint[] { 8, 17, 49_201 }),
                "rich-editor image write without file-drop must omit CF_HDROP and emit canonical DIBV5/DIB/PNG");

            capturedFormats.Clear();
            var textOk = NativeClipboardFormats.TryWriteUnicodeTextCore(
                "hello",
                (IReadOnlyList<NativeClipboardFormats.NativePayload> payloads, out string? err, out int hr) =>
                {
                    capturedFormats.AddRange(payloads.Select(p => (p.FormatId, p.Data.Length, p.Data.ToArray())));
                    err = null;
                    hr = 0;
                    return true;
                },
                out _,
                out _);
            Assert(textOk && capturedFormats.Count == 1 && capturedFormats[0].Id == 13 &&
                NativeClipboardFormats.DecodeUnicodeText(capturedFormats[0].Bytes) == "hello",
                "Win32 text write must emit NUL-terminated CF_UNICODETEXT");

            capturedFormats.Clear();
            var fileOk = NativeClipboardFormats.TryWriteFileDropCore(
                [pngPath],
                static _ => 49_300u,
                (IReadOnlyList<NativeClipboardFormats.NativePayload> payloads, out string? err, out int hr) =>
                {
                    capturedFormats.AddRange(payloads.Select(p => (p.FormatId, p.Data.Length, p.Data.ToArray())));
                    err = null;
                    hr = 0;
                    return true;
                },
                out _,
                out _);
            Assert(fileOk && capturedFormats.Select(f => f.Id).Order().SequenceEqual(new uint[] { 15, 49_300 }) &&
                NativeClipboardFormats.DecodeFileDropPaths(capturedFormats.Single(f => f.Id == 15).Bytes)
                    .SequenceEqual(new[] { Path.GetFullPath(pngPath) }),
                "Win32 file drop write must emit CF_HDROP and Preferred DropEffect");
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
        return Task.CompletedTask;
    }

    public static async Task SuppressionNeverSwallowsLaterUserCopySequence()
    {
        uint sequence = 10;
        var reads = 0;
        var png = MakePng(6, 4);
        var events = Channel.CreateBounded<WindowsPlatformEvent>(8);
        var stagingRoot = Path.Combine(Environment.GetEnvironmentVariable("PI_SCRATCH_DIR") ?? Path.GetTempPath(),
            "clipboard-suppress-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(stagingRoot);
        using var staging = ClipboardStagingDirectory.Create(stagingRoot, Environment.ProcessId);
        try
        {
            WindowsPlatformAdapter.EventWindow? window = null;
            var content = new ClipboardContentOperations(
                (_, _) => sequence == 10
                    ? [new(49_201, "PNG", png, 0), new(49_202, "PixPinData", [1], 1)]
                    : [new(13, "", Encoding.Unicode.GetBytes("next user copy\0"), 0)],
                () => [],
                () => null,
                () => sequence == 10 ? null : "next user copy",
                ClipboardImageEncoding.SavePng,
                ClipboardNativeBuffers.WriteFile,
                (uint _, out string? error) => { error = null; return null; })
            {
                PersistImageFallback = _ => Path.Combine(stagingRoot, "fallback.png"),
                RewriteImage = (IntPtr _, IReadOnlyList<CapturedClipboardNativeFormat> formats, ReadOnlyMemory<byte> _,
                    string _, uint _, ClipboardNativeBuffers _, out IReadOnlyList<CapturedClipboardNativeFormat> rewritten,
                    out string? error, out int hresult) =>
                {
                    sequence = 11;
                    rewritten = formats;
                    error = null;
                    hresult = 0;
                    return true;
                }
            };
            window = new WindowsPlatformAdapter.EventWindow(
                events.Writer,
                NullPlatformLog.Instance,
                new ClipboardCaptureOperations(
                    () => 0,
                    () => sequence,
                    () => ClipboardStagingTests.Fixture.Source,
                    (src, seq) => { reads++; window!.ReadClipboardContent(src, seq); },
                    () => { },
                    () => { }),
                content,
                staging);
            try
            {
                // First capture is pure screenshot at seq=10; RewriteImage advances sequence to 11.
                window.DispatchClipboardMessage(UpdateMessage);
                await window.ClipboardPublication.WaitAsync(TimeSpan.FromSeconds(5));
                Assert(reads == 1, "initial pure-image capture must run once");

                // Simulate two WM_CLIPBOARDUPDATE echoes for sequence 11: both must be suppressed.
                window.DispatchClipboardMessage(UpdateMessage);
                window.DispatchClipboardMessage(UpdateMessage);
                Assert(reads == 1, $"both echoes for suppressed sequence 11 must be skipped (observed reads={reads})");

                // Now simulate a fresh rewrite (seq 20 -> 21), followed immediately by a real user copy (seq 25)
                // BEFORE any WM_CLIPBOARDUPDATE for 21 is delivered. Sequence 25 must NOT be swallowed.
                sequence = 20;
                content = content with { }; // seq 20 triggers rewrite via next capture below
                // Use seq=10 again to trigger rewrite -> seq=11, then jump straight to seq=25 before UpdateMessage.
                sequence = 10;
                window.DispatchClipboardMessage(UpdateMessage);
                await window.ClipboardPublication.WaitAsync(TimeSpan.FromSeconds(5));
                Assert(reads == 2, "second screenshot capture must run");
                sequence = 25;
                window.DispatchClipboardMessage(UpdateMessage);
                await window.ClipboardPublication.WaitAsync(TimeSpan.FromSeconds(5));
                Assert(reads == 3, $"user copy at newer sequence 25 must never be swallowed by stale suppression (observed reads={reads})");
            }
            finally
            {
                window.StopClipboardCapture();
                await window.ClipboardPublication.WaitAsync(TimeSpan.FromSeconds(5));
            }
        }
        finally
        {
            Directory.Delete(stagingRoot, recursive: true);
        }
    }

    public static async Task SequenceChangedMidReadSchedulesBoundedRetry()
    {
        uint sequence = 10;
        var timerStarts = 0;
        var attempts = 0;
        var events = Channel.CreateBounded<WindowsPlatformEvent>(8);
        var stagingRoot = Path.Combine(Environment.GetEnvironmentVariable("PI_SCRATCH_DIR") ?? Path.GetTempPath(),
            "clipboard-retry-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(stagingRoot);
        using var staging = ClipboardStagingDirectory.Create(stagingRoot, Environment.ProcessId);
        try
        {
            WindowsPlatformAdapter.EventWindow? window = null;
            var content = new ClipboardContentOperations(
                (_, _) => [],
                () => [],
                () => null,
                () =>
                {
                    attempts++;
                    if (attempts == 1)
                    {
                        sequence = 11;
                        return "torn text";
                    }
                    return "settled text";
                },
                ClipboardImageEncoding.SavePng,
                ClipboardNativeBuffers.WriteFile,
                (uint _, out string? error) => { error = null; return null; });
            window = new WindowsPlatformAdapter.EventWindow(
                events.Writer,
                NullPlatformLog.Instance,
                new ClipboardCaptureOperations(
                    () => 0,
                    () => sequence,
                    () => ClipboardStagingTests.Fixture.Source,
                    (src, seq) => window!.ReadClipboardContent(src, seq),
                    () => { },
                    () => { timerStarts++; }),
                content,
                staging);
            try
            {
                window.DispatchClipboardMessage(UpdateMessage);
                Assert(timerStarts == 1, $"sequence change mid-read must arm bounded retry (observed timerStarts={timerStarts})");
                Assert(!events.Reader.TryRead(out _), "torn snapshot must not publish");

                window.DispatchClipboardMessage(TimerMessage, RetryTimer);
                await window.ClipboardPublication.WaitAsync(TimeSpan.FromSeconds(5));
                Assert(events.Reader.TryRead(out var item) && item is ClipboardCapturedEvent { Text: "settled text" },
                    "retry after mid-read sequence change must capture settled clipboard content");
            }
            finally
            {
                window.StopClipboardCapture();
                await window.ClipboardPublication.WaitAsync(TimeSpan.FromSeconds(5));
            }
        }
        finally
        {
            Directory.Delete(stagingRoot, recursive: true);
        }
    }

    public static Task NoContentSkipRecordsSafeDiagnosticMetadata()
    {
        var log = new RecordingLog();
        using var fixture = new ClipboardStagingTests.Fixture(
            content => content with
            {
                Formats = (_, _) => [new(49_900, "CustomAppFormat", [1, 2, 3], 0)],
                Files = () => [],
                Image = () => null,
                Text = () => "   "
            },
            log: log,
            sequence: () => 42u);
        fixture.Capture(sequenceBefore: 42);
        var skipped = log.Entries.Single(entry =>
            entry.Name == "clipboard.capture_skipped" &&
            Equals(entry.Fields.GetValueOrDefault("reason"), "no_content"));
        Assert(Equals(skipped.Fields.GetValueOrDefault("sequence_before"), 42u),
            "no_content skip must record sequence_before");
        Assert(Equals(skipped.Fields.GetValueOrDefault("source_process_name"), "fixture"),
            "no_content skip must record source_process_name");
        Assert(skipped.Fields.ContainsKey("format_ids"),
            "no_content skip must record numeric format_ids without payload");
        return Task.CompletedTask;
    }

    private static byte[] MakePng(int width, int height)
    {
        using var bitmap = new Bitmap(width, height, PixelFormat.Format32bppArgb);
        using var stream = new MemoryStream();
        bitmap.Save(stream, ImageFormat.Png);
        return stream.ToArray();
    }

    private static void Assert(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }
}
