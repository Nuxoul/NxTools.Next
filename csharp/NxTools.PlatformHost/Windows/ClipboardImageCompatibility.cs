using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;

namespace NxTools.PlatformHost.Windows;

internal static class ClipboardImageCompatibility
{
    private const string PngFormatName = "PNG";
    private const uint FileDropFormatId = 15;
    private const uint DibFormatId = 8;
    private const uint DibV5FormatId = 17;
    private const int DibHeaderSize = 40;
    private const int DibV5HeaderSize = 124;
    private const int MaximumCanonicalBitmapBytes = 32 * 1024 * 1024;

    public static bool TryCreateCanonicalBitmapFormats(
        ReadOnlyMemory<byte> pngData,
        ClipboardNativeBuffers buffers,
        out ReadOnlyMemory<byte> dibV5Data,
        out ReadOnlyMemory<byte> dibData)
    {
        dibV5Data = default;
        dibData = default;
        if (pngData.IsEmpty)
        {
            return false;
        }

        try
        {
            using var stream = ClipboardNativeBuffers.OpenRead(pngData);
            var size = ClipboardImageEncoding.ReadDimensions(stream);
            var sourcePixelBytes = checked((long)size.Width * size.Height * 4L);
            if (size.Width <= 0 || size.Height <= 0 || sourcePixelBytes <= 0 ||
                sourcePixelBytes > MaximumCanonicalBitmapBytes) return false;
            using var source = Image.FromStream(
                stream, useEmbeddedColorManagement: false, validateImageData: true);

            var rowBytes = checked((int)(size.Width * 4L));
            var pixelBytes = checked((int)sourcePixelBytes);
            using var bitmap = new Bitmap(
                size.Width,
                size.Height,
                PixelFormat.Format32bppArgb);
            using (var graphics = Graphics.FromImage(bitmap))
            {
                graphics.DrawImageUnscaled(source, 0, 0);
            }

            var dibV5 = CreateDibV5(buffers, bitmap.Width, bitmap.Height, pixelBytes);
            var dib = CreateDib(buffers, bitmap.Width, bitmap.Height, pixelBytes);
            CopyBgraPixels(bitmap, rowBytes, dibV5.Span, dib.Span);
            dibV5Data = dibV5;
            dibData = dib;
            return true;
        }
        catch (ArgumentException)
        {
            return false;
        }
        catch (ExternalException)
        {
            return false;
        }
        catch (IOException)
        {
            return false;
        }
        catch (OverflowException)
        {
            return false;
        }
        catch (OutOfMemoryException)
        {
            return false;
        }

    }

    private static void CopyBgraPixels(Bitmap bitmap, int rowBytes, Span<byte> dibV5, Span<byte> dib)
    {
        var rectangle = new Rectangle(0, 0, bitmap.Width, bitmap.Height);
        var locked = bitmap.LockBits(
            rectangle,
            ImageLockMode.ReadOnly,
            PixelFormat.Format32bppArgb);
        try
        {
            var stride = Math.Abs(locked.Stride);
            for (var row = 0; row < bitmap.Height; row++)
            {
                var sourceRow = locked.Stride >= 0 ? row : bitmap.Height - row - 1;
                ClipboardNativeBuffers.CopyFrom(
                    IntPtr.Add(locked.Scan0, sourceRow * stride),
                    dibV5.Slice(DibV5HeaderSize + row * rowBytes, rowBytes));
            }
        }
        finally
        {
            bitmap.UnlockBits(locked);
        }

        dibV5[DibV5HeaderSize..].CopyTo(dib[DibHeaderSize..]);
    }

    private static Memory<byte> CreateDib(ClipboardNativeBuffers buffers, int width, int height, int pixelBytes)
    {
        var data = buffers.Allocate(checked(DibHeaderSize + pixelBytes));
        var header = data.Span[..DibHeaderSize];
        header.Clear();
        WriteUInt32(header, 0, DibHeaderSize);
        WriteInt32(header, 4, width);
        WriteInt32(header, 8, -height);
        WriteUInt16(header, 12, 1);
        WriteUInt16(header, 14, 32);
        WriteUInt32(header, 16, 0);
        WriteUInt32(header, 20, checked((uint)pixelBytes));
        return data;
    }

    private static Memory<byte> CreateDibV5(ClipboardNativeBuffers buffers, int width, int height, int pixelBytes)
    {
        var data = buffers.Allocate(checked(DibV5HeaderSize + pixelBytes));
        var header = data.Span[..DibV5HeaderSize];
        header.Clear();
        WriteUInt32(header, 0, DibV5HeaderSize);
        WriteInt32(header, 4, width);
        WriteInt32(header, 8, -height);
        WriteUInt16(header, 12, 1);
        WriteUInt16(header, 14, 32);
        WriteUInt32(header, 16, 3);
        WriteUInt32(header, 20, checked((uint)pixelBytes));
        WriteUInt32(header, 40, 0x00FF0000);
        WriteUInt32(header, 44, 0x0000FF00);
        WriteUInt32(header, 48, 0x000000FF);
        WriteUInt32(header, 52, 0xFF000000);
        WriteUInt32(header, 56, 0x73524742);
        WriteUInt32(header, 108, 4);
        return data;
    }

    private static void WriteUInt16(Span<byte> data, int offset, ushort value) =>
        BinaryPrimitives.WriteUInt16LittleEndian(data.Slice(offset, sizeof(ushort)), value);

    private static void WriteUInt32(Span<byte> data, int offset, uint value) =>
        BinaryPrimitives.WriteUInt32LittleEndian(data.Slice(offset, sizeof(uint)), value);

    private static void WriteInt32(Span<byte> data, int offset, int value) =>
        BinaryPrimitives.WriteInt32LittleEndian(data.Slice(offset, sizeof(int)), value);

    public static bool RequiresPngFallback(
        bool hasImage,
        bool hasText,
        int fileCount,
        IReadOnlyList<CapturedClipboardNativeFormat> nativeFormats)
    {
        if (!hasImage || hasText || fileCount > 0)
        {
            return false;
        }

        return !nativeFormats.Any(static format =>
            string.Equals(format.FormatName, PngFormatName, StringComparison.OrdinalIgnoreCase));
    }

    public static bool RequiresFileDropFallback(
        bool hasImage,
        bool hasText,
        int fileCount,
        IReadOnlyList<CapturedClipboardNativeFormat> nativeFormats)
    {
        if (!hasImage || hasText || fileCount > 0)
        {
            return false;
        }

        return !nativeFormats.Any(static format => format.FormatId == FileDropFormatId);
    }

    public static bool RequiresCanonicalRewrite(
        bool hasImage,
        bool hasText,
        int fileCount,
        IReadOnlyList<CapturedClipboardNativeFormat> nativeFormats)
    {
        if (!hasImage || hasText || fileCount > 0)
        {
            return false;
        }

        return nativeFormats.Any(static format =>
            IsPrivateImageFormat(format) || IsImageMetadataFormat(format));
    }

    private static bool IsPrivateImageFormat(CapturedClipboardNativeFormat format) =>
        format.FormatName.Equals("DataObject", StringComparison.OrdinalIgnoreCase) ||
        format.FormatName.Equals("PixPinData", StringComparison.OrdinalIgnoreCase) ||
        format.FormatName.Equals("Ole Private Data", StringComparison.OrdinalIgnoreCase);

    private static bool IsImageMetadataFormat(CapturedClipboardNativeFormat format)
    {
        var name = format.FormatName;
        return name.Equals("HTML Format", StringComparison.OrdinalIgnoreCase)
            || name.Equals("text/html", StringComparison.OrdinalIgnoreCase)
            || name.Equals("UniformResourceLocator", StringComparison.OrdinalIgnoreCase)
            || name.Equals("UniformResourceLocatorW", StringComparison.OrdinalIgnoreCase)
            || name.Equals("text/uri-list", StringComparison.OrdinalIgnoreCase)
            || name.Equals("text/x-moz-url", StringComparison.OrdinalIgnoreCase)
            || name.StartsWith("Chromium internal source ", StringComparison.OrdinalIgnoreCase)
            || name.Equals("Chromium Web Custom MIME Data Format", StringComparison.OrdinalIgnoreCase);
    }

    public static void AddPngFallback(
        List<CapturedClipboardNativeFormat> nativeFormats,
        uint pngFormatId,
        byte[] pngData)
    {
        for (var index = 0; index < nativeFormats.Count; index++)
        {
            nativeFormats[index] = nativeFormats[index] with
            {
                SortOrder = checked(nativeFormats[index].SortOrder + 1)
            };
        }
        nativeFormats.Insert(0, new CapturedClipboardNativeFormat(
            pngFormatId, PngFormatName, pngData, 0));
    }

    public static void AddCompatibilityFallbacks(
        List<CapturedClipboardNativeFormat> nativeFormats,
        uint pngFormatId,
        byte[] pngData,
        string imagePath)
    {
        if (!nativeFormats.Any(static format =>
                string.Equals(format.FormatName, PngFormatName, StringComparison.OrdinalIgnoreCase)))
        {
            AddPngFallback(nativeFormats, pngFormatId, pngData);
        }
        if (nativeFormats.Any(static format => format.FormatId == FileDropFormatId))
        {
            return;
        }

        nativeFormats.Add(new CapturedClipboardNativeFormat(
            FileDropFormatId,
            string.Empty,
            ClipboardFileDropPayload.Encode([imagePath]),
            checked((uint)nativeFormats.Count)));
    }

    public static void ReplaceWithCanonicalImageFormats(
        List<CapturedClipboardNativeFormat> nativeFormats,
        uint pngFormatId,
        ReadOnlyMemory<byte> pngData,
        string imagePath,
        ReadOnlyMemory<byte> dibV5Data,
        ReadOnlyMemory<byte> dibData)
    {
        var canonical = new List<CapturedClipboardNativeFormat>(capacity: nativeFormats.Count + 4);
        if (!dibV5Data.IsEmpty)
        {
            canonical.Add(new CapturedClipboardNativeFormat(
                DibV5FormatId,
                string.Empty,
                dibV5Data,
                checked((uint)canonical.Count)));
        }
        if (!dibData.IsEmpty)
        {
            canonical.Add(new CapturedClipboardNativeFormat(
                DibFormatId,
                string.Empty,
                dibData,
                checked((uint)canonical.Count)));
        }
        if (!pngData.IsEmpty)
        {
            canonical.Add(new CapturedClipboardNativeFormat(
                pngFormatId,
                PngFormatName,
                pngData,
                checked((uint)canonical.Count)));
        }
        if (!string.IsNullOrWhiteSpace(imagePath))
        {
            canonical.Add(new CapturedClipboardNativeFormat(
                FileDropFormatId,
                string.Empty,
                ClipboardFileDropPayload.Encode([Path.GetFullPath(imagePath)]),
                checked((uint)canonical.Count)));
        }
        foreach (var format in nativeFormats.Where(static format =>
            !IsPrivateImageFormat(format) && !IsImageMetadataFormat(format)))
        {
            if (format.FormatId is DibFormatId or DibV5FormatId or FileDropFormatId ||
                string.Equals(format.FormatName, PngFormatName, StringComparison.OrdinalIgnoreCase))
            {
                continue;
            }
            canonical.Add(format with { SortOrder = checked((uint)canonical.Count) });
        }

        nativeFormats.Clear();
        nativeFormats.AddRange(canonical);
    }
}
