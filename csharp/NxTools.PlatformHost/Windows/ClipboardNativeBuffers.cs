using System.Buffers;
using System.Runtime.InteropServices;

namespace NxTools.PlatformHost.Windows;

// Owns the clipboard payloads of one capture or one native write outside the managed heap.
// Multi-megabyte bitmaps would otherwise land on the LOH and stay committed until an idle
// process happens to run a Gen2 collection. Every buffer lives exactly until its owner is
// disposed; spans and streams obtained from a buffer must not outlive that owner.
internal sealed class ClipboardNativeBuffers : IDisposable
{
    private List<NativeBuffer> buffers = [];

    internal int Count => buffers.Count;

    internal Memory<byte> Allocate(int length)
    {
        ArgumentOutOfRangeException.ThrowIfNegative(length);
        if (length == 0) return Memory<byte>.Empty;
        var buffer = new NativeBuffer(length);
        buffers.Add(buffer);
        return buffer.Memory;
    }

    internal ReadOnlyMemory<byte> Copy(IntPtr source, int length)
    {
        var target = Allocate(length);
        CopyFrom(source, target.Span);
        return target;
    }

    internal ReadOnlyMemory<byte> ReadFile(string path)
    {
        using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read,
            bufferSize: 1, FileOptions.SequentialScan);
        var target = Allocate(checked((int)stream.Length));
        stream.ReadExactly(target.Span);
        return target;
    }

    internal static void WriteFile(string path, ReadOnlyMemory<byte> data)
    {
        using var stream = new FileStream(path, FileMode.Create, FileAccess.Write, FileShare.Read, bufferSize: 1);
        stream.Write(data.Span);
    }

    internal static Stream OpenRead(ReadOnlyMemory<byte> data)
    {
        if (MemoryMarshal.TryGetArray(data, out var segment))
            return new MemoryStream(segment.Array!, segment.Offset, segment.Count, writable: false);
        return PinnedReadStream.Open(data);
    }

    internal static unsafe void CopyTo(ReadOnlySpan<byte> source, IntPtr destination) =>
        source.CopyTo(new Span<byte>((void*)destination, source.Length));

    internal static unsafe void CopyFrom(IntPtr source, Span<byte> destination) =>
        new ReadOnlySpan<byte>((void*)source, destination.Length).CopyTo(destination);

    internal static bool IsNative(ReadOnlyMemory<byte> data) =>
        MemoryMarshal.TryGetMemoryManager<byte, NativeBuffer>(data, out _);

    internal ClipboardNativeBuffers Detach()
    {
        var next = new ClipboardNativeBuffers { buffers = buffers };
        buffers = [];
        return next;
    }

    public void Dispose()
    {
        foreach (var buffer in buffers) ((IDisposable)buffer).Dispose();
        buffers.Clear();
    }

    private sealed unsafe class NativeBuffer(int length) : MemoryManager<byte>
    {
        private byte* pointer = (byte*)NativeMemory.Alloc((nuint)length);

        public override Span<byte> GetSpan() => pointer is null
            ? throw new ObjectDisposedException(nameof(ClipboardNativeBuffers))
            : new(pointer, length);

        public override MemoryHandle Pin(int elementIndex = 0)
        {
            if (pointer is null) throw new ObjectDisposedException(nameof(ClipboardNativeBuffers));
            if ((uint)elementIndex > (uint)length) throw new ArgumentOutOfRangeException(nameof(elementIndex));
            return new MemoryHandle(pointer + elementIndex);
        }

        public override void Unpin() { }

        protected override void Dispose(bool disposing)
        {
            if (pointer is null) return;
            NativeMemory.Free(pointer);
            pointer = null;
        }
    }

    private sealed unsafe class PinnedReadStream : UnmanagedMemoryStream
    {
        private MemoryHandle pin;

        private PinnedReadStream(MemoryHandle pin, int length) : base((byte*)pin.Pointer, length) => this.pin = pin;

        internal static PinnedReadStream Open(ReadOnlyMemory<byte> data)
        {
            var pin = data.Pin();
            try { return new PinnedReadStream(pin, data.Length); }
            catch { pin.Dispose(); throw; }
        }

        protected override void Dispose(bool disposing)
        {
            base.Dispose(disposing);
            pin.Dispose();
        }
    }
}
