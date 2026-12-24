using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
using System.Text;
using System.Text.Json;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;
using NxTools.PlatformHost.Windows.DesktopManagement;
using ComDataObject = System.Runtime.InteropServices.ComTypes.IDataObject;

namespace NxTools.PlatformHost.Tests;

internal static class DesktopManagementDragTests
{
    internal static Task DragWireSeparatesBasketAndDownload()
    {
        var legacy = Parse(new { path = @"C:\fixture\download.bin", source_window_handle = 73L });
        Require(legacy.Path == @"C:\fixture\download.bin" && legacy.SourceWindowHandle == 73 &&
            legacy.Paths is null && !legacy.PreferMove, "Legacy drag lost its implicit single-file Copy policy.");

        string[] paths = [@"C:\fixture\folder", @"C:\fixture\file.txt"];
        var basket = Parse(new { paths, prefer_move = true, source_window_handle = 74L });
        Require(basket.Paths is { } vector && vector.SequenceEqual(paths) && basket.PreferMove &&
            basket.SourceWindowHandle == 74, "Basket wire did not retain ordered paths and Move policy.");

        Reject(new { paths, source_window_handle = 74L });
        Reject(new { path = paths[0], prefer_move = true, source_window_handle = 74L });
        Reject(new { paths = Array.Empty<string>(), prefer_move = true, source_window_handle = 74L });
        Reject(new { paths = new[] { paths[0], " " }, prefer_move = true, source_window_handle = 74L });
        Reject(new { path = "bad\0name", source_window_handle = 74L });
        Reject(new { paths, prefer_move = true, source_window_handle = 0L });
        Reject(new { paths, prefer_move = "not a bool", source_window_handle = 74L });
        Reject(new { paths = "not a vector", prefer_move = true, source_window_handle = 74L });
        return Task.CompletedTask;
    }

    internal static async Task OleOffersBasketVectorAndLegacyCopy()
    {
        using var fixture = new DragFixture();
        var paths = new[] { fixture.DirectoryPath, fixture.FilePath };
        var coordinator = new NativeFileDragCoordinator();
        // A zero HWND cannot reach any input API. A real directory must pass only basket validation.
        var basket = await coordinator.BeginAsync(new("", 0, paths, true), Guid.NewGuid(), CancellationToken.None);
        var legacy = await coordinator.BeginAsync(new(fixture.DirectoryPath, 0), Guid.NewGuid(), CancellationToken.None);
        Require(basket.Error == "The file-drag source window is no longer available." &&
            legacy.Error == "The completed download file no longer exists.", "Basket directories and legacy FileOnly were not distinguished.");

        Check(paths, true, 3, 2, 2);
        Check(paths, true, 3, 2, 1); // Explicit Copy.
        Check([fixture.FilePath], false, 1, 1, 1);
        Require(Directory.Exists(fixture.DirectoryPath) && File.Exists(fixture.FilePath),
            "The source deleted an item after the controlled target returned Move.");

        var text = NativeFileDragService.RunDragLoop([], false, IntPtr.Zero, CancellationToken.None,
            runLoop: (ComDataObject data, NativeFileDragService.IDropSource source, int allowedEffects, out int effect) =>
            {
                var files = new FORMATETC { cfFormat = 15, dwAspect = DVASPECT.DVASPECT_CONTENT, lindex = -1, tymed = TYMED.TYMED_HGLOBAL };
                Require(data.QueryGetData(ref files) != 0, "A text drag offered a file list.");
                ReadMedium(data, 13, handle =>
                {
                    var pointer = GlobalLock(handle);
                    Require(pointer != IntPtr.Zero, "Text medium could not be locked.");
                    try { Require(Marshal.PtrToStringUni(pointer) == "正文", "Dragged text changed."); }
                    finally { _ = GlobalUnlock(handle); }
                });
                effect = allowedEffects;
                return OleDrop;
            }, readLeftButton: () => unchecked((short)0x8000),
            payloads: [new(13, () => Encoding.Unicode.GetBytes("正文\0"))]);
        Require(text.Success, "A text drag did not complete.");

        static void Check(string[] paths, bool preferMove, int allowed, int preferred, int returnedEffect)
        {
            var result = NativeFileDragService.RunDragLoop(paths, preferMove, IntPtr.Zero, CancellationToken.None,
                runLoop: (ComDataObject data, NativeFileDragService.IDropSource source, int allowedEffects, out int effect) =>
                {
                    Require(allowedEffects == allowed, "Unexpected DoDragDrop allowed effects.");
                    ReadMedium(data, 15, handle =>
                    {
                        Require(DragQueryFile(handle, uint.MaxValue, null, 0) == paths.Length, "CF_HDROP path count changed.");
                        for (uint i = 0; i < paths.Length; i++)
                        {
                            var length = DragQueryFile(handle, i, null, 0);
                            var buffer = new StringBuilder(checked((int)length + 1));
                            Require(DragQueryFile(handle, i, buffer, length + 1) == length && buffer.ToString() == paths[i],
                                "CF_HDROP path or ordering changed.");
                        }
                    });
                    var preferredFormat = RegisterClipboardFormat("Preferred DropEffect");
                    Require(preferredFormat != 0, "Preferred DropEffect format was unavailable.");
                    ReadMedium(data, preferredFormat, handle =>
                    {
                        var pointer = GlobalLock(handle);
                        Require(pointer != IntPtr.Zero, "Preferred effect medium could not be locked.");
                        try { Require(Marshal.ReadInt32(pointer) == preferred, "Preferred DropEffect changed."); }
                        finally { _ = GlobalUnlock(handle); }
                    });
                    effect = returnedEffect;
                    return 0x00040100;
                }, readLeftButton: () => unchecked((short)0x8000));
            using var data = JsonDocument.Parse(result.Data!);
            Require(result.Success && data.RootElement.GetProperty("status").GetString() == "dropped" &&
                data.RootElement.GetProperty("drop_effect").GetInt32() == returnedEffect &&
                data.RootElement.GetProperty("hresult").GetInt32() == 0x00040100, "Native exit facts changed.");
        }
    }

    internal static async Task ConnectionCancelRetainsStaUntilOleExit()
    {
        var deadline = TimeSpan.FromSeconds(10);
        using var stop = new CancellationTokenSource();
        using var inspect = new ManualResetEventSlim();
        using var release = new ManualResetEventSlim();
        var entered = new TaskCompletionSource<ApartmentState>(TaskCreationOptions.RunContinuationsAsynchronously);
        var observed = new TaskCompletionSource<int>(TaskCreationOptions.RunContinuationsAsynchronously);
        var command = new BeginFileDragCommand(@"C:\fixture\file.txt", 73);
        var dragId = Guid.NewGuid();
        var coordinator = new NativeFileDragCoordinator(operation: (request, id, _) =>
        {
            if (id != dragId) return new WindowsCommandResult(true);
            return NativeFileDragService.RunDragLoop([request.Path], false, IntPtr.Zero, stop.Token,
                runLoop: (ComDataObject data, NativeFileDragService.IDropSource source, int allowed, out int effect) =>
                {
                    Require(source.QueryContinueDrag(false, 1) == 0, "Held gesture did not enter OLE.");
                    entered.TrySetResult(Thread.CurrentThread.GetApartmentState());
                    Require(inspect.Wait(deadline), "Cancel observation was not released.");
                    var hr = source.QueryContinueDrag(false, 1);
                    observed.TrySetResult(hr);
                    Require(release.Wait(deadline), "OLE exit was not released.");
                    effect = 0;
                    return hr;
                }, readLeftButton: () => unchecked((short)0x8000));
        });

        var drag = coordinator.BeginAsync(command, dragId, stop.Token);
        try
        {
            Require(await entered.Task.WaitAsync(deadline) == ApartmentState.STA, "OLE drag did not run on the original STA worker.");
            stop.Cancel();
            inspect.Set();
            Require(await observed.Task.WaitAsync(deadline) == 0x00040101, "The held OLE source ignored connection cancellation.");
            var busy = await coordinator.BeginAsync(command, Guid.NewGuid(), CancellationToken.None).WaitAsync(deadline);
            Require(!busy.Success && !drag.IsCompleted, "Cancel released the slot before OLE returned.");
        }
        finally
        {
            inspect.Set();
            release.Set();
            await drag.WaitAsync(deadline);
        }
        var result = await drag;
        using var data = JsonDocument.Parse(result.Data!);
        Require(result.Success && data.RootElement.GetProperty("status").GetString() == "cancelled" &&
            data.RootElement.GetProperty("drop_effect").GetInt32() == 0 &&
            data.RootElement.GetProperty("hresult").GetInt32() == 0x00040101, "OLE cancellation exit facts changed.");
        Require((await coordinator.BeginAsync(command, Guid.NewGuid(), CancellationToken.None).WaitAsync(deadline)).Success,
            "OLE exit did not release the original slot.");
    }

    internal static Task ReleasedGestureDoesNotEnterOle()
    {
        var paths = new[] { @"C:\fixture\artifact.txt" };
        var reads = 0;
        var result = NativeFileDragService.RunDragLoop(paths, false, IntPtr.Zero, CancellationToken.None,
            runLoop: (ComDataObject data, NativeFileDragService.IDropSource source, int allowed, out int effect) =>
                throw new InvalidOperationException("OLE entered after the button was released during preparation."),
            readLeftButton: () => ++reads == 1 ? unchecked((short)0x8000) : (short)0);
        using var cancelled = JsonDocument.Parse(result.Data!);
        Require(result.Success && result.NativeErrorCode is null &&
            cancelled.RootElement.GetProperty("status").GetString() == "cancelled" &&
            cancelled.RootElement.GetProperty("drop_effect").GetInt32() == 0 &&
            cancelled.RootElement.GetProperty("hresult").ValueKind == JsonValueKind.Null,
            "A released gesture must not invent an OLE result.");

        const int oleFailure = unchecked((int)0x80040101);
        var failed = NativeFileDragService.RunDragLoop(paths, false, IntPtr.Zero, CancellationToken.None,
            runLoop: (ComDataObject data, NativeFileDragService.IDropSource source, int allowed, out int effect) =>
            {
                effect = 0;
                return oleFailure;
            }, readLeftButton: () => unchecked((short)0x8000));
        using var data = JsonDocument.Parse(failed.Data!);
        Require(!failed.Success && failed.NativeErrorCode == oleFailure &&
            data.RootElement.GetProperty("status").GetString() == "failed" &&
            data.RootElement.GetProperty("hresult").GetInt32() == oleFailure,
            "The original OLE HRESULT was not projected into the terminal result.");
        return Task.CompletedTask;
    }

    internal static Task OwnedComTargetRoutesBasketAndExternalDrops() => FloatingAssistantInputTests.OnSta(() =>
    {
        foreach (var route in Enum.GetValues<ReceiveRoute>()) CheckReceiver(route);
    });

    private const uint CopyEffect = 1;
    private const uint MoveEffect = 2;
    private const uint ControlKey = 8;
    private const int OleDrop = 0x00040100;
    private const int OleCancel = 0x00040101;
    private const int TargetFailure = unchecked((int)0x80070005);
    private const string NestedFile = "nested.txt";
    private enum ReceiveRoute { Reorder, OtherBasket, ExternalMove, ExternalCopy, ExternalPartial, Cancel, Reject, Fail }

    private static void CheckReceiver(ReceiveRoute route)
    {
        using var fixture = new DragFixture();
        var paths = new[] { fixture.DirectoryPath, fixture.FilePath };
        File.WriteAllText(Path.Combine(paths[0], NestedFile), "nested content");
        var destination = Directory.CreateDirectory(Path.Combine(Path.GetDirectoryName(paths[0])!, "receiver")).FullName;
        var finalPaths = paths.Select(path => Path.Combine(destination, Path.GetFileName(path))).ToArray();
        if (route == ReceiveRoute.ExternalPartial) File.WriteAllText(finalPaths[1], "existing target");
        var reorder = paths.Reverse().ToArray();
        string[]? deferred = null;
        var target = new OwnedDropTarget(route, (offered, effect) =>
        {
            Require(offered.SequenceEqual(paths), "Receiver did not get the exact ordered fixture selection.");
            switch (route)
            {
                case ReceiveRoute.Reorder:
                    reorder = offered;
                    return 0;
                case ReceiveRoute.OtherBasket:
                    deferred = offered; // GPUI COPY is a receipt; the application move is a separate action.
                    return 0;
                case ReceiveRoute.ExternalMove:
                case ReceiveRoute.ExternalPartial:
                    CheckMove(offered, destination, finalPaths, route == ReceiveRoute.ExternalPartial);
                    return 0;
                case ReceiveRoute.ExternalCopy:
                    Require(effect == CopyEffect, "Explicit receiver Copy did not override preferred Move.");
                    Directory.CreateDirectory(finalPaths[0]);
                    File.Copy(Path.Combine(offered[0], NestedFile), Path.Combine(finalPaths[0], NestedFile));
                    File.Copy(offered[1], finalPaths[1]);
                    return 0;
                case ReceiveRoute.Fail:
                    return TargetFailure;
                default:
                    throw new InvalidOperationException("An inactive target must not receive a drop.");
            }
        });

        var button = unchecked((short)0x8000);
        var result = NativeFileDragService.RunDragLoop(paths, true, IntPtr.Zero, CancellationToken.None,
            runLoop: (ComDataObject data, NativeFileDragService.IDropSource source, int allowedEffects, out int effect) =>
            {
                Require(allowedEffects == (CopyEffect | MoveEffect), "Basket source did not allow Copy and Move.");
                Require(source.QueryContinueDrag(false, 1) == 0, "Source did not continue while held.");
                return ReceiveThroughCom(target, data, source, route, (uint)allowedEffects, () => button = 0, out effect);
            }, readLeftButton: () => button);

        var expectedEffect = route switch
        {
            ReceiveRoute.Reorder or ReceiveRoute.OtherBasket or ReceiveRoute.ExternalCopy => CopyEffect,
            ReceiveRoute.ExternalMove or ReceiveRoute.ExternalPartial => MoveEffect,
            _ => 0u,
        };
        var expectedHr = route switch { ReceiveRoute.Cancel => OleCancel, ReceiveRoute.Fail => TargetFailure, _ => OleDrop };
        var expectedStatus = route switch { ReceiveRoute.Cancel => "cancelled", ReceiveRoute.Fail => "failed", _ => "dropped" };
        using var terminal = JsonDocument.Parse(result.Data!);
        Require(result.Success == (route != ReceiveRoute.Fail) &&
            result.NativeErrorCode == (route == ReceiveRoute.Fail ? (int?)TargetFailure : null) &&
            terminal.RootElement.GetProperty("status").GetString() == expectedStatus &&
            terminal.RootElement.GetProperty("drop_effect").GetUInt32() == expectedEffect &&
            terminal.RootElement.GetProperty("hresult").GetInt32() == expectedHr,
            $"Wrong controlled OLE terminal for {route}.");
        Require(target.PreferredEffect == MoveEffect && target.DropCount == (route is ReceiveRoute.Cancel or ReceiveRoute.Reject ? 0 : 1),
            "Target did not consume the preferred effect or apply exactly one admitted drop.");

        if (route == ReceiveRoute.Reorder) Require(reorder.SequenceEqual(paths), "Reorder did not use the received path order.");
        if (route == ReceiveRoute.OtherBasket)
        {
            Require(Directory.Exists(paths[0]) && File.Exists(paths[1]) && !Directory.EnumerateFileSystemEntries(destination).Any(),
                "A Copy transport receipt mutated files before the application move.");
            Require(deferred is not null, "Other basket did not retain the received selection.");
            CheckMove(deferred!, destination, finalPaths, partial: false);
        }

        var folderMoved = route is ReceiveRoute.OtherBasket or ReceiveRoute.ExternalMove or ReceiveRoute.ExternalPartial;
        var fileMoved = route is ReceiveRoute.OtherBasket or ReceiveRoute.ExternalMove;
        var copied = route == ReceiveRoute.ExternalCopy;
        Require(Directory.Exists(paths[0]) == !folderMoved && Directory.Exists(finalPaths[0]) == (folderMoved || copied),
            $"Source/destination directory state disagrees with {route}.");
        if (!folderMoved) Require(File.ReadAllText(Path.Combine(paths[0], NestedFile)) == "nested content", "Source directory content changed.");
        if (folderMoved || copied) Require(File.ReadAllText(Path.Combine(finalPaths[0], NestedFile)) == "nested content", "Target directory content changed.");
        Require(File.Exists(paths[1]) == !fileMoved && File.Exists(finalPaths[1]) == (fileMoved || copied || route == ReceiveRoute.ExternalPartial),
            $"Source/destination file state disagrees with {route}.");
        if (!fileMoved) Require(File.ReadAllText(paths[1]) == "drag fixture", "An untouched source was modified or deleted.");
        if (fileMoved || copied) Require(File.ReadAllText(finalPaths[1]) == "drag fixture", "Target file content changed.");
        if (route == ReceiveRoute.ExternalPartial) Require(File.ReadAllText(finalPaths[1]) == "existing target", "Partial Move replaced a conflicting file.");
        Require(Directory.EnumerateFileSystemEntries(destination).Count() == (folderMoved || copied ? 2 : 0),
            $"Unexpected output at the {route} receiver.");
    }

    private static void CheckMove(string[] offered, string destination, string[] finalPaths, bool partial)
    {
        var result = DesktopMoveService.Move(
            new(Guid.NewGuid(), Guid.NewGuid(), 1, 0, offered, destination, false), CancellationToken.None);
        Require(result.Items.Count == 2 && result.Outcome == (partial ? "partial" : "moved") &&
            result.Items[0] is { Outcome: "moved" } folder && folder.Source == offered[0] && folder.Destination == finalPaths[0] &&
            result.Items[1].Source == offered[1] && (partial
                ? result.Items[1] is { Outcome: "skipped", Destination: null, NativeErrorCode: unchecked((int)0x800700b7) }
                : result.Items[1].Outcome == "moved" && result.Items[1].Destination == finalPaths[1]),
            "The owned Shell receiver did not report the actual member results.");
    }

    // Invoke the real IDropTarget vtable with the production IDataObject CCW; no HWND registration,
    // system OLE dispatch, physical pointer, or generated input is involved in this transport.
    private static int ReceiveThroughCom(OwnedDropTarget target, ComDataObject data, NativeFileDragService.IDropSource source,
        ReceiveRoute route, uint allowed, Action releaseButton, out int effect)
    {
        var receiver = Marshal.GetComInterfaceForObject(target, typeof(IFloatingAssistantDropTarget));
        var offer = IntPtr.Zero;
        effect = 0;
        try
        {
            offer = Marshal.GetComInterfaceForObject(data, typeof(ComDataObject));
            var vtable = Marshal.ReadIntPtr(receiver);
            T Slot<T>(int index) where T : Delegate => Marshal.GetDelegateForFunctionPointer<T>(Marshal.ReadIntPtr(vtable, index * IntPtr.Size));
            var keys = route == ReceiveRoute.ExternalCopy ? ControlKey : 0;
            var offeredEffect = allowed;
            Require(Slot<ReceiveDropAbi>(3)(receiver, offer, keys | 1, default, ref offeredEffect) == 0, "IDropTarget.DragEnter failed.");
            Require((offeredEffect == 0) == (route == ReceiveRoute.Reject), "Receiver admitted or rejected the wrong offer.");
            Require(target.DropCount == 0, "DragEnter must not execute the drop.");

            if (route == ReceiveRoute.Cancel)
            {
                var cancelled = source.QueryContinueDrag(true, 1);
                Require(cancelled == OleCancel && Slot<ReceiveLeaveAbi>(5)(receiver) == 0, "Escape did not retire the offer.");
                return cancelled;
            }

            var overEffect = allowed;
            if (offeredEffect != 0)
                Require(Slot<ReceiveOverAbi>(4)(receiver, keys | 1, default, ref overEffect) == 0 && overEffect == offeredEffect &&
                    target.DropCount == 0, "DragOver changed the decision or executed the drop.");
            releaseButton();
            var dropped = source.QueryContinueDrag(false, (int)keys);
            Require(dropped == OleDrop, "Source did not finish on release.");
            if (offeredEffect == 0) return dropped; // DROP + NONE is not a receipt of any file work.

            var committedEffect = allowed;
            var hr = Slot<ReceiveDropAbi>(6)(receiver, offer, keys, default, ref committedEffect);
            effect = (int)committedEffect;
            return hr == 0 ? dropped : hr;
        }
        finally
        {
            if (offer != IntPtr.Zero) Marshal.Release(offer);
            Marshal.Release(receiver);
        }
    }

    [ComVisible(true), ClassInterface(ClassInterfaceType.None)]
    private sealed class OwnedDropTarget(ReceiveRoute route, Func<string[], uint, int> receive) : IFloatingAssistantDropTarget
    {
        private uint admitted;
        internal uint PreferredEffect { get; private set; }
        internal int DropCount { get; private set; }

        public int DragEnter(ComDataObject data, uint keys, FloatingAssistantDropPoint point, ref uint effect)
        {
            var format = RegisterClipboardFormat("Preferred DropEffect");
            Require(format != 0, "Preferred DropEffect format was unavailable.");
            ReadMedium(data, format, handle =>
            {
                var pointer = GlobalLock(handle);
                Require(pointer != IntPtr.Zero, "Preferred effect HGLOBAL was not readable.");
                try { PreferredEffect = unchecked((uint)Marshal.ReadInt32(pointer)); }
                finally { _ = GlobalUnlock(handle); }
            });
            admitted = route switch
            {
                ReceiveRoute.Reject => 0,
                ReceiveRoute.Reorder or ReceiveRoute.OtherBasket => effect & CopyEffect,
                _ => effect & ((keys & ControlKey) != 0 ? CopyEffect : PreferredEffect),
            };
            effect = admitted;
            return 0;
        }

        public int DragOver(uint keys, FloatingAssistantDropPoint point, ref uint effect) { effect &= admitted; return 0; }
        public int DragLeave() { admitted = 0; return 0; }

        public int Drop(ComDataObject data, uint keys, FloatingAssistantDropPoint point, ref uint effect)
        {
            var selectedEffect = effect & admitted;
            admitted = effect = 0;
            if (selectedEffect == 0) return 0;

            var paths = new string[2];
            ReadMedium(data, 15, handle =>
            {
                Require(DragQueryFile(handle, uint.MaxValue, null, 0) == paths.Length, "Receiver CF_HDROP count changed.");
                for (uint index = 0; index < paths.Length; index++)
                {
                    var length = DragQueryFile(handle, index, null, 0);
                    var buffer = new StringBuilder(checked((int)length + 1));
                    Require(length > 0 && DragQueryFile(handle, index, buffer, length + 1) == length, "Receiver CF_HDROP path was unreadable.");
                    paths[index] = buffer.ToString();
                }
            });
            DropCount++;
            var hr = receive(paths, selectedEffect);
            if (hr == 0) effect = selectedEffect;
            return hr;
        }
    }

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int ReceiveDropAbi(IntPtr self, IntPtr data, uint keys, FloatingAssistantDropPoint point, ref uint effect);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int ReceiveOverAbi(IntPtr self, uint keys, FloatingAssistantDropPoint point, ref uint effect);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int ReceiveLeaveAbi(IntPtr self);

    private static void ReadMedium(ComDataObject owner, short formatId, Action<IntPtr> read)
    {
        var format = new FORMATETC { cfFormat = formatId, dwAspect = DVASPECT.DVASPECT_CONTENT, lindex = -1, tymed = TYMED.TYMED_HGLOBAL };
        Require(owner.QueryGetData(ref format) == 0, "Expected drag format is missing.");
        owner.GetData(ref format, out var medium);
        try
        {
            Require(medium.tymed == TYMED.TYMED_HGLOBAL && medium.unionmember != IntPtr.Zero && medium.pUnkForRelease is null,
                "Expected receiver-owned HGLOBAL medium.");
            read(medium.unionmember);
        }
        finally { ReleaseStgMedium(ref medium); }
    }

    private sealed class DragFixture : IDisposable
    {
        private readonly string root;
        internal string DirectoryPath { get; }
        internal string FilePath { get; }

        internal DragFixture()
        {
            var scratch = Environment.GetEnvironmentVariable("PI_SCRATCH_DIR");
            if (string.IsNullOrWhiteSpace(scratch) || !Path.IsPathFullyQualified(scratch) || !Directory.Exists(scratch))
                throw new TestSkippedException("An existing PI_SCRATCH_DIR is required for the drag fixture.");
            root = Path.Combine(scratch, $"desktop-drag-{Guid.NewGuid():N}");
            DirectoryPath = Directory.CreateDirectory(Path.Combine(root, "目录")).FullName;
            FilePath = Path.Combine(root, "示例.txt");
            File.WriteAllText(FilePath, "drag fixture");
        }

        public void Dispose() => Directory.Delete(root, recursive: true);
    }

    [DllImport("shell32.dll", EntryPoint = "DragQueryFileW", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern uint DragQueryFile(IntPtr drop, uint index, StringBuilder? path, uint capacity);

    [DllImport("user32.dll", EntryPoint = "RegisterClipboardFormatW", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern short RegisterClipboardFormat(string format);

    [DllImport("kernel32.dll")]
    private static extern IntPtr GlobalLock(IntPtr memory);

    [DllImport("kernel32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GlobalUnlock(IntPtr memory);

    [DllImport("ole32.dll")]
    private static extern void ReleaseStgMedium(ref STGMEDIUM medium);

    private static BeginFileDragCommand Parse(object data) =>
        PlatformCommandParser.ParseBeginFileDrag(ProtocolEnvelope.Create("platform_command", new { command = "begin_file_drag", data }));

    private static void Reject(object data)
    {
        try { _ = Parse(data); }
        catch (InvalidDataException) { return; }
        throw new InvalidOperationException("Invalid file drag wire was accepted.");
    }

    private static void Require(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }
}
