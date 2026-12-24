using System.Buffers.Binary;
using System.ComponentModel;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows;

internal sealed record CapturedClipboardNativeFormat(
    uint FormatId,
    string FormatName,
    ReadOnlyMemory<byte> Data,
    uint SortOrder)
{
    internal CapturedClipboardNativeFormat(uint formatId, string formatName, byte[] data, uint sortOrder)
        : this(formatId, formatName, (ReadOnlyMemory<byte>)data, sortOrder) { }
}

internal sealed record ClipboardNativeCaptureResult(
    IReadOnlyList<CapturedClipboardNativeFormat> Formats,
    string? PrivacyExclusionRule,
    bool HasAtomicSnapshot = false,
    string? AtomicText = null,
    string[]? AtomicPaths = null,
    IReadOnlyList<uint>? EnumeratedFormatIds = null,
    bool HasNativeImageFormat = false,
    ulong? AtomicTextOverLimitBytes = null)
{
    internal bool IsPrivacyExcluded => !string.IsNullOrEmpty(PrivacyExclusionRule);

    internal static ClipboardNativeCaptureResult Allowed(
        IReadOnlyList<CapturedClipboardNativeFormat> formats,
        bool hasAtomicSnapshot = false,
        string? atomicText = null,
        string[]? atomicPaths = null,
        IReadOnlyList<uint>? enumeratedFormatIds = null,
        bool hasNativeImageFormat = false,
        ulong? atomicTextOverLimitBytes = null) =>
        new(
            formats,
            null,
            hasAtomicSnapshot,
            atomicText,
            atomicPaths,
            enumeratedFormatIds,
            hasNativeImageFormat,
            atomicTextOverLimitBytes);

    internal static ClipboardNativeCaptureResult Excluded(string rule) =>
        new(Array.Empty<CapturedClipboardNativeFormat>(), rule);
}

internal static class NativeClipboardFormats
{
    private const uint CfText = 1;
    private const uint CfBitmap = 2;
    private const uint CfOemText = 7;
    private const uint CfDib = 8;
    private const uint CfUnicodeText = 13;
    private const uint CfHdrop = 15;
    private const uint CfDibV5 = 17;
    private const ulong MaxFormatBytes = 8 * 1024 * 1024;
    private const ulong MaxCaptureBytes = 32 * 1024 * 1024;
    private const int MaxFormatCount = 64;
    private const int MaxPrivacyScanFormatCount = 512;
    private const int MaxFileDropPaths = 1024;
    private const uint GmemMoveable = 0x0002;
    private static ReadOnlySpan<byte> PngSignature => [137, 80, 78, 71, 13, 10, 26, 10];

    internal const string ExcludeFromMonitorFormatName = "ExcludeClipboardContentFromMonitorProcessing";
    internal const string ClipboardViewerIgnoreFormatName = "Clipboard Viewer Ignore";
    internal const string CanIncludeInClipboardHistoryFormatName = "CanIncludeInClipboardHistory";

    public static IReadOnlyList<CapturedClipboardNativeFormat> Capture(IntPtr owner, ClipboardNativeBuffers buffers) =>
        CaptureWithPrivacyCheck(owner, buffers).Formats;

    public static ClipboardNativeCaptureResult CaptureWithPrivacyCheck(IntPtr owner, ClipboardNativeBuffers buffers) =>
        CaptureWithPrivacyCheck(owner, buffers, ClipboardCaptureLimits.Default.MaxTextBytes);

    public static ClipboardNativeCaptureResult CaptureWithPrivacyCheck(
        IntPtr owner,
        ClipboardNativeBuffers buffers,
        ulong maxTextBytes) =>
        CaptureCore(
            () => OpenClipboard(owner),
            () => { _ = CloseClipboard(); },
            static () => Marshal.GetHRForLastWin32Error(),
            EnumClipboardFormats,
            GetFormatName,
            ReadDwordBytes,
            (format, maxBytes) => TryCopyNativeFormat(format, maxBytes, buffers),
            extractAtomicContent: true,
            readOversizedUnicodeText: () => TryReadOpenClipboardUnicodeText(maxTextBytes));

    internal static ClipboardNativeCaptureResult CaptureCore(
        Func<bool> openClipboard,
        Action closeClipboard,
        Func<int> getLastHr,
        Func<uint, uint> enumClipboardFormats,
        Func<uint, string> getFormatName,
        Func<uint, byte[]?> readPrivacyDword,
        Func<uint, ulong, ReadOnlyMemory<byte>?> readFormatPayload,
        bool extractAtomicContent = false,
        Func<(string? Text, ulong? OverLimitBytes)>? readOversizedUnicodeText = null)
    {
        if (!openClipboard())
        {
            throw new ExternalException(
                "Could not open the Windows clipboard for native format capture.",
                getLastHr());
        }

        try
        {
            var enumerated = new List<(uint FormatId, string FormatName)>();
            uint format = 0;
            while (enumerated.Count < MaxPrivacyScanFormatCount &&
                   (format = enumClipboardFormats(format)) != 0)
            {
                var formatName = format >= 0xC000 ? getFormatName(format) : string.Empty;
                enumerated.Add((format, formatName));
            }

            var exclusionRule = EvaluatePrivacyExclusion(enumerated, readPrivacyDword);
            if (exclusionRule is not null)
            {
                return ClipboardNativeCaptureResult.Excluded(exclusionRule);
            }

            var captured = new List<CapturedClipboardNativeFormat>();
            ulong totalBytes = 0;
            foreach (var (formatId, formatName) in enumerated)
            {
                if (captured.Count >= MaxFormatCount)
                {
                    break;
                }
                if (ShouldSkip(formatId, formatName))
                {
                    continue;
                }
                var remainingBytes = MaxCaptureBytes - totalBytes;
                var maxAllowed = Math.Min(MaxFormatBytes, remainingBytes);
                if (maxAllowed == 0)
                {
                    continue;
                }
                var data = readFormatPayload(formatId, maxAllowed);
                if (data is null || data.Value.IsEmpty)
                {
                    continue;
                }
                var size = (ulong)data.Value.Length;
                if (size > MaxFormatBytes || totalBytes + size > MaxCaptureBytes)
                {
                    continue;
                }
                captured.Add(new CapturedClipboardNativeFormat(
                    formatId,
                    formatName,
                    data.Value,
                    checked((uint)captured.Count)));
                totalBytes += size;
            }

            var enumeratedIds = enumerated.Select(static entry => entry.FormatId).ToArray();
            var hasNativeImageFormat = enumerated.Any(static entry =>
                entry.FormatId is CfBitmap or CfDib or CfDibV5 ||
                entry.FormatName.Equals("PNG", StringComparison.OrdinalIgnoreCase) ||
                entry.FormatName.Equals("image/png", StringComparison.OrdinalIgnoreCase));

            if (!extractAtomicContent)
            {
                return ClipboardNativeCaptureResult.Allowed(
                    captured,
                    hasAtomicSnapshot: false,
                    enumeratedFormatIds: enumeratedIds,
                    hasNativeImageFormat: hasNativeImageFormat);
            }

            var atomicPaths = ExtractFileDropPaths(captured);
            string? atomicText = null;
            ulong? overLimitBytes = null;
            if (TryExtractCapturedText(captured, out var capturedText))
            {
                atomicText = capturedText;
            }
            else if (readOversizedUnicodeText is not null &&
                     enumerated.Any(static entry => entry.FormatId == CfUnicodeText))
            {
                (atomicText, overLimitBytes) = readOversizedUnicodeText();
            }

            return ClipboardNativeCaptureResult.Allowed(
                captured,
                hasAtomicSnapshot: true,
                atomicText: atomicText,
                atomicPaths: atomicPaths,
                enumeratedFormatIds: enumeratedIds,
                hasNativeImageFormat: hasNativeImageFormat,
                atomicTextOverLimitBytes: overLimitBytes);
        }
        finally
        {
            closeClipboard();
        }
    }

    internal static string[] ExtractFileDropPaths(IReadOnlyList<CapturedClipboardNativeFormat> captured)
    {
        foreach (var format in captured)
        {
            if (format.FormatId != CfHdrop || format.Data.IsEmpty)
            {
                continue;
            }
            return DecodeFileDropPaths(format.Data.Span);
        }
        return [];
    }

    internal static string[] DecodeFileDropPaths(ReadOnlySpan<byte> data)
    {
        if (data.Length < 22)
        {
            return [];
        }
        var offset = BinaryPrimitives.ReadUInt32LittleEndian(data);
        var wide = BinaryPrimitives.ReadInt32LittleEndian(data.Slice(16, 4));
        if (offset < 20 || offset >= (uint)data.Length || wide is not (0 or 1))
        {
            return [];
        }

        var results = new List<string>();
        var position = (int)offset;
        if (wide == 1)
        {
            if ((position & 1) != 0)
            {
                return [];
            }
            while (position + 2 <= data.Length && results.Count < MaxFileDropPaths)
            {
                var start = position;
                while (position + 2 <= data.Length &&
                       BinaryPrimitives.ReadUInt16LittleEndian(data.Slice(position, 2)) != 0)
                {
                    position += 2;
                }
                if (position == start)
                {
                    break;
                }
                if (position + 2 > data.Length)
                {
                    break;
                }
                var path = Encoding.Unicode.GetString(data.Slice(start, position - start));
                if (!string.IsNullOrWhiteSpace(path))
                {
                    results.Add(path);
                }
                position += 2;
            }
        }
        else
        {
            while (position < data.Length && results.Count < MaxFileDropPaths)
            {
                var start = position;
                while (position < data.Length && data[position] != 0)
                {
                    position++;
                }
                if (position == start)
                {
                    break;
                }
                var path = Encoding.Default.GetString(data.Slice(start, position - start));
                if (!string.IsNullOrWhiteSpace(path))
                {
                    results.Add(path);
                }
                if (position >= data.Length)
                {
                    break;
                }
                position++;
            }
        }
        return results.ToArray();
    }

    internal static bool TryExtractCapturedText(
        IReadOnlyList<CapturedClipboardNativeFormat> captured,
        out string? text)
    {
        foreach (var format in captured)
        {
            if (format.FormatId == CfUnicodeText && !format.Data.IsEmpty)
            {
                text = DecodeUnicodeText(format.Data.Span);
                return true;
            }
        }
        foreach (var format in captured)
        {
            if (format.FormatId == CfText && !format.Data.IsEmpty)
            {
                text = DecodeAnsiText(format.Data.Span);
                return true;
            }
        }
        foreach (var format in captured)
        {
            if (format.FormatId == CfOemText && !format.Data.IsEmpty)
            {
                text = DecodeAnsiText(format.Data.Span);
                return true;
            }
        }
        text = null;
        return false;
    }

    internal static string DecodeUnicodeText(ReadOnlySpan<byte> data)
    {
        var byteLength = data.Length & ~1;
        var terminator = -1;
        for (var offset = 0; offset + 2 <= byteLength; offset += 2)
        {
            if (data[offset] == 0 && data[offset + 1] == 0)
            {
                terminator = offset;
                break;
            }
        }
        var slice = terminator >= 0 ? data[..terminator] : data[..byteLength];
        return slice.IsEmpty ? string.Empty : Encoding.Unicode.GetString(slice);
    }

    private static string DecodeAnsiText(ReadOnlySpan<byte> data)
    {
        var terminator = data.IndexOf((byte)0);
        var slice = terminator >= 0 ? data[..terminator] : data;
        return slice.IsEmpty ? string.Empty : Encoding.Default.GetString(slice);
    }

    private static (string? Text, ulong? OverLimitBytes) TryReadOpenClipboardUnicodeText(ulong maxTextBytes)
    {
        var handle = GetClipboardData(CfUnicodeText);
        if (handle == IntPtr.Zero)
        {
            return (null, null);
        }
        var size = GlobalSize(handle).ToUInt64();
        if (size < 2)
        {
            return (null, null);
        }
        // Any valid UTF-16LE string whose UTF-8 encoding is <= maxTextBytes uses at most
        // 2 * maxTextBytes + 2 bytes in UTF-16LE (ASCII is 2:1, CJK is 2:3).
        var maxUtf16Bytes = maxTextBytes <= (ulong.MaxValue - 2) / 2
            ? maxTextBytes * 2 + 2
            : ulong.MaxValue;
        var pointer = GlobalLock(handle);
        if (pointer == IntPtr.Zero)
        {
            return (null, null);
        }
        try
        {
            if (size > maxUtf16Bytes)
            {
                // Estimate UTF-8 byte count without copying an unbounded buffer into managed memory.
                return (null, size / 2);
            }
            var raw = Marshal.PtrToStringUni(pointer);
            if (raw is null)
            {
                return (null, null);
            }
            var utf8Bytes = (ulong)Encoding.UTF8.GetByteCount(raw);
            return utf8Bytes > maxTextBytes ? (null, utf8Bytes) : (raw, null);
        }
        finally
        {
            _ = GlobalUnlock(handle);
        }
    }

    internal static string? EvaluatePrivacyExclusion(
        IEnumerable<(uint FormatId, string FormatName)> formats,
        Func<uint, byte[]?> readPrivacyDword)
    {
        foreach (var (formatId, formatName) in formats)
        {
            if (formatId < 0xC000 || string.IsNullOrEmpty(formatName))
            {
                continue;
            }
            if (string.Equals(formatName, ExcludeFromMonitorFormatName, StringComparison.OrdinalIgnoreCase))
            {
                return ExcludeFromMonitorFormatName;
            }
            if (string.Equals(formatName, ClipboardViewerIgnoreFormatName, StringComparison.OrdinalIgnoreCase))
            {
                return ClipboardViewerIgnoreFormatName;
            }
            if (string.Equals(formatName, CanIncludeInClipboardHistoryFormatName, StringComparison.OrdinalIgnoreCase))
            {
                var data = readPrivacyDword(formatId);
                if (data is not null &&
                    data.Length >= 4 &&
                    BinaryPrimitives.ReadUInt32LittleEndian(data) == 0)
                {
                    return CanIncludeInClipboardHistoryFormatName;
                }
            }
        }
        return null;
    }

    private static byte[]? ReadDwordBytes(uint format)
    {
        var handle = GetClipboardData(format);
        if (handle == IntPtr.Zero)
        {
            return null;
        }
        var size = GlobalSize(handle).ToUInt64();
        if (size < 4)
        {
            return null;
        }
        var pointer = GlobalLock(handle);
        if (pointer == IntPtr.Zero)
        {
            return null;
        }
        try
        {
            var bytes = new byte[4];
            Marshal.Copy(pointer, bytes, 0, 4);
            return bytes;
        }
        finally
        {
            _ = GlobalUnlock(handle);
        }
    }

    private static ReadOnlyMemory<byte>? TryCopyNativeFormat(
        uint format,
        ulong maxBytes,
        ClipboardNativeBuffers buffers)
    {
        var handle = GetClipboardData(format);
        if (handle == IntPtr.Zero)
        {
            return null;
        }
        var size = GlobalSize(handle).ToUInt64();
        if (size == 0 || size > maxBytes)
        {
            return null;
        }
        var pointer = GlobalLock(handle);
        if (pointer == IntPtr.Zero)
        {
            return null;
        }
        try
        {
            return buffers.Copy(pointer, checked((int)size));
        }
        finally
        {
            _ = GlobalUnlock(handle);
        }
    }

    public static bool TryWriteUnicodeText(
        IntPtr owner,
        string text,
        out string? error,
        out int hresult) =>
        TryWriteUnicodeTextCore(
            text,
            (IReadOnlyList<NativePayload> payloads, out string? err, out int hr) => TryWritePayloads(owner, payloads, out err, out hr),
            out error,
            out hresult);

    internal delegate bool WriteNativePayloadsDelegate(
        IReadOnlyList<NativePayload> payloads,
        out string? error,
        out int hresult);

    internal static bool TryWriteUnicodeTextCore(
        string text,
        WriteNativePayloadsDelegate writePayloads,
        out string? error,
        out int hresult)
    {
        error = null;
        hresult = 0;
        try
        {
            var bytes = Encoding.Unicode.GetBytes((text ?? string.Empty) + "\0");
            return writePayloads([new NativePayload(CfUnicodeText, bytes, 0)], out error, out hresult);
        }
        catch (Exception exception)
        {
            hresult = exception.HResult;
            error = exception.Message;
            return false;
        }
    }

    public static bool TryWriteFileDrop(
        IntPtr owner,
        IReadOnlyList<string> paths,
        out string? error,
        out int hresult) =>
        TryWriteFileDropCore(
            paths,
            RegisterClipboardFormat,
            (IReadOnlyList<NativePayload> payloads, out string? err, out int hr) => TryWritePayloads(owner, payloads, out err, out hr),
            out error,
            out hresult);

    internal static bool TryWriteFileDropCore(
        IReadOnlyList<string> paths,
        Func<string, uint> registerFormat,
        WriteNativePayloadsDelegate writePayloads,
        out string? error,
        out int hresult)
    {
        error = null;
        hresult = 0;
        try
        {
            var existing = paths
                .Where(static path => !string.IsNullOrWhiteSpace(path))
                .Select(Path.GetFullPath)
                .Where(static path => File.Exists(path) || Directory.Exists(path))
                .Distinct(StringComparer.OrdinalIgnoreCase)
                .ToArray();
            if (existing.Length == 0)
            {
                error = "No pasted file paths still exist.";
                return false;
            }
            var payloads = new List<NativePayload>(2)
            {
                new(CfHdrop, ClipboardFileDropPayload.Encode(existing), 0)
            };
            var dropEffectFormat = registerFormat("Preferred DropEffect");
            if (dropEffectFormat != 0)
            {
                var effect = new byte[4];
                BinaryPrimitives.WriteUInt32LittleEndian(effect, 1u); // DROPEFFECT_COPY
                payloads.Add(new(dropEffectFormat, effect, 1));
            }
            return writePayloads(payloads, out error, out hresult);
        }
        catch (Exception exception)
        {
            hresult = exception.HResult;
            error = exception.Message;
            return false;
        }
    }

    public static bool TryWriteImageFile(
        IntPtr owner,
        string imagePath,
        bool includeFileDropFallback,
        out string? error,
        out int hresult) =>
        TryWriteImageFileCore(
            imagePath,
            includeFileDropFallback,
            RegisterClipboardFormat,
            (IReadOnlyList<NativePayload> payloads, out string? err, out int hr) => TryWritePayloads(owner, payloads, out err, out hr),
            out error,
            out hresult);

    internal static bool TryWriteImageFileCore(
        string imagePath,
        bool includeFileDropFallback,
        Func<string, uint> registerFormat,
        WriteNativePayloadsDelegate writePayloads,
        out string? error,
        out int hresult)
    {
        error = null;
        hresult = 0;
        try
        {
            if (string.IsNullOrWhiteSpace(imagePath) || !File.Exists(imagePath))
            {
                error = "原图片文件已不存在或已被移动。";
                return false;
            }
            var fullPath = Path.GetFullPath(imagePath);
            using var buffers = new ClipboardNativeBuffers();
            if (!TryLoadImagePngBytes(fullPath, buffers, out var pngData))
            {
                error = "无法读取或解码剪贴板图片文件。";
                return false;
            }
            var pngFormat = registerFormat("PNG");
            if (pngFormat == 0)
            {
                hresult = Marshal.GetHRForLastWin32Error();
                error = new Win32Exception(Marshal.GetLastWin32Error()).Message;
                return false;
            }
            ClipboardImageCompatibility.TryCreateCanonicalBitmapFormats(
                pngData,
                buffers,
                out var dibV5Data,
                out var dibData);
            var payloads = new List<NativePayload>(4);
            if (!dibV5Data.IsEmpty)
            {
                payloads.Add(new(CfDibV5, dibV5Data, checked((uint)payloads.Count)));
            }
            if (!dibData.IsEmpty)
            {
                payloads.Add(new(CfDib, dibData, checked((uint)payloads.Count)));
            }
            payloads.Add(new(pngFormat, pngData, checked((uint)payloads.Count)));
            if (includeFileDropFallback)
            {
                payloads.Add(new(CfHdrop, ClipboardFileDropPayload.Encode([fullPath]), checked((uint)payloads.Count)));
            }
            return writePayloads(payloads, out error, out hresult);
        }
        catch (Exception exception)
        {
            hresult = exception.HResult;
            error = exception.Message;
            return false;
        }
    }

    private static bool TryLoadImagePngBytes(
        string fullPath,
        ClipboardNativeBuffers buffers,
        out ReadOnlyMemory<byte> pngData)
    {
        pngData = default;
        var raw = buffers.ReadFile(fullPath);
        if (raw.Length >= 8 && raw.Span[..8].SequenceEqual(PngSignature))
        {
            try
            {
                using var stream = ClipboardNativeBuffers.OpenRead(raw);
                using var validated = Image.FromStream(
                    stream, useEmbeddedColorManagement: false, validateImageData: true);
                if (validated.Width > 0 && validated.Height > 0)
                {
                    pngData = raw;
                    return true;
                }
            }
            catch (Exception error) when (error is ArgumentException or ExternalException or IOException or OutOfMemoryException)
            {
                // Fall through to full decode/encode attempt.
            }
        }
        try
        {
            using var file = new FileStream(
                fullPath, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            using var image = Image.FromStream(
                file, useEmbeddedColorManagement: false, validateImageData: true);
            using var encoded = new MemoryStream();
            image.Save(encoded, ImageFormat.Png);
            if (!encoded.TryGetBuffer(out var segment) || segment.Count == 0)
            {
                return false;
            }
            var destination = buffers.Allocate(segment.Count);
            segment.AsSpan().CopyTo(destination.Span);
            pngData = destination;
            return true;
        }
        catch (Exception error) when (error is ArgumentException or ExternalException or IOException or OutOfMemoryException)
        {
            return false;
        }
    }

    public static bool TryWrite(
        IntPtr owner,
        IReadOnlyList<ClipboardNativeFormatData> formats,
        string? imagePathFallback,
        out string? error,
        out int hresult)
    {
        error = null;
        hresult = 0;
        try
        {
            using var buffers = new ClipboardNativeBuffers();
            var payloads = LoadPayloads(formats, buffers);
            if (!string.IsNullOrWhiteSpace(imagePathFallback))
            {
                if (!File.Exists(imagePathFallback))
                {
                    error = "The fallback clipboard image file no longer exists.";
                    return false;
                }
                payloads.RemoveAll(static payload => payload.FormatId == 15);
                payloads.Add(new NativePayload(
                    15,
                    ClipboardFileDropPayload.Encode([Path.GetFullPath(imagePathFallback)]),
                    payloads.Count == 0 ? 0 : checked(payloads.Max(static item => item.SortOrder) + 1)));
            }
            return TryWritePayloads(owner, payloads, out error, out hresult);
        }
        catch (Exception exception)
        {
            hresult = exception.HResult;
            error = exception.Message;
            return false;
        }
    }

    public static bool TryRewriteWithPng(
        IntPtr owner,
        IReadOnlyList<CapturedClipboardNativeFormat> formats,
        byte[] pngData,
        out uint pngFormat,
        out string? error,
        out int hresult)
    {
        pngFormat = 0;
        error = null;
        hresult = 0;
        try
        {
            if (pngData.Length == 0)
            {
                error = "The PNG compatibility payload was empty.";
                return false;
            }
            pngFormat = RegisterClipboardFormat("PNG");
            if (pngFormat == 0)
            {
                hresult = Marshal.GetHRForLastWin32Error();
                error = new Win32Exception(Marshal.GetLastWin32Error()).Message;
                return false;
            }

            var payloads = new List<NativePayload>(formats.Count + 1)
            {
                new(pngFormat, pngData, 0)
            };
            payloads.AddRange(formats
                .Where(format => format.Data.Length > 0 &&
                    !string.Equals(format.FormatName, "PNG", StringComparison.OrdinalIgnoreCase))
                .Select(format => new NativePayload(
                    format.FormatId,
                    format.Data,
                    checked(format.SortOrder + 1))));
            return TryWritePayloads(owner, payloads, out error, out hresult);
        }
        catch (Exception exception)
        {
            hresult = exception.HResult;
            error = exception.Message;
            return false;
        }
    }

    public static bool TryRewriteWithImageFallbacks(
        IntPtr owner,
        IReadOnlyList<CapturedClipboardNativeFormat> formats,
        ReadOnlyMemory<byte> pngData,
        string imagePathFallback,
        uint expectedSequence,
        ClipboardNativeBuffers buffers,
        out IReadOnlyList<CapturedClipboardNativeFormat> rewrittenFormats,
        out string? error,
        out int hresult)
    {
        rewrittenFormats = formats;
        error = null;
        hresult = 0;
        try
        {
            var pngFormat = formats
                .FirstOrDefault(static format => string.Equals(
                    format.FormatName, "PNG", StringComparison.OrdinalIgnoreCase))?.FormatId ?? 0;
            if (pngFormat == 0)
            {
                if (pngData.IsEmpty)
                {
                    error = "The PNG compatibility payload was empty.";
                    return false;
                }
                pngFormat = RegisterClipboardFormat("PNG");
                if (pngFormat == 0)
                {
                    hresult = Marshal.GetHRForLastWin32Error();
                    error = new Win32Exception(Marshal.GetLastWin32Error()).Message;
                    return false;
                }
            }

            var rewritten = formats.ToList();
            ClipboardImageCompatibility.TryCreateCanonicalBitmapFormats(
                pngData,
                buffers,
                out var canonicalDibV5Data,
                out var canonicalDibData);
            ClipboardImageCompatibility.ReplaceWithCanonicalImageFormats(
                rewritten,
                pngFormat,
                pngData,
                Path.GetFullPath(imagePathFallback),
                canonicalDibV5Data.IsEmpty
                    ? formats.FirstOrDefault(static format => format.FormatId == 17)?.Data ?? default
                    : canonicalDibV5Data,
                canonicalDibData.IsEmpty
                    ? formats.FirstOrDefault(static format => format.FormatId == 8)?.Data ?? default
                    : canonicalDibData);
            var payloads = rewritten
                .Where(static format => format.Data.Length > 0)
                .Select(static format => new NativePayload(
                    format.FormatId, format.Data, format.SortOrder))
                .ToList();
            if (!TryWritePayloads(
                    owner,
                    payloads,
                    out error,
                    out hresult,
                    expectedSequence))
            {
                return false;
            }
            rewrittenFormats = rewritten;
            return true;
        }
        catch (Exception exception)
        {
            hresult = exception.HResult;
            error = exception.Message;
            return false;
        }
    }

    private static bool TryWritePayloads(
        IntPtr owner,
        IReadOnlyList<NativePayload> payloads,
        out string? error,
        out int hresult,
        uint? expectedSequence = null)
    {
        error = null;
        hresult = 0;
        if (payloads.Count == 0)
        {
            error = "No native clipboard formats were available.";
            return false;
        }

        // Allocate and populate every global-memory block before opening or emptying the
        // clipboard so an allocation failure can never leave the user's clipboard empty.
        var prepared = new List<(uint FormatId, IntPtr Handle)>(payloads.Count);
        var clipboardOpened = false;
        try
        {
            foreach (var payload in payloads.OrderBy(static item => item.SortOrder))
            {
                var memory = GlobalAlloc(GmemMoveable, new UIntPtr((uint)payload.Data.Length));
                if (memory == IntPtr.Zero)
                {
                    hresult = Marshal.GetHRForLastWin32Error();
                    error = "Could not allocate native clipboard memory.";
                    return false;
                }
                var pointer = GlobalLock(memory);
                if (pointer == IntPtr.Zero)
                {
                    _ = GlobalFree(memory);
                    hresult = Marshal.GetHRForLastWin32Error();
                    error = "Could not lock native clipboard memory.";
                    return false;
                }
                ClipboardNativeBuffers.CopyTo(payload.Data.Span, pointer);
                _ = GlobalUnlock(memory);
                prepared.Add((payload.FormatId, memory));
            }

            if (expectedSequence is uint sequence)
            {
                if (!TryOpenAndPrepareClipboardRewrite(
                        owner,
                        sequence,
                        out error,
                        out hresult))
                {
                    return false;
                }
                clipboardOpened = true;
            }
            else if (!OpenClipboard(owner))
            {
                hresult = Marshal.GetHRForLastWin32Error();
                error = new Win32Exception(Marshal.GetLastWin32Error()).Message;
                return false;
            }
            else
            {
                clipboardOpened = true;
                if (!EmptyClipboard())
                {
                    hresult = Marshal.GetHRForLastWin32Error();
                    error = new Win32Exception(Marshal.GetLastWin32Error()).Message;
                    return false;
                }
            }

            for (var index = 0; index < prepared.Count; index++)
            {
                var (formatId, memory) = prepared[index];
                if (SetClipboardData(formatId, memory) == IntPtr.Zero)
                {
                    hresult = Marshal.GetHRForLastWin32Error();
                    error = new Win32Exception(Marshal.GetLastWin32Error()).Message;
                    return false;
                }
                // Ownership transfers to Windows only after SetClipboardData succeeds.
                prepared[index] = (formatId, IntPtr.Zero);
            }
            return true;
        }
        finally
        {
            foreach (var (_, memory) in prepared)
            {
                if (memory != IntPtr.Zero)
                {
                    _ = GlobalFree(memory);
                }
            }
            if (clipboardOpened)
            {
                _ = CloseClipboard();
            }
        }
    }

    /// <summary>
    /// Prepares all bitmap/PNG/file-drop byte buffers for an image file and registers them as
    /// Windows delayed-render clipboard formats (hMem = NULL) alongside monitor-exclusion markers
    /// so we can observe via WM_RENDERFORMAT whether the target application accepts images.
    /// </summary>
    public static bool TryWriteImageFileDelayed(
        IntPtr owner,
        string imagePath,
        bool includeFileDropFallback,
        out DelayedImageClipboardSession? session,
        out string? error,
        out int hresult)
    {
        session = null;
        error = null;
        hresult = 0;
        try
        {
            if (string.IsNullOrWhiteSpace(imagePath))
            {
                error = "The clipboard image path was empty.";
                return false;
            }
            var fullPath = Path.GetFullPath(imagePath);
            if (!File.Exists(fullPath))
            {
                error = "原图片文件已不存在或已被移动。";
                return false;
            }
            using var buffers = new ClipboardNativeBuffers();
            if (!TryLoadImagePngBytes(fullPath, buffers, out var pngData))
            {
                error = "原图片文件已损坏或无法读取。";
                return false;
            }
            var pngFormat = RegisterClipboardFormat("PNG");
            if (pngFormat == 0)
            {
                hresult = Marshal.GetHRForLastWin32Error();
                error = new Win32Exception(Marshal.GetLastWin32Error()).Message;
                return false;
            }
            ClipboardImageCompatibility.TryCreateCanonicalBitmapFormats(
                pngData,
                buffers,
                out var dibV5Data,
                out var dibData);
            var formatOrder = new List<uint>(4);
            var formatBytes = new Dictionary<uint, byte[]>(4);
            var observedImageFormats = new HashSet<uint>();
            if (!dibV5Data.IsEmpty)
            {
                formatOrder.Add(CfDibV5);
                formatBytes[CfDibV5] = dibV5Data.ToArray();
                observedImageFormats.Add(CfDibV5);
            }
            if (!dibData.IsEmpty)
            {
                formatOrder.Add(CfDib);
                formatBytes[CfDib] = dibData.ToArray();
                observedImageFormats.Add(CfDib);
            }
            formatOrder.Add(pngFormat);
            formatBytes[pngFormat] = pngData.ToArray();
            observedImageFormats.Add(pngFormat);
            if (includeFileDropFallback)
            {
                formatOrder.Add(CfHdrop);
                formatBytes[CfHdrop] = ClipboardFileDropPayload.Encode([fullPath]);
                observedImageFormats.Add(CfHdrop);
            }
            if (!TryWriteDelayedFormatHeaders(owner, formatOrder, out error, out hresult))
            {
                return false;
            }
            session = new DelayedImageClipboardSession(formatBytes, observedImageFormats);
            return true;
        }
        catch (Exception exception)
        {
            hresult = exception.HResult;
            error = exception.Message;
            return false;
        }
    }

    /// <summary>
    /// PNG and CF_DIB renderings of a stored image for an OLE drag. Most receivers take the dragged
    /// file instead, so the image is decoded only when one of them is requested.
    /// </summary>
    internal static IReadOnlyList<NativeFileDragService.DragPayload> CreateImageDragPayloads(string imagePath)
    {
        var rendered = new Lazy<(byte[] Png, byte[] Dib)>(() =>
        {
            using var buffers = new ClipboardNativeBuffers();
            if (!TryLoadImagePngBytes(imagePath, buffers, out var png))
            {
                throw new InvalidDataException("The clipboard image could not be decoded.");
            }
            ClipboardImageCompatibility.TryCreateCanonicalBitmapFormats(png, buffers, out _, out var dib);
            return dib.IsEmpty
                ? throw new InvalidDataException("The clipboard image has no bitmap rendering.")
                : (png.ToArray(), dib.ToArray());
        });
        return
        [
            new(unchecked((short)RegisterClipboardFormat("PNG")), () => rendered.Value.Png),
            new((short)CfDib, () => rendered.Value.Dib),
        ];
    }

    /// <summary>
    /// Prepares stored native image formats (omitting any text formats) and registers them as
    /// delayed-render entries with monitor-exclusion markers for Layer 2 image-paste probing.
    /// </summary>
    public static bool TryWriteNativeFormatsDelayed(
        IntPtr owner,
        IReadOnlyList<ClipboardNativeFormatData> formats,
        string? imagePathFallback,
        out DelayedImageClipboardSession? session,
        out string? error,
        out int hresult)
    {
        session = null;
        error = null;
        hresult = 0;
        try
        {
            using var buffers = new ClipboardNativeBuffers();
            var payloads = LoadPayloads(formats, buffers);
            // Exclude plain-text formats so rich/hybrid targets never pick text over image during probe.
            payloads.RemoveAll(static p => p.FormatId is 1 or 7 or CfUnicodeText);
            if (!string.IsNullOrWhiteSpace(imagePathFallback))
            {
                if (!File.Exists(imagePathFallback))
                {
                    error = "The fallback clipboard image file no longer exists.";
                    return false;
                }
                payloads.RemoveAll(static payload => payload.FormatId == CfHdrop);
                payloads.Add(new NativePayload(
                    CfHdrop,
                    ClipboardFileDropPayload.Encode([Path.GetFullPath(imagePathFallback)]),
                    payloads.Count == 0 ? 0 : checked(payloads.Max(static item => item.SortOrder) + 1)));
            }
            if (payloads.Count == 0)
            {
                error = "No native image clipboard formats were available.";
                return false;
            }
            var pngFormat = RegisterClipboardFormat("PNG");
            var formatOrder = new List<uint>(payloads.Count);
            var formatBytes = new Dictionary<uint, byte[]>(payloads.Count);
            var observedImageFormats = new HashSet<uint>();
            foreach (var payload in payloads.OrderBy(static item => item.SortOrder))
            {
                if (payload.Data.IsEmpty || formatBytes.ContainsKey(payload.FormatId))
                {
                    continue;
                }
                formatOrder.Add(payload.FormatId);
                formatBytes[payload.FormatId] = payload.Data.ToArray();
                if (payload.FormatId is CfDib or CfDibV5 or CfHdrop ||
                    (pngFormat != 0 && payload.FormatId == pngFormat))
                {
                    observedImageFormats.Add(payload.FormatId);
                }
            }
            if (observedImageFormats.Count == 0)
            {
                foreach (var id in formatOrder)
                {
                    observedImageFormats.Add(id);
                }
            }
            if (!TryWriteDelayedFormatHeaders(owner, formatOrder, out error, out hresult))
            {
                return false;
            }
            session = new DelayedImageClipboardSession(formatBytes, observedImageFormats);
            return true;
        }
        catch (Exception exception)
        {
            hresult = exception.HResult;
            error = exception.Message;
            return false;
        }
    }

    private static bool TryWriteDelayedFormatHeaders(
        IntPtr owner,
        IReadOnlyList<uint> delayedFormatIds,
        out string? error,
        out int hresult)
    {
        error = null;
        hresult = 0;
        if (delayedFormatIds.Count == 0)
        {
            error = "No delayed clipboard formats were provided.";
            return false;
        }

        var markerPayloads = new List<(uint FormatId, IntPtr Memory)>(2);
        var excludeFmt = RegisterClipboardFormat(ExcludeFromMonitorFormatName);
        var historyFmt = RegisterClipboardFormat(CanIncludeInClipboardHistoryFormatName);
        var clipboardOpened = false;
        try
        {
            if (excludeFmt != 0 && TryAllocGlobal(BitConverter.GetBytes(1u), out var excludeMem, out error, out hresult))
            {
                markerPayloads.Add((excludeFmt, excludeMem));
            }
            if (historyFmt != 0 && TryAllocGlobal(BitConverter.GetBytes(0u), out var historyMem, out error, out hresult))
            {
                markerPayloads.Add((historyFmt, historyMem));
            }

            if (!OpenClipboard(owner))
            {
                hresult = Marshal.GetHRForLastWin32Error();
                error = new Win32Exception(Marshal.GetLastWin32Error()).Message;
                return false;
            }
            clipboardOpened = true;
            if (!EmptyClipboard())
            {
                hresult = Marshal.GetHRForLastWin32Error();
                error = new Win32Exception(Marshal.GetLastWin32Error()).Message;
                return false;
            }

            // Write monitor-exclusion markers eagerly so Windows Clipboard History and other
            // clipboard monitors ignore the delayed-render probe without triggering WM_RENDERFORMAT.
            for (var i = 0; i < markerPayloads.Count; i++)
            {
                var (fmt, mem) = markerPayloads[i];
                if (SetClipboardData(fmt, mem) != IntPtr.Zero)
                {
                    markerPayloads[i] = (fmt, IntPtr.Zero);
                }
            }

            // Register delayed-render slots (hMem == NULL). Per MSDN, SetClipboardData returns NULL
            // even on success when hMem is NULL, so check GetLastWin32Error() after clearing error.
            foreach (var formatId in delayedFormatIds)
            {
                Marshal.SetLastPInvokeError(0);
                _ = SetClipboardData(formatId, IntPtr.Zero);
                var win32Error = Marshal.GetLastWin32Error();
                if (win32Error != 0)
                {
                    hresult = Marshal.GetHRForLastWin32Error();
                    error = new Win32Exception(win32Error).Message;
                    return false;
                }
            }
            return true;
        }
        finally
        {
            foreach (var (_, mem) in markerPayloads)
            {
                if (mem != IntPtr.Zero)
                {
                    _ = GlobalFree(mem);
                }
            }
            if (clipboardOpened)
            {
                _ = CloseClipboard();
            }
        }
    }

    internal static bool TryRenderDelayedFormatInOpenClipboard(uint formatId, ReadOnlySpan<byte> data)
    {
        if (data.IsEmpty)
        {
            return false;
        }
        if (!TryAllocGlobal(data, out var memory, out _, out _))
        {
            return false;
        }
        if (SetClipboardData(formatId, memory) == IntPtr.Zero)
        {
            _ = GlobalFree(memory);
            return false;
        }
        return true;
    }

    internal static void RenderAllDelayedFormats(IntPtr owner, IReadOnlyDictionary<uint, byte[]> formatBytes)
    {
        if (formatBytes.Count == 0 || !OpenClipboard(owner))
        {
            return;
        }
        try
        {
            foreach (var (formatId, bytes) in formatBytes)
            {
                _ = TryRenderDelayedFormatInOpenClipboard(formatId, bytes);
            }
        }
        finally
        {
            _ = CloseClipboard();
        }
    }

    private static bool TryAllocGlobal(
        ReadOnlySpan<byte> data,
        out IntPtr memory,
        out string? error,
        out int hresult)
    {
        memory = IntPtr.Zero;
        error = null;
        hresult = 0;
        var allocated = GlobalAlloc(GmemMoveable, new UIntPtr((uint)data.Length));
        if (allocated == IntPtr.Zero)
        {
            hresult = Marshal.GetHRForLastWin32Error();
            error = "Could not allocate native clipboard memory.";
            return false;
        }
        var pointer = GlobalLock(allocated);
        if (pointer == IntPtr.Zero)
        {
            _ = GlobalFree(allocated);
            hresult = Marshal.GetHRForLastWin32Error();
            error = "Could not lock native clipboard memory.";
            return false;
        }
        ClipboardNativeBuffers.CopyTo(data, pointer);
        _ = GlobalUnlock(allocated);
        memory = allocated;
        return true;
    }

    private static bool TryOpenAndPrepareClipboardRewrite(
        IntPtr owner,
        uint expectedSequence,
        out string? error,
        out int hresult) =>
        TryOpenAndPrepareClipboardRewrite(
            expectedSequence,
            GetClipboardSequenceNumber,
            () => OpenClipboard(owner),
            EmptyClipboard,
            () =>
            {
                _ = CloseClipboard();
            },
            GetNativeFailure,
            out error,
            out hresult);

    internal static bool TryOpenAndPrepareClipboardRewrite(
        uint expectedSequence,
        Func<uint> getClipboardSequenceNumber,
        Func<bool> openClipboard,
        Func<bool> emptyClipboard,
        Action closeClipboard,
        Func<(int Hresult, string Message)> getNativeFailure,
        out string? error,
        out int hresult)
    {
        error = null;
        hresult = 0;
        if (getClipboardSequenceNumber() != expectedSequence)
        {
            error = "clipboard_changed";
            return false;
        }
        if (!openClipboard())
        {
            var failure = getNativeFailure();
            hresult = failure.Hresult;
            error = failure.Message;
            return false;
        }
        if (getClipboardSequenceNumber() != expectedSequence)
        {
            closeClipboard();
            error = "clipboard_changed";
            return false;
        }
        if (!emptyClipboard())
        {
            var failure = getNativeFailure();
            hresult = failure.Hresult;
            error = failure.Message;
            closeClipboard();
            return false;
        }
        return true;
    }

    private static (int Hresult, string Message) GetNativeFailure()
    {
        var nativeError = Marshal.GetLastWin32Error();
        return (
            Marshal.GetHRForLastWin32Error(),
            new Win32Exception(nativeError).Message);
    }

    private static List<NativePayload> LoadPayloads(
        IReadOnlyList<ClipboardNativeFormatData> formats, ClipboardNativeBuffers buffers)
    {
        var payloads = new List<NativePayload>();
        ulong totalBytes = 0;
        foreach (var format in formats.Take(MaxFormatCount))
        {
            var info = new FileInfo(format.DataPath);
            if (!info.Exists || info.Length <= 0 || (ulong)info.Length > MaxFormatBytes)
            {
                continue;
            }
            var size = (ulong)info.Length;
            if (format.SizeBytes != size || totalBytes + size > MaxCaptureBytes)
            {
                continue;
            }
            var formatId = format.FormatId >= 0xC000 && !string.IsNullOrWhiteSpace(format.FormatName)
                ? RegisterClipboardFormat(format.FormatName)
                : format.FormatId;
            if (formatId == 0)
            {
                continue;
            }
            payloads.Add(new NativePayload(
                formatId,
                buffers.ReadFile(format.DataPath),
                format.SortOrder));
            totalBytes += size;
        }
        return payloads;
    }

    // Handle-backed formats cannot be serialized as movable global-memory bytes.
    // CF_DIB (8) and CF_DIBV5 (17) are intentionally retained for original image paste.
    // Windows privacy marker formats must never be persisted as captured native payloads.
    internal static bool ShouldSkip(uint format, string? formatName = null) => format is
        2 or 3 or 9 or 14 or 16 or
        >= 0x0080 and <= 0x008F ||
        IsPrivacyMarkerFormatName(formatName);

    internal static bool IsPrivacyMarkerFormatName(string? formatName) =>
        !string.IsNullOrEmpty(formatName) &&
        (string.Equals(formatName, ExcludeFromMonitorFormatName, StringComparison.OrdinalIgnoreCase) ||
         string.Equals(formatName, ClipboardViewerIgnoreFormatName, StringComparison.OrdinalIgnoreCase) ||
         string.Equals(formatName, CanIncludeInClipboardHistoryFormatName, StringComparison.OrdinalIgnoreCase));

    private static string GetFormatName(uint format)
    {
        if (format < 0xC000)
        {
            return string.Empty;
        }
        var name = new StringBuilder(256);
        return GetClipboardFormatName(format, name, name.Capacity) > 0
            ? name.ToString()
            : string.Empty;
    }

    internal sealed record NativePayload(uint FormatId, ReadOnlyMemory<byte> Data, uint SortOrder);

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool OpenClipboard(IntPtr owner);
    [DllImport("user32.dll")]
    private static extern uint GetClipboardSequenceNumber();

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseClipboard();

    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint EnumClipboardFormats(uint format);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr GetClipboardData(uint format);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern int GetClipboardFormatName(uint format, StringBuilder name, int maxCount);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern uint RegisterClipboardFormat(string format);

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool EmptyClipboard();

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr SetClipboardData(uint format, IntPtr memory);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern UIntPtr GlobalSize(IntPtr memory);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr GlobalLock(IntPtr memory);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GlobalUnlock(IntPtr memory);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr GlobalAlloc(uint flags, UIntPtr bytes);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr GlobalFree(IntPtr memory);
}
