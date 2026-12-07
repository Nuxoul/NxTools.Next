using System.Buffers.Binary;
using System.ComponentModel;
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
    string? PrivacyExclusionRule)
{
    internal bool IsPrivacyExcluded => !string.IsNullOrEmpty(PrivacyExclusionRule);

    internal static ClipboardNativeCaptureResult Allowed(IReadOnlyList<CapturedClipboardNativeFormat> formats) =>
        new(formats, null);

    internal static ClipboardNativeCaptureResult Excluded(string rule) =>
        new(Array.Empty<CapturedClipboardNativeFormat>(), rule);
}

internal static class NativeClipboardFormats
{
    private const ulong MaxFormatBytes = 8 * 1024 * 1024;
    private const ulong MaxCaptureBytes = 32 * 1024 * 1024;
    private const int MaxFormatCount = 64;
    private const int MaxPrivacyScanFormatCount = 512;
    private const uint GmemMoveable = 0x0002;

    internal const string ExcludeFromMonitorFormatName = "ExcludeClipboardContentFromMonitorProcessing";
    internal const string ClipboardViewerIgnoreFormatName = "Clipboard Viewer Ignore";
    internal const string CanIncludeInClipboardHistoryFormatName = "CanIncludeInClipboardHistory";

    public static IReadOnlyList<CapturedClipboardNativeFormat> Capture(IntPtr owner, ClipboardNativeBuffers buffers) =>
        CaptureWithPrivacyCheck(owner, buffers).Formats;

    public static ClipboardNativeCaptureResult CaptureWithPrivacyCheck(IntPtr owner, ClipboardNativeBuffers buffers) =>
        CaptureCore(
            () => OpenClipboard(owner),
            () => { _ = CloseClipboard(); },
            static () => Marshal.GetHRForLastWin32Error(),
            EnumClipboardFormats,
            GetFormatName,
            ReadDwordBytes,
            (format, maxBytes) => TryCopyNativeFormat(format, maxBytes, buffers));

    internal static ClipboardNativeCaptureResult CaptureCore(
        Func<bool> openClipboard,
        Action closeClipboard,
        Func<int> getLastHr,
        Func<uint, uint> enumClipboardFormats,
        Func<uint, string> getFormatName,
        Func<uint, byte[]?> readPrivacyDword,
        Func<uint, ulong, ReadOnlyMemory<byte>?> readFormatPayload)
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
            return ClipboardNativeCaptureResult.Allowed(captured);
        }
        finally
        {
            closeClipboard();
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

        var clipboardOpened = false;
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
        }

        try
        {
            if (expectedSequence is null && !EmptyClipboard())
            {
                hresult = Marshal.GetHRForLastWin32Error();
                error = new Win32Exception(Marshal.GetLastWin32Error()).Message;
                return false;
            }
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
                if (SetClipboardData(payload.FormatId, memory) == IntPtr.Zero)
                {
                    _ = GlobalFree(memory);
                    hresult = Marshal.GetHRForLastWin32Error();
                    error = new Win32Exception(Marshal.GetLastWin32Error()).Message;
                    return false;
                }
            }
            return true;
        }
        finally
        {
            if (clipboardOpened)
            {
                _ = CloseClipboard();
            }
        }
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

    private sealed record NativePayload(uint FormatId, ReadOnlyMemory<byte> Data, uint SortOrder);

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
