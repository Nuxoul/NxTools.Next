using System.Buffers.Binary;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using NxTools.PlatformHost.Windows;

namespace NxTools.PlatformHost.Tests;

internal static class ClipboardImageAllocationTests
{
    private static ClipboardCaptureLimits Limits => new(8 * 1024 * 1024,
        ClipboardCaptureLimits.MinImageBytes, ClipboardCaptureLimits.MinImagePixels);

    public static async Task NativePngCapture()
    {
        var png = Png(17, 9);
        foreach (var formatName in new[] { "PNG", "image/png", "png" })
        {
            var reads = 0;
            var encodes = 0;
            using var fixture = new ClipboardStagingTests.Fixture(content => content with
            {
                Formats = (_, _) => [new(49_201, formatName, png, 0)],
                Image = () => { reads++; return new Bitmap(2, 2); },
                SaveImage = (image, path, maximum) => { encodes++; ClipboardImageEncoding.SavePng(image, path, maximum); }
            });
            fixture.Capture();
            await Drain(fixture);
            var capture = Take(fixture);
            Assert(reads == 0 && encodes == 0, "valid native PNG bypasses clipboard bitmap acquisition and PNG encoding");
            Assert(capture.Image is { Width: 17, Height: 9 }, "PNG dimensions come from the captured representation");
            Assert(File.ReadAllBytes(capture.Image!.StagingPath).SequenceEqual(png), "history keeps the source PNG bytes verbatim");
            Assert(File.ReadAllBytes(capture.NativeFormats!.Single().DataPath).SequenceEqual(png), "native format publication preserves its independent payload");
            WindowsPlatformAdapter.CleanupClipboardCapturedStaging(capture);
            Assert(!fixture.PayloadFiles().Any(), "consumer retirement releases PNG and native-format staging");
        }
    }

    public static async Task NativePngCompatibilityRewrite()
    {
        var png = Png(17, 9);
        foreach (var marker in new[] { "PixPinData", "HTML Format" })
        {
            FileStream? heldPng = null;
            var fallbackPath = "";
            var rewriteCalls = 0;
            ReadOnlyMemory<byte> canonicalV5 = default;
            using var fixture = new ClipboardStagingTests.Fixture(content => content with
            {
                Formats = (_, _) => [new(49_201, "PNG", png, 0), new(49_202, marker, [1, 2], 1)],
                Text = () => null,
                Image = () => throw new InvalidOperationException("native PNG must not acquire another bitmap"),
                WriteFormat = (path, bytes) =>
                {
                    File.WriteAllBytes(path, bytes.ToArray());
                    if (Path.GetExtension(path) == ".png")
                        heldPng = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.None);
                },
                PersistImageFallback = _ => { File.WriteAllBytes(fallbackPath, png); return fallbackPath; },
                RewriteImage = (IntPtr owner, IReadOnlyList<CapturedClipboardNativeFormat> formats, ReadOnlyMemory<byte> data,
                    string path, uint sequence, ClipboardNativeBuffers buffers, out IReadOnlyList<CapturedClipboardNativeFormat> rewrittenFormats,
                    out string? error, out int hresult) =>
                {
                    rewriteCalls++;
                    Assert(MemoryMarshal.TryGetArray(data, out var reused) && ReferenceEquals(reused.Array, png) &&
                        sequence == 1 && path == fallbackPath,
                        "actual pure-image compatibility branch reuses the captured array and original sequence");
                    Assert(ClipboardImageCompatibility.RequiresCanonicalRewrite(true, false, 0, formats),
                        "private screenshot and browser metadata retain canonical rewrite admission");
                    Assert(ClipboardImageCompatibility.TryCreateCanonicalBitmapFormats(data, buffers, out var v5, out var dib),
                        "canonical conversion accepts the reused PNG while its staging file is exclusively held");
                    Assert(ClipboardNativeBuffers.IsNative(v5) && ClipboardNativeBuffers.IsNative(dib),
                        "canonical bitmaps are allocated in the capture-owned native buffers");
                    canonicalV5 = v5;
                    var canonical = formats.ToList();
                    ClipboardImageCompatibility.ReplaceWithCanonicalImageFormats(canonical, 49_201, data, path, v5, dib);
                    rewrittenFormats = canonical;
                    error = null;
                    hresult = 0;
                    return true;
                }
            });
            fallbackPath = Path.Combine(fixture.Root, "direct-paste.png");
            try { fixture.Capture(); }
            finally { heldPng?.Dispose(); }
            await Drain(fixture);
            var capture = Take(fixture);
            Assert(rewriteCalls == 1 && capture.Text is null && capture.Image is { Width: 17, Height: 9 },
                "pure-image capture reaches the compatibility writer exactly once");
            Assert(capture.NativeFormats!.Select(format => format.FormatId).Order().SequenceEqual(new uint[] { 8, 15, 17, 49_201 }),
                "compatibility publication retains PNG/DIB/DIBV5/file fallback and strips source-private metadata");
            Assert(File.ReadAllBytes(capture.NativeFormats!.Single(format => format.FormatId == 17).DataPath).Length == 124 + 17 * 9 * 4,
                "staged DIBV5 carries the complete native canonical payload");
            Assert(Released(canonicalV5), "publication retirement releases the native canonical bitmaps");
            Assert(File.ReadAllBytes(capture.Image!.StagingPath).SequenceEqual(png), "compatibility rewrite preserves original history PNG");
            WindowsPlatformAdapter.CleanupClipboardCapturedStaging(capture);
            Assert(!fixture.PayloadFiles().Any() && File.Exists(fallbackPath), "capture cleanup does not retire the separate direct-paste fallback");
        }
    }

    public static async Task NativePngFallback()
    {
        var png = Png(17, 9);
        using var bitmap = new Bitmap(2, 2);
        using var jpeg = new MemoryStream();
        bitmap.Save(jpeg, ImageFormat.Jpeg);
        foreach (var invalid in new[] { Array.Empty<byte>(), new byte[] { 137, 80, 78, 71 }, png[..33], jpeg.ToArray() })
        {
            var reads = 0;
            var encodes = 0;
            using var fixture = new ClipboardStagingTests.Fixture(content => content with
            {
                Formats = (_, _) => [new(49_201, "PNG", invalid, 0)],
                Image = () => { reads++; return new Bitmap(3, 2); },
                SaveImage = (image, path, maximum) => { encodes++; ClipboardImageEncoding.SavePng(image, path, maximum); }
            });
            fixture.Capture();
            await Drain(fixture);
            var capture = Take(fixture);
            Assert(reads == 1 && encodes == 1 && capture.Image is { Width: 3, Height: 2 },
                "missing, corrupt or mislabeled PNG falls back to the original native bitmap path");
            using (var decoded = new Bitmap(capture.Image!.StagingPath))
                Assert(decoded.Size == new Size(3, 2), "fallback stages a valid PNG rather than the invalid source bytes");
            WindowsPlatformAdapter.CleanupClipboardCapturedStaging(capture);
            Assert(!fixture.PayloadFiles().Any(), "fallback has no abandoned staging files");
        }
    }

    public static async Task NativePngBudgets()
    {
        foreach (var (png, accepted) in new[] { (Png(1001, 1000), false), (NoisePng(), false), (Png(1000, 1000), true) })
        {
            var reads = 0;
            var encodes = 0;
            using var fixture = new ClipboardStagingTests.Fixture(content => content with
            {
                Formats = (_, _) => [new(49_201, "PNG", png, 0)],
                Image = () => { reads++; return new Bitmap(2, 2); },
                SaveImage = (image, path, maximum) => { encodes++; ClipboardImageEncoding.SavePng(image, path, maximum); }
            }, limits: Limits);
            fixture.Capture();
            await Drain(fixture);
            var capture = Take(fixture);
            Assert(reads == 0 && encodes == 0, "native PNG budget handling never materializes or encodes a fallback bitmap");
            Assert((capture.Image is not null) == accepted && capture.Text == "fixture", "native PNG pixel boundary is exact and independent text survives rejection");
            if (accepted)
                Assert(capture.Image is { Width: 1000, Height: 1000 }, "exact pixel budget preserves source dimensions");
            else
                Assert(!fixture.PayloadFiles().Any(path => Path.GetExtension(path) == ".png"), "rejected native PNG never creates an image staging file");
            WindowsPlatformAdapter.CleanupClipboardCapturedStaging(capture);
        }
    }

    public static async Task NativePngEncodedBoundary()
    {
        var png = NoisePng();
        Assert((ulong)png.Length > ClipboardCaptureLimits.MinImageBytes, "boundary fixture uses a supported encoded-byte budget");
        foreach (var accepted in new[] { true, false })
        {
            using var fixture = new ClipboardStagingTests.Fixture(content => content with
            {
                Formats = (_, _) => [new(49_201, "PNG", png, 0)],
                Image = () => throw new InvalidOperationException("native PNG must not acquire another bitmap")
            }, limits: Limits with { MaxImageBytes = (ulong)png.Length - (accepted ? 0UL : 1UL) });
            fixture.Capture();
            await Drain(fixture);
            var capture = Take(fixture);
            Assert((capture.Image is not null) == accepted, "exact encoded-byte budget accepts, one byte short rejects without truncation");
            if (accepted)
                Assert(File.ReadAllBytes(capture.Image!.StagingPath).SequenceEqual(png), "exact boundary preserves every source byte");
            WindowsPlatformAdapter.CleanupClipboardCapturedStaging(capture);
            Assert(!fixture.PayloadFiles().Any(), "boundary acceptance and rejection release owned staging");
        }
    }

    public static async Task NativePngFailureCleanup()
    {
        var png = Png(17, 9);
        foreach (var failure in new[] { "write", "text", "queue" })
        {
            using var fixture = new ClipboardStagingTests.Fixture(content => content with
            {
                Formats = (_, _) => [new(49_201, "PNG", png, 0)],
                Text = () => failure == "text" ? throw new IOException("fixture post-PNG read failure") : "fixture",
                WriteFormat = (path, bytes) =>
                {
                    if (failure == "write" && Path.GetExtension(path) == ".png")
                    {
                        File.WriteAllBytes(path, bytes[..2].ToArray());
                        throw new IOException("fixture partial PNG write");
                    }
                    File.WriteAllBytes(path, bytes.ToArray());
                }
            });
            if (failure == "queue")
                fixture.Events.Writer.TryWrite(new ClipboardCapturedEvent("occupied", null, [], null,
                    ClipboardStagingTests.Fixture.Source, 1, []));
            var failed = false;
            try { fixture.Capture(); }
            catch (IOException) { failed = true; }
            await Drain(fixture);
            Assert(failed == (failure != "queue"), "file/read failures reach the original capture boundary");
            Assert(!fixture.PayloadFiles().Any(), "partial PNG, later read failure and full event queue release all capture-owned files");
            if (failure == "queue")
                Assert(fixture.Events.Reader.TryRead(out var item) && item is ClipboardCapturedEvent { Text: "occupied" }, "rejected capture leaves the earlier event unchanged");
            else
                Assert(!fixture.Events.Reader.TryRead(out _), "failed capture never publishes");
        }
    }

    public static async Task NativePngRetirement()
    {
        var png = Png(17, 9);
        foreach (var transition in new[] { "pause_resume", "stop" })
        {
            using var entered = new ManualResetEventSlim();
            using var release = new ManualResetEventSlim();
            using var fixture = new ClipboardStagingTests.Fixture(content => content with
            {
                Formats = (_, _) => [new(49_201, "PNG", png, 0)],
                Image = () => throw new InvalidOperationException("native PNG must not acquire another bitmap"),
                WriteFormat = (path, bytes) =>
                {
                    if (Path.GetExtension(path) == ".bin")
                    {
                        entered.Set();
                        if (!release.Wait(TimeSpan.FromSeconds(5))) throw new TimeoutException("fixture tail release");
                    }
                    File.WriteAllBytes(path, bytes.ToArray());
                }
            });
            try
            {
                fixture.Capture();
                Assert(entered.Wait(TimeSpan.FromSeconds(5)), "native PNG capture reaches the original publication tail");
                if (transition == "stop") fixture.Window.StopClipboardCapture();
                else
                {
                    var paused = fixture.Window.EnqueueClipboardPause(new(true), Guid.NewGuid(), default);
                    fixture.Window.DispatchClipboardMessage(0x8010);
                    Assert((await paused).Success, "pause applies through the original event owner");
                    var resumed = fixture.Window.EnqueueClipboardPause(new(false), Guid.NewGuid(), default);
                    fixture.Window.DispatchClipboardMessage(0x8010);
                    Assert((await resumed).Success, "resume applies without reviving an old capture epoch");
                }
            }
            finally { release.Set(); }
            await Drain(fixture);
            Assert(!fixture.Events.Reader.TryRead(out _), "pause/resume or stop cannot publish retired native PNG work");
            Assert(!fixture.PayloadFiles().Any(), "retired native PNG and format payload files are released");
        }
    }

    public static Task CanonicalPixels()
    {
        using var source = new Bitmap(3, 2, PixelFormat.Format32bppArgb);
        var colors = new[] { Color.Red, Color.Green, Color.Blue, Color.FromArgb(128, 64, 128, 192), Color.Transparent, Color.White };
        for (var index = 0; index < colors.Length; index++) source.SetPixel(index % 3, index / 3, colors[index]);
        using var stream = new MemoryStream();
        source.Save(stream, ImageFormat.Png);
        using var buffers = new ClipboardNativeBuffers();
        Assert(ClipboardImageCompatibility.TryCreateCanonicalBitmapFormats(stream.ToArray(), buffers, out var v5, out var dib), "canonical conversion succeeds");
        Assert(v5.Length == 148 && dib.Length == 64, "canonical buffers keep their exact 124/40-byte headers");
        Assert(v5.Span[124..].SequenceEqual(dib.Span[40..]), "DIB and DIBV5 carry identical top-down BGRA pixels");
        using var expected = new Bitmap(3, 2, PixelFormat.Format32bppArgb);
        using (var graphics = Graphics.FromImage(expected)) graphics.DrawImageUnscaled(source, 0, 0);
        for (var index = 0; index < colors.Length; index++)
        {
            var color = expected.GetPixel(index % 3, index / 3);
            Assert(dib.Span.Slice(40 + index * 4, 4).SequenceEqual(new byte[] { color.B, color.G, color.R, color.A }),
                "every row preserves channel order, alpha and original GDI+ normalization");
        }
        Assert(BinaryPrimitives.ReadInt32LittleEndian(dib.Span[8..]) == -2 &&
            BinaryPrimitives.ReadInt32LittleEndian(v5.Span[8..]) == -2, "both headers remain top-down");
        Assert(BinaryPrimitives.ReadUInt32LittleEndian(v5.Span[40..]) == 0x00FF0000 &&
            BinaryPrimitives.ReadUInt32LittleEndian(v5.Span[52..]) == 0xFF000000, "DIBV5 keeps its RGB/alpha masks");
        Assert(dib.Span[24..40].IndexOfAnyExcept((byte)0) < 0 && v5.Span[24..40].IndexOfAnyExcept((byte)0) < 0 &&
            v5.Span[60..108].IndexOfAnyExcept((byte)0) < 0 && v5.Span[112..124].IndexOfAnyExcept((byte)0) < 0,
            "uninitialized native header fields are cleared to the zero values Windows expects");
        return Task.CompletedTask;
    }

    public static Task CanonicalAllocation()
    {
        using var buffers = new ClipboardNativeBuffers();
        var warmup = Png(2, 2);
        Assert(ClipboardImageCompatibility.TryCreateCanonicalBitmapFormats(warmup, buffers, out _, out _), "warm up the actual codec/conversion boundary");
        var png = Png(1024, 1024);
        const int pixelBytes = 1024 * 1024 * 4;
        var before = GC.GetAllocatedBytesForCurrentThread();
        var converted = ClipboardImageCompatibility.TryCreateCanonicalBitmapFormats(png, buffers, out var v5, out var dib);
        var allocated = GC.GetAllocatedBytesForCurrentThread() - before;
        Console.WriteLine($"Canonical bitmap managed allocation: {allocated} bytes; native output pixels: {2L * pixelBytes} bytes.");
        Assert(converted && v5.Length == pixelBytes + 124 && dib.Length == pixelBytes + 40, "allocation measurement includes both complete canonical outputs");
        Assert(ClipboardNativeBuffers.IsNative(v5) && ClipboardNativeBuffers.IsNative(dib), "canonical outputs live outside the managed heap");
        Assert(allocated < 64 * 1024, "canonical conversion must not allocate any large-object-heap array");
        buffers.Dispose();
        Assert(Released(v5) && Released(dib), "owner disposal frees both canonical buffers");
        return Task.CompletedTask;
    }

    public static async Task NativePayloadLifetime()
    {
        var expected = new byte[256 * 1024];
        new Random(23).NextBytes(expected);
        foreach (var mode in new[] { "accepted", "full", "stop", "read_failure" })
        {
            ReadOnlyMemory<byte> snapshot = default;
            using var entered = new ManualResetEventSlim();
            using var release = new ManualResetEventSlim(mode != "stop");
            using var fixture = new ClipboardStagingTests.Fixture(content => content with
            {
                Formats = (_, buffers) =>
                {
                    var owned = buffers.Allocate(expected.Length);
                    expected.CopyTo(owned.Span);
                    snapshot = owned;
                    return [new(0xC001, "fixture.bytes", owned, 0)];
                },
                Text = () => mode == "read_failure" ? throw new IOException("fixture post-snapshot read failure") : "fixture",
                WriteFormat = (path, bytes) =>
                {
                    entered.Set();
                    if (!release.Wait(TimeSpan.FromSeconds(5))) throw new TimeoutException("fixture tail release");
                    ClipboardNativeBuffers.WriteFile(path, bytes);
                }
            });
            if (mode == "full")
                fixture.Events.Writer.TryWrite(new ClipboardCapturedEvent("occupied", null, [], null,
                    ClipboardStagingTests.Fixture.Source, 1, []));
            var failed = false;
            try
            {
                try { fixture.Capture(); }
                catch (IOException) { failed = true; }
                Assert(failed == (mode == "read_failure"), "only the injected read failure reaches the capture boundary");
                Assert(ClipboardNativeBuffers.IsNative(snapshot), "snapshot bytes are copied into capture-owned native memory");
                if (mode == "stop")
                {
                    Assert(entered.Wait(TimeSpan.FromSeconds(5)), "native snapshot reaches the original publication tail");
                    Assert(!Released(snapshot), "pending publication keeps its native snapshot alive");
                    fixture.Window.StopClipboardCapture();
                }
            }
            finally { release.Set(); }
            await Drain(fixture);
            Assert(Released(snapshot), "every capture outcome frees its native snapshot after retirement");
            if (mode == "accepted")
            {
                var capture = Take(fixture);
                Assert(File.ReadAllBytes(capture.NativeFormats!.Single().DataPath).SequenceEqual(expected),
                    "staged native format carries the complete snapshot bytes");
                WindowsPlatformAdapter.CleanupClipboardCapturedStaging(capture);
            }
            else if (mode == "full")
                Assert(fixture.Events.Reader.TryRead(out var item) && item is ClipboardCapturedEvent { Text: "occupied" },
                    "rejected publication leaves the earlier event unchanged");
            else
                Assert(!fixture.Events.Reader.TryRead(out _), "retired or failed capture never publishes");
            Assert(!fixture.PayloadFiles().Any(), "every outcome releases owned staging files");
        }
    }

    private static bool Released(ReadOnlyMemory<byte> data)
    {
        try { return data.Span.Length < 0; }
        catch (ObjectDisposedException) { return true; }
    }

    private static byte[] Png(int width, int height)
    {
        using var image = new Bitmap(width, height, PixelFormat.Format32bppArgb);
        using var stream = new MemoryStream();
        image.Save(stream, ImageFormat.Png);
        return stream.ToArray();
    }

    private static byte[] NoisePng()
    {
        using var image = new Bitmap(640, 640, PixelFormat.Format32bppArgb);
        var pixels = new byte[640 * 640 * 4];
        new Random(17).NextBytes(pixels);
        for (var index = 3; index < pixels.Length; index += 4) pixels[index] = 255;
        var bits = image.LockBits(new Rectangle(0, 0, 640, 640), ImageLockMode.WriteOnly, PixelFormat.Format32bppArgb);
        try { Marshal.Copy(pixels, 0, bits.Scan0, pixels.Length); }
        finally { image.UnlockBits(bits); }
        using var stream = new MemoryStream();
        image.Save(stream, ImageFormat.Png);
        return stream.ToArray();
    }

    private static Task Drain(ClipboardStagingTests.Fixture fixture) => fixture.Window.ClipboardPublication.WaitAsync(TimeSpan.FromSeconds(5));

    private static ClipboardCapturedEvent Take(ClipboardStagingTests.Fixture fixture)
    {
        Assert(fixture.Events.Reader.TryRead(out var item) && item is ClipboardCapturedEvent, "capture reaches the original event queue");
        return (ClipboardCapturedEvent)item!;
    }

    private static void Assert(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }
}
