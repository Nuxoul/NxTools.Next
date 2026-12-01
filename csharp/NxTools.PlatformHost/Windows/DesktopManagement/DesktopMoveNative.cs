using System.Runtime.InteropServices;

namespace NxTools.PlatformHost.Windows.DesktopManagement;

internal static class DesktopMoveNative
{
    private static readonly Guid FileOperationClass = new("3ad05575-8857-4850-9277-11b85bdb8e09");
    private static readonly Guid FileOperationInterface = typeof(IFileOperation).GUID;
    private static readonly Guid ShellItemInterface = typeof(IShellItem).GUID;

    internal const int InvalidArgument = unchecked((int)0x80070057);
    internal const int InvalidWindow = unchecked((int)0x80070578);
    internal const int WrongThread = unchecked((int)0x8001010e);
    internal const int Failed = unchecked((int)0x80004005);
    internal const int Cancelled = unchecked((int)0x800704c7);
    internal const int DirectoryRequired = unchecked((int)0x8007010b);
    internal const int SameFile = unchecked((int)0x80270003);
    internal const int DestinationSubtree = unchecked((int)0x80270009);
    internal const int AlreadyExists = unchecked((int)0x800700b7);
    internal const int UserIgnored = 0x00270005;

    // No linked companion elements (e.g. HTML sidecars). Fixture mode disables UI, hooks, undo and elevation.
    internal const uint NoConnectedElements = 0x00002000;
    internal const uint NoCopyHooks = 0x00800000;
    internal const uint NoUi = 0x00000614;
    internal const uint RenameOnCollision = 0x00000008;

    internal static bool IsCancellation(int hr) => hr is Cancelled or unchecked((int)0x80004004) or
        unchecked((int)0x80270000) or unchecked((int)0x80270001);

    internal static IFileOperation CreateOperation()
    {
        Check(CoCreateInstance(FileOperationClass, 0, 1, FileOperationInterface, out var operation));
        return operation;
    }

    internal static IShellItem CreateItem(string path)
    {
        Check(SHCreateItemFromParsingName(path, 0, ShellItemInterface, out var item));
        return item;
    }

    internal static void Check(int hr)
    {
        if (hr < 0) throw new COMException(null, hr);
    }

    internal static string? ReadPath(IShellItem? item)
    {
        if (item is null) return null;
        var hr = item.GetDisplayName(0x80058000, out var value); // SIGDN_FILESYSPATH
        try { return hr >= 0 ? Marshal.PtrToStringUni(value) : null; }
        finally { Marshal.FreeCoTaskMem(value); }
    }

    [DllImport("ole32.dll", ExactSpelling = true)]
    private static extern int CoCreateInstance(in Guid classId, nint outer, uint context, in Guid iid,
        [MarshalAs(UnmanagedType.Interface)] out IFileOperation operation);

    [DllImport("shell32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern int SHCreateItemFromParsingName(string path, nint bindContext, in Guid iid,
        [MarshalAs(UnmanagedType.Interface)] out IShellItem item);

    [DllImport("user32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    internal static extern bool IsWindow(nint hwnd);

    [ComImport, Guid("947aab5f-0a5c-4c13-b4d6-4bf7836fc9f8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    internal interface IFileOperation
    {
        [PreserveSig] int Advise(IProgressSink sink, out uint cookie);
        [PreserveSig] int Unadvise(uint cookie);
        [PreserveSig] int SetOperationFlags(uint flags);
        [PreserveSig] int SetProgressMessage([MarshalAs(UnmanagedType.LPWStr)] string message);
        [PreserveSig] int SetProgressDialog(nint dialog);
        [PreserveSig] int SetProperties(nint properties);
        [PreserveSig] int SetOwnerWindow(nint owner);
        [PreserveSig] int ApplyPropertiesToItem(IShellItem item);
        [PreserveSig] int ApplyPropertiesToItems(nint items);
        [PreserveSig] int RenameItem(IShellItem item, [MarshalAs(UnmanagedType.LPWStr)] string name, IProgressSink? sink);
        [PreserveSig] int RenameItems(nint items, [MarshalAs(UnmanagedType.LPWStr)] string name);
        [PreserveSig] int MoveItem(IShellItem item, IShellItem destination, [MarshalAs(UnmanagedType.LPWStr)] string? name, IProgressSink? sink);
        [PreserveSig] int MoveItems(nint items, IShellItem destination);
        [PreserveSig] int CopyItem(IShellItem item, IShellItem destination, [MarshalAs(UnmanagedType.LPWStr)] string? name, IProgressSink? sink);
        [PreserveSig] int CopyItems(nint items, IShellItem destination);
        [PreserveSig] int DeleteItem(IShellItem item, IProgressSink? sink);
        [PreserveSig] int DeleteItems(nint items);
        [PreserveSig] int NewItem(IShellItem folder, uint attributes, [MarshalAs(UnmanagedType.LPWStr)] string name,
            [MarshalAs(UnmanagedType.LPWStr)] string? template, IProgressSink? sink);
        [PreserveSig] int PerformOperations();
        [PreserveSig] int GetAnyOperationsAborted([MarshalAs(UnmanagedType.Bool)] out bool aborted);
    }

    [ComImport, Guid("43826d1e-e718-42ee-bc55-a1e261c37bfe"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    internal interface IShellItem
    {
        [PreserveSig] int BindToHandler(nint bindContext, in Guid handler, in Guid iid, out nint result);
        [PreserveSig] int GetParent(out IShellItem parent);
        [PreserveSig] int GetDisplayName(uint kind, out nint value);
        [PreserveSig] int GetAttributes(uint mask, out uint attributes);
        [PreserveSig] int Compare(IShellItem item, uint hint, out int order);
    }

    [ComImport, Guid("04b0f1a7-9490-44bc-96e1-4296a31252e2"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    internal interface IProgressSink
    {
        [PreserveSig] int StartOperations();
        [PreserveSig] int FinishOperations(int hr);
        [PreserveSig] int PreRenameItem(uint flags, IShellItem? item, [MarshalAs(UnmanagedType.LPWStr)] string? name);
        [PreserveSig] int PostRenameItem(uint flags, IShellItem? item, [MarshalAs(UnmanagedType.LPWStr)] string? name, int hr, IShellItem? created);
        [PreserveSig] int PreMoveItem(uint flags, IShellItem? item, IShellItem? folder, [MarshalAs(UnmanagedType.LPWStr)] string? name);
        [PreserveSig] int PostMoveItem(uint flags, IShellItem? item, IShellItem? folder, [MarshalAs(UnmanagedType.LPWStr)] string? name, int hr, IShellItem? created);
        [PreserveSig] int PreCopyItem(uint flags, IShellItem? item, IShellItem? folder, [MarshalAs(UnmanagedType.LPWStr)] string? name);
        [PreserveSig] int PostCopyItem(uint flags, IShellItem? item, IShellItem? folder, [MarshalAs(UnmanagedType.LPWStr)] string? name, int hr, IShellItem? created);
        [PreserveSig] int PreDeleteItem(uint flags, IShellItem? item);
        [PreserveSig] int PostDeleteItem(uint flags, IShellItem? item, int hr, IShellItem? created);
        [PreserveSig] int PreNewItem(uint flags, IShellItem? folder, [MarshalAs(UnmanagedType.LPWStr)] string? name);
        [PreserveSig] int PostNewItem(uint flags, IShellItem? folder, [MarshalAs(UnmanagedType.LPWStr)] string? name,
            [MarshalAs(UnmanagedType.LPWStr)] string? template, uint attributes, int hr, IShellItem? created);
        [PreserveSig] int UpdateProgress(uint total, uint completed);
        [PreserveSig] int ResetTimer();
        [PreserveSig] int PauseTimer();
        [PreserveSig] int ResumeTimer();
    }
}
