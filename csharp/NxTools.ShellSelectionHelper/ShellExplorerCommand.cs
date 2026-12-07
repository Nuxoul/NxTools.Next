using System.Runtime.InteropServices;

namespace NxTools.ShellSelectionHelper;

// Windows SDK ShObjIdl_core.idl IExplorerCommand supplies the selection during both
// title query and invocation. The original local-server identity/lifetime owns both.
internal sealed partial class ArchiveSelectionCommand : IExplorerCommand
{
    private const uint SfgaoFolder = 0x20000000;
    private const uint EcsEnabled = 0;
    private const uint EcsDisabled = 1;
    private const uint EcsHidden = 2;
    private const uint EcfDefault = 0;
    private const uint EcfHasSubCommands = 1;
    private const int SFalse = 1;
    private const int ENotImpl = unchecked((int)0x80004001);
    private const int EPointer = unchecked((int)0x80004003);
    private const int EInvalidArg = unchecked((int)0x80070057);

    internal bool IsQuickCreate => !_isRoot && _verb is ShellVerb.CompressZip or ShellVerb.CompressSevenZ;

    public int GetTitle(IShellItemArray? selection, out IntPtr title)
    {
        title = IntPtr.Zero;
        if (_isRoot)
        {
            title = Marshal.StringToCoTaskMemUni("NxTools");
            return SOk;
        }
        var selected = ShellSelectionReader.Read(selection);
        if (!selected.Succeeded) return selected.NativeError < 0 ? selected.NativeError : EFail;
        string label;
        if (IsQuickCreate)
        {
            var name = QuickCreateBaseName(selection!, selected.Paths, out var hr);
            if (hr < 0) return hr;
            if (string.IsNullOrEmpty(name)) return EFail;
            label = $"压缩为“{name}.{(_verb == ShellVerb.CompressZip ? "zip" : "7z")}”";
        }
        else
        {
            label = _verb switch
            {
                ShellVerb.Open => "使用 NxTools 打开",
                ShellVerb.ExtractSmart => "智能解压",
                ShellVerb.ExtractHere => "解压到此处",
                ShellVerb.ExtractName => "解压到同名文件夹",
                ShellVerb.ExtractDialog => "解压到…",
                ShellVerb.Test => "测试压缩包",
                _ => "新建压缩包…",
            };
        }
        title = Marshal.StringToCoTaskMemUni(label);
        return SOk;
    }

    public int GetIcon(IShellItemArray? selection, out IntPtr icon)
    {
        icon = IntPtr.Zero;
        var desktopPath = Path.Combine(AppContext.BaseDirectory, HelperIdentity.DesktopExecutableName);
        if (!File.Exists(desktopPath)) return SFalse;
        icon = Marshal.StringToCoTaskMemUni($"{desktopPath},-2");
        return SOk;
    }

    public int GetToolTip(IShellItemArray? selection, out IntPtr tooltip)
    {
        var text = _isRoot
            ? "NxTools 压缩与解压"
            : _verb switch
            {
                ShellVerb.Open => "使用 NxTools 压缩包浏览器打开",
                ShellVerb.ExtractSmart => "智能判断并解压压缩包",
                ShellVerb.ExtractHere => "直接解压到当前文件夹",
                ShellVerb.ExtractName => "解压到与压缩包同名的文件夹",
                ShellVerb.ExtractDialog => "选择目录并设置解压选项",
                ShellVerb.Test => "校验压缩包完整性",
                ShellVerb.CompressZip => "将选中项目快速压缩为 .zip",
                ShellVerb.CompressSevenZ => "将选中项目快速压缩为 .7z",
                _ => "打开新建压缩包选项",
            };
        tooltip = Marshal.StringToCoTaskMemUni(text);
        return SOk;
    }

    public int GetCanonicalName(out Guid name)
    {
        name = _isRoot ? HelperIdentity.RootCommandClsid : HelperIdentity.VerbClasses[_verb];
        return SOk;
    }

    public int GetState(IShellItemArray? selection, bool slow, out uint state)
    {
        state = EcsHidden; // ECS_HIDDEN until a bounded selection is supplied.
        var profile = _profileProvider();
        if (_isRoot)
        {
            if (profile is { Enabled: false }) return SOk;
            var effective = profile ?? Win11MenuProfile.DefaultRecommended;
            var verbs = ResolveConfiguredVerbs(effective);
            if (verbs.Count == 0) return SOk;
            if (selection is null)
            {
                state = EcsEnabled;
                return SOk;
            }
            var selected = ShellSelectionReader.Read(selection);
            if (!selected.Succeeded) return SOk;
            var hasCreate = verbs.Any(IsCreationVerb);
            if (hasCreate)
            {
                state = EcsEnabled;
                return SOk;
            }
            var hasArchiveVerb = verbs.Any(verb => !IsCreationVerb(verb) && VerbAccepts(verb, selected.Paths.Count));
            if (hasArchiveVerb && AllItemsMatchExtensions(selection, selected.Paths, effective.Extensions))
                state = EcsEnabled;
            return SOk;
        }
        if (selection is null) return SOk;
        var hr = selection.GetCount(out var count);
        if (hr < 0) return hr;
        if (count is > 0 and <= ShellSelectionReader.MaxPaths && VerbAccepts(_verb, (int)count))
        {
            if (profile is not null)
            {
                if (!profile.Enabled) return SOk;
                var wire = WireName(_verb);
                if (!profile.MenuCommands.Contains(wire, StringComparer.Ordinal)) return SOk;
                if (!IsCreationVerb(_verb))
                {
                    var selected = ShellSelectionReader.Read(selection);
                    if (!selected.Succeeded || !AllItemsMatchExtensions(selection, selected.Paths, profile.Extensions))
                        return SOk;
                }
            }
            state = Volatile.Read(ref _executed) == 0 ? EcsEnabled : EcsDisabled;
        }
        return SOk;
    }

    private static bool IsCreationVerb(ShellVerb verb) =>
        verb is ShellVerb.Compress or ShellVerb.CompressZip or ShellVerb.CompressSevenZ;

    private static string WireName(ShellVerb verb) => verb switch
    {
        ShellVerb.Open => "open",
        ShellVerb.ExtractSmart => "extract_smart",
        ShellVerb.ExtractHere => "extract_here",
        ShellVerb.ExtractName => "extract_name",
        ShellVerb.ExtractDialog => "extract_dialog",
        ShellVerb.Test => "test",
        ShellVerb.CompressZip => "create_zip",
        ShellVerb.CompressSevenZ => "create_7z",
        _ => "create",
    };

    private static IReadOnlyList<ShellVerb> ResolveConfiguredVerbs(Win11MenuProfile profile)
    {
        var verbs = new List<ShellVerb>();
        foreach (var wire in profile.MenuCommands)
        {
            if (HelperIdentity.TryVerbFromWireName(wire, out var verb) && !verbs.Contains(verb))
                verbs.Add(verb);
        }
        return verbs;
    }

    private static bool AllItemsMatchExtensions(
        IShellItemArray selection,
        IReadOnlyList<string> paths,
        IReadOnlyList<string> allowedExtensions)
    {
        if (allowedExtensions.Count == 0 || paths.Count == 0) return false;
        for (uint index = 0; index < paths.Count; index++)
        {
            var hr = selection.GetItemAt(index, out var item);
            if (hr < 0 || item is null) return false;
            try
            {
                hr = item.GetAttributes(SfgaoFolder, out var attributes);
                if (hr < 0 || (attributes & SfgaoFolder) != 0) return false;
            }
            finally
            {
                if (Marshal.IsComObject(item)) Marshal.ReleaseComObject(item);
            }
            var ext = Path.GetExtension(paths[(int)index]);
            if (string.IsNullOrEmpty(ext) || !allowedExtensions.Contains(ext, StringComparer.OrdinalIgnoreCase))
                return false;
        }
        return true;
    }

    private static string? QuickCreateBaseName(IShellItemArray selection, IReadOnlyList<string> paths, out int hr)
    {
        hr = SOk;
        if (paths.Count > 1)
        {
            var parent = Path.GetDirectoryName(paths[0].TrimEnd('\\', '/'));
            if (!string.IsNullOrEmpty(parent) &&
                paths.Skip(1).All(path => string.Equals(
                    Path.GetDirectoryName(path.TrimEnd('\\', '/')),
                    parent,
                    StringComparison.OrdinalIgnoreCase)))
            {
                var trimmedParent = parent.TrimEnd('\\', '/');
                var root = Path.GetPathRoot(parent)?.TrimEnd('\\', '/');
                if (!string.Equals(trimmedParent, root, StringComparison.OrdinalIgnoreCase))
                {
                    var folder = Path.GetFileName(trimmedParent);
                    if (!string.IsNullOrEmpty(folder)) return folder;
                }
            }
        }
        hr = selection.GetItemAt(0, out var item);
        if (hr < 0 || item is null) return null;
        uint attributes;
        try { hr = item.GetAttributes(SfgaoFolder, out attributes); }
        finally { if (Marshal.IsComObject(item)) Marshal.ReleaseComObject(item); }
        if (hr < 0) return null;
        var name = Path.GetFileName(paths[0].TrimEnd('\\', '/'));
        var extension = name.LastIndexOf('.');
        if ((attributes & SfgaoFolder) == 0 && extension > 0) name = name[..extension];
        return name;
    }

    public int Invoke(IShellItemArray? selection, IntPtr bindContext)
    {
        if (_isRoot) return EFail;
        var hr = SetSelection(selection);
        return hr < 0 ? hr : Execute();
    }

    public int GetFlags(out uint flags)
    {
        flags = _isRoot ? EcfHasSubCommands : EcfDefault;
        return SOk;
    }

    public int EnumSubCommands(out IntPtr commands)
    {
        commands = IntPtr.Zero;
        if (!_isRoot || _subCommandFactory is null) return ENotImpl;
        var profile = _profileProvider();
        if (profile is { Enabled: false }) return EFail;
        var verbs = ResolveConfiguredVerbs(profile ?? Win11MenuProfile.DefaultRecommended);
        var enumerator = new ExplorerCommandEnumerator(verbs, _subCommandFactory);
        var unknown = ExplorerCommandEnumeratorIdentity.Create(enumerator);
        try
        {
            var iid = typeof(IEnumExplorerCommand).GUID;
            return Marshal.QueryInterface(unknown, in iid, out commands);
        }
        finally
        {
            Marshal.Release(unknown);
        }
    }

    internal sealed class ExplorerCommandEnumerator(
        IReadOnlyList<ShellVerb> verbs,
        Func<ShellVerb, ArchiveSelectionCommand?> factory,
        int index = 0)
    {
        private int _index = index;

        public int Next(uint celt, IntPtr rgelt, IntPtr pceltFetched)
        {
            if (rgelt == IntPtr.Zero) return EPointer;
            if (celt > 1 && pceltFetched == IntPtr.Zero) return EInvalidArg;
            if (celt == 0)
            {
                if (pceltFetched != IntPtr.Zero) Marshal.WriteInt32(pceltFetched, 0);
                return SOk;
            }

            var fetched = 0;
            var iid = typeof(IExplorerCommand).GUID;
            try
            {
                while (fetched < celt && _index < verbs.Count)
                {
                    var child = factory(verbs[_index]);
                    if (child is null) break;
                    var unknown = SelectionCommandIdentity.Create(child);
                    try
                    {
                        var hr = Marshal.QueryInterface(unknown, in iid, out var pointer);
                        if (hr < 0 || pointer == IntPtr.Zero)
                        {
                            for (var cleanup = 0; cleanup < fetched; cleanup++)
                            {
                                var existing = Marshal.ReadIntPtr(rgelt, cleanup * IntPtr.Size);
                                if (existing != IntPtr.Zero) Marshal.Release(existing);
                                Marshal.WriteIntPtr(rgelt, cleanup * IntPtr.Size, IntPtr.Zero);
                            }
                            if (pceltFetched != IntPtr.Zero) Marshal.WriteInt32(pceltFetched, 0);
                            return hr < 0 ? hr : EFail;
                        }
                        Marshal.WriteIntPtr(rgelt, fetched * IntPtr.Size, pointer);
                        fetched++;
                        _index++;
                    }
                    finally
                    {
                        Marshal.Release(unknown);
                    }
                }
            }
            catch (Exception error)
            {
                for (var cleanup = 0; cleanup < fetched; cleanup++)
                {
                    var existing = Marshal.ReadIntPtr(rgelt, cleanup * IntPtr.Size);
                    if (existing != IntPtr.Zero) Marshal.Release(existing);
                    Marshal.WriteIntPtr(rgelt, cleanup * IntPtr.Size, IntPtr.Zero);
                }
                if (pceltFetched != IntPtr.Zero) Marshal.WriteInt32(pceltFetched, 0);
                return error.HResult < 0 ? error.HResult : EFail;
            }

            if (pceltFetched != IntPtr.Zero) Marshal.WriteInt32(pceltFetched, fetched);
            return fetched == celt ? SOk : SFalse;
        }

        public int Skip(uint celt)
        {
            var remaining = verbs.Count - _index;
            if (celt <= (uint)remaining)
            {
                _index += (int)celt;
                return SOk;
            }
            _index = verbs.Count;
            return SFalse;
        }

        public int Reset()
        {
            _index = 0;
            return SOk;
        }

        public int Clone(out IntPtr enumerator)
        {
            enumerator = IntPtr.Zero;
            var clone = new ExplorerCommandEnumerator(verbs, factory, _index);
            var unknown = ExplorerCommandEnumeratorIdentity.Create(clone);
            try
            {
                var iid = typeof(IEnumExplorerCommand).GUID;
                return Marshal.QueryInterface(unknown, in iid, out enumerator);
            }
            finally
            {
                Marshal.Release(unknown);
            }
        }
    }

    private static class ExplorerCommandEnumeratorIdentity
    {
        private static readonly Guid IidIUnknown = new("00000000-0000-0000-C000-000000000046");
        private static readonly Guid IidIEnumExplorerCommand = typeof(IEnumExplorerCommand).GUID;
        private static readonly int SlotSize = IntPtr.Size;

        [UnmanagedFunctionPointer(CallingConvention.StdCall)] private delegate int QueryInterfaceFn(IntPtr self, ref Guid iid, out IntPtr result);
        [UnmanagedFunctionPointer(CallingConvention.StdCall)] private delegate uint CountFn(IntPtr self);
        [UnmanagedFunctionPointer(CallingConvention.StdCall)] private delegate int NextFn(IntPtr self, uint celt, IntPtr rgelt, IntPtr pceltFetched);
        [UnmanagedFunctionPointer(CallingConvention.StdCall)] private delegate int SkipFn(IntPtr self, uint celt);
        [UnmanagedFunctionPointer(CallingConvention.StdCall)] private delegate int ResetFn(IntPtr self);
        [UnmanagedFunctionPointer(CallingConvention.StdCall)] private delegate int CloneFn(IntPtr self, out IntPtr ppenum);

        private sealed class Owner(ExplorerCommandEnumerator enumerator)
        {
            internal readonly ExplorerCommandEnumerator Enumerator = enumerator;
            internal int References = 1;
        }

        private static readonly Delegate[] Rooted;
        private static readonly IntPtr EnumTable;

        static ExplorerCommandEnumeratorIdentity()
        {
            Rooted =
            [
                new QueryInterfaceFn(QueryInterface),
                new CountFn(AddRef),
                new CountFn(Release),
                new NextFn((self, celt, rgelt, fetched) => OwnerOf(self).Enumerator.Next(celt, rgelt, fetched)),
                new SkipFn((self, celt) => OwnerOf(self).Enumerator.Skip(celt)),
                new ResetFn(self => OwnerOf(self).Enumerator.Reset()),
                new CloneFn((IntPtr self, out IntPtr ppenum) => OwnerOf(self).Enumerator.Clone(out ppenum)),
            ];
            EnumTable = Marshal.AllocHGlobal(Rooted.Length * SlotSize);
            for (var index = 0; index < Rooted.Length; index++)
                Marshal.WriteIntPtr(EnumTable, index * SlotSize, Marshal.GetFunctionPointerForDelegate(Rooted[index]));
        }

        internal static IntPtr Create(ExplorerCommandEnumerator enumerator)
        {
            var block = Marshal.AllocHGlobal(2 * SlotSize);
            Marshal.WriteIntPtr(block, 0, EnumTable);
            Marshal.WriteIntPtr(block, SlotSize, GCHandle.ToIntPtr(GCHandle.Alloc(new Owner(enumerator))));
            return block;
        }

        private static Owner OwnerOf(IntPtr block) =>
            (Owner)GCHandle.FromIntPtr(Marshal.ReadIntPtr(block, SlotSize)).Target!;

        private static int QueryInterface(IntPtr block, ref Guid iid, out IntPtr result)
        {
            if (iid == IidIUnknown || iid == IidIEnumExplorerCommand)
            {
                result = block;
                AddRef(block);
                return SOk;
            }
            result = IntPtr.Zero;
            return ENoInterface;
        }

        private static uint AddRef(IntPtr block) => (uint)Interlocked.Increment(ref OwnerOf(block).References);

        private static uint Release(IntPtr block)
        {
            var owner = OwnerOf(block);
            var remaining = Interlocked.Decrement(ref owner.References);
            if (remaining == 0)
            {
                GCHandle.FromIntPtr(Marshal.ReadIntPtr(block, SlotSize)).Free();
                Marshal.FreeHGlobal(block);
            }
            return (uint)Math.Max(remaining, 0);
        }
    }
}
