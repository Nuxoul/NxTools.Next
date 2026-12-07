using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;

namespace NxTools.PlatformHost.Windows;

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct ShellImageSize(int Width, int Height);

// Only the native leaf is replaceable; STA admission, resolution, cache and PNG publication stay upstream.
internal interface IShellItemImageNative
{
    int Create(string target, Guid interfaceId, out IntPtr factory);
    int GetImage(IntPtr factory, ShellImageSize size, uint flags, out IntPtr bitmap);
    void Release(IntPtr factory);
    void DeleteBitmap(IntPtr bitmap);
}

internal sealed class ShellItemImageFactory(IShellItemImageNative? native = null)
{
    private static readonly Guid InterfaceId = new("bcc18b79-ba16-442f-80c4-8a59c30c463b");
    private const uint IconOnly = 4;
    private const int Pending = unchecked((int)0x8000000A);
    private readonly IShellItemImageNative _native = native ?? new ShellItemImageNative();

    internal Bitmap? Load(string target, uint size, CancellationToken cancellationToken, out int status)
    {
        cancellationToken.ThrowIfCancellationRequested();
        IntPtr factory = IntPtr.Zero;
        try
        {
            status = _native.Create(target, InterfaceId, out factory);
            if (status < 0) return null;
            if (factory == IntPtr.Zero)
            {
                status = unchecked((int)0x80004003); // E_POINTER
                return null;
            }
            for (var attempt = 0; ; attempt++)
            {
                cancellationToken.ThrowIfCancellationRequested();
                IntPtr bitmap = IntPtr.Zero;
                try
                {
                    status = _native.GetImage(factory, new ShellImageSize((int)size, (int)size), IconOnly, out bitmap);
                    cancellationToken.ThrowIfCancellationRequested();
                    if (status >= 0 && bitmap != IntPtr.Zero)
                    {
                        return NativeBitmapPng.FromHBitmap(bitmap);
                    }
                    if (status >= 0) status = unchecked((int)0x80004003);
                    if (status != Pending || attempt >= 5) return null;
                }
                finally
                {
                    if (bitmap != IntPtr.Zero) _native.DeleteBitmap(bitmap);
                }
                if (cancellationToken.WaitHandle.WaitOne(TimeSpan.FromMilliseconds(200)))
                    cancellationToken.ThrowIfCancellationRequested();
            }
        }
        finally
        {
            if (factory != IntPtr.Zero) _native.Release(factory);
        }
    }
}

internal static class NativeBitmapPng
{
    private const uint DibRgbColors = 0;
    private const uint BiRgb = 0;

    internal static Bitmap FromHBitmap(IntPtr hBitmap, bool allowPremultiplied = false)
    {
        if (hBitmap == IntPtr.Zero || GetObjectW(hBitmap, Marshal.SizeOf<GdiBitmap>(), out var bm) == 0 ||
            bm.Width <= 0 || bm.Height <= 0 || bm.Width > 4096 || bm.Height > 4096)
        {
            throw new ExternalException("Invalid native bitmap handle.", unchecked((int)0x80004005));
        }

        var pixels = ReadTopDownBgra32(hBitmap, bm.Width, bm.Height, bm.Height);
        var hasAlpha = bm.BitsPixel >= 32 && HasAnyNonZeroAlpha(pixels);
        if (!hasAlpha)
        {
            for (var offset = 3; offset < pixels.Length; offset += 4)
            {
                pixels[offset] = 255;
            }
        }
        var format = allowPremultiplied && hasAlpha && IsPremultipliedBgra(pixels)
            ? PixelFormat.Format32bppPArgb
            : PixelFormat.Format32bppArgb;
        return CreateBitmapFromBgra32(pixels, bm.Width, bm.Height, format);
    }

    private static bool IsPremultipliedBgra(byte[] pixels)
    {
        for (var i = 0; i < pixels.Length; i += 4)
        {
            var alpha = pixels[i + 3];
            if (pixels[i] > alpha || pixels[i + 1] > alpha || pixels[i + 2] > alpha)
            {
                return false;
            }
        }
        return true;
    }

    internal static Bitmap FromHIcon(IntPtr hIcon)
    {
        if (hIcon == IntPtr.Zero || !GetIconInfo(hIcon, out var iconInfo))
        {
            throw new ExternalException("Invalid native icon handle.", Marshal.GetHRForLastWin32Error());
        }

        try
        {
            if (iconInfo.ColorBitmap != IntPtr.Zero)
            {
                if (GetObjectW(iconInfo.ColorBitmap, Marshal.SizeOf<GdiBitmap>(), out var color) == 0 ||
                    color.Width <= 0 || color.Height <= 0 || color.Width > 4096 || color.Height > 4096)
                {
                    throw new ExternalException("Invalid icon color bitmap.", unchecked((int)0x80004005));
                }

                var pixels = ReadTopDownBgra32(iconInfo.ColorBitmap, color.Width, color.Height, color.Height);
                var hasAlpha = color.BitsPixel == 32 && HasAnyNonZeroAlpha(pixels);
                if (!hasAlpha)
                {
                    if (iconInfo.MaskBitmap != IntPtr.Zero &&
                        GetObjectW(iconInfo.MaskBitmap, Marshal.SizeOf<GdiBitmap>(), out var mask) != 0 &&
                        mask.Width == color.Width && mask.Height >= color.Height)
                    {
                        var maskPixels = ReadTopDownBgra32(iconInfo.MaskBitmap, color.Width, color.Height, color.Height);
                        for (var i = 0; i < pixels.Length; i += 4)
                        {
                            if ((maskPixels[i] & 1) == 0)
                            {
                                pixels[i + 3] = 255;
                            }
                            else
                            {
                                pixels[i] = 0;
                                pixels[i + 1] = 0;
                                pixels[i + 2] = 0;
                                pixels[i + 3] = 0;
                            }
                        }
                    }
                    else
                    {
                        for (var offset = 3; offset < pixels.Length; offset += 4)
                        {
                            pixels[offset] = 255;
                        }
                    }
                }
                return CreateBitmapFromBgra32(pixels, color.Width, color.Height, PixelFormat.Format32bppArgb);
            }

            if (iconInfo.MaskBitmap == IntPtr.Zero ||
                GetObjectW(iconInfo.MaskBitmap, Marshal.SizeOf<GdiBitmap>(), out var monoMask) == 0 ||
                monoMask.Width <= 0 || monoMask.Height < 2 || monoMask.Width > 4096 || monoMask.Height > 8192)
            {
                throw new ExternalException("Invalid monochrome icon mask.", unchecked((int)0x80004005));
            }

            var width = monoMask.Width;
            var height = monoMask.Height / 2;
            var allMaskPixels = ReadTopDownBgra32(iconInfo.MaskBitmap, width, monoMask.Height, monoMask.Height);
            var monoPixels = new byte[width * height * 4];
            var halfBytes = width * height * 4;
            for (var i = 0; i < halfBytes; i += 4)
            {
                var andBit = allMaskPixels[i] != 0;
                var xorBit = allMaskPixels[halfBytes + i] != 0;
                if (andBit && !xorBit)
                {
                    // Transparent
                }
                else if (!andBit && xorBit)
                {
                    monoPixels[i] = 255;
                    monoPixels[i + 1] = 255;
                    monoPixels[i + 2] = 255;
                    monoPixels[i + 3] = 255;
                }
                else
                {
                    monoPixels[i + 3] = 255;
                }
            }
            return CreateBitmapFromBgra32(monoPixels, width, height, PixelFormat.Format32bppArgb);
        }
        finally
        {
            if (iconInfo.ColorBitmap != IntPtr.Zero) _ = DeleteObject(iconInfo.ColorBitmap);
            if (iconInfo.MaskBitmap != IntPtr.Zero) _ = DeleteObject(iconInfo.MaskBitmap);
        }
    }

    internal static byte[] CopyBgra32Pixels(Bitmap bitmap)
    {
        var rect = new Rectangle(0, 0, bitmap.Width, bitmap.Height);
        var data = bitmap.LockBits(rect, ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
        try
        {
            var rowBytes = bitmap.Width * 4;
            var pixels = new byte[rowBytes * bitmap.Height];
            for (var y = 0; y < bitmap.Height; y++)
            {
                var source = IntPtr.Add(data.Scan0, y * data.Stride);
                Marshal.Copy(source, pixels, y * rowBytes, rowBytes);
            }
            return pixels;
        }
        finally
        {
            bitmap.UnlockBits(data);
        }
    }

    private static Bitmap CreateBitmapFromBgra32(byte[] pixels, int width, int height, PixelFormat format)
    {
        var result = new Bitmap(width, height, format);
        try
        {
            var rect = new Rectangle(0, 0, width, height);
            var data = result.LockBits(rect, ImageLockMode.WriteOnly, format);
            try
            {
                var rowBytes = width * 4;
                for (var y = 0; y < height; y++)
                {
                    var dest = IntPtr.Add(data.Scan0, y * data.Stride);
                    Marshal.Copy(pixels, y * rowBytes, dest, rowBytes);
                }
            }
            finally
            {
                result.UnlockBits(data);
            }
            return result;
        }
        catch
        {
            result.Dispose();
            throw;
        }
    }

    private static bool HasAnyNonZeroAlpha(byte[] pixels)
    {
        for (var offset = 3; offset < pixels.Length; offset += 4)
        {
            if (pixels[offset] != 0) return true;
        }
        return false;
    }

    private static byte[] ReadTopDownBgra32(IntPtr hBitmap, int width, int dibHeight, int scanLines)
    {
        var header = new BitmapInfoHeader
        {
            Size = (uint)Marshal.SizeOf<BitmapInfoHeader>(),
            Width = width,
            Height = -dibHeight,
            Planes = 1,
            BitCount = 32,
            Compression = BiRgb,
            SizeImage = checked((uint)(width * scanLines * 4))
        };
        var pixels = new byte[checked(width * scanLines * 4)];
        var screenDc = GetDC(IntPtr.Zero);
        if (screenDc == IntPtr.Zero)
        {
            throw new ExternalException("Could not acquire screen DC.", Marshal.GetHRForLastWin32Error());
        }
        try
        {
            var handle = GCHandle.Alloc(pixels, GCHandleType.Pinned);
            try
            {
                var copied = GetDIBits(screenDc, hBitmap, 0, (uint)scanLines, handle.AddrOfPinnedObject(), ref header, DibRgbColors);
                if (copied == 0)
                {
                    throw new ExternalException("GetDIBits failed for native bitmap.", Marshal.GetHRForLastWin32Error());
                }
            }
            finally
            {
                handle.Free();
            }
        }
        finally
        {
            _ = ReleaseDC(IntPtr.Zero, screenDc);
        }
        return pixels;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct GdiBitmap
    {
        public int Type;
        public int Width;
        public int Height;
        public int WidthBytes;
        public ushort Planes;
        public ushort BitsPixel;
        public IntPtr Bits;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct IconInfo
    {
        [MarshalAs(UnmanagedType.Bool)]
        public bool IsIcon;
        public uint HotspotX;
        public uint HotspotY;
        public IntPtr MaskBitmap;
        public IntPtr ColorBitmap;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BitmapInfoHeader
    {
        public uint Size;
        public int Width;
        public int Height;
        public ushort Planes;
        public ushort BitCount;
        public uint Compression;
        public uint SizeImage;
        public int XPelsPerMeter;
        public int YPelsPerMeter;
        public uint ClrUsed;
        public uint ClrImportant;
    }

    [DllImport("gdi32.dll", EntryPoint = "GetObjectW", SetLastError = true)]
    private static extern int GetObjectW(IntPtr hgdiobj, int cbBuffer, out GdiBitmap lpvObject);

    [DllImport("gdi32.dll", SetLastError = true)]
    private static extern int GetDIBits(IntPtr hdc, IntPtr hbm, uint start, uint cLines, IntPtr lpvBits,
        ref BitmapInfoHeader lpbmi, uint usage);

    [DllImport("gdi32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool DeleteObject(IntPtr hObject);

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetIconInfo(IntPtr hIcon, out IconInfo piconinfo);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr GetDC(IntPtr hWnd);

    [DllImport("user32.dll")]
    private static extern int ReleaseDC(IntPtr hWnd, IntPtr hDC);
}

internal sealed class ShellItemImageNative : IShellItemImageNative
{
    public int Create(string target, Guid interfaceId, out IntPtr factory) =>
        SHCreateItemFromParsingName(target, IntPtr.Zero, ref interfaceId, out factory);

    public int GetImage(IntPtr factory, ShellImageSize size, uint flags, out IntPtr bitmap)
    {
        // IShellItemImageFactory derives directly from IUnknown; GetImage is native slot 3.
        var table = Marshal.ReadIntPtr(factory);
        var getImage = Marshal.GetDelegateForFunctionPointer<GetImageDelegate>(Marshal.ReadIntPtr(table, 3 * IntPtr.Size));
        return getImage(factory, size, flags, out bitmap);
    }

    public void Release(IntPtr factory) => _ = Marshal.Release(factory);
    public void DeleteBitmap(IntPtr bitmap) => _ = DeleteObject(bitmap);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int GetImageDelegate(IntPtr factory, ShellImageSize size, uint flags, out IntPtr bitmap);

    [DllImport("shell32.dll", CharSet = CharSet.Unicode, PreserveSig = true)]
    private static extern int SHCreateItemFromParsingName(string target, IntPtr bindContext,
        ref Guid interfaceId, out IntPtr factory);

    [DllImport("gdi32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool DeleteObject(IntPtr bitmap);
}
