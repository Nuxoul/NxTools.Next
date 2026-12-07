param(
    [string]$SetupPath = '',
    [string]$ArgumentsFile = '',
    [switch]$LibraryOnly,
    [switch]$CheckOnly
)
$ErrorActionPreference = 'Stop'

function Initialize-LegacyJobEscapeNative {
    if ('NxToolsLegacyJobEscape' -as [type]) { return }
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;

public static class NxToolsLegacyJobEscape {
    const uint JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK = 0x00001000;
    const uint JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x00002000;
    const uint PROCESS_QUERY_LIMITED_INFORMATION = 0x00001000;
    const int JobObjectBasicProcessIdList = 3;
    const int JobObjectExtendedLimitInformation = 9;
    const int ERROR_MORE_DATA = 234;
    const int SWC_DESKTOP = 8;
    const int SWFO_NEEDDISPATCH = 1;
    const int SVGIO_BACKGROUND = 0;

    [StructLayout(LayoutKind.Sequential)]
    struct JOBOBJECT_BASIC_LIMIT_INFORMATION {
        public long PerProcessUserTimeLimit;
        public long PerJobUserTimeLimit;
        public uint LimitFlags;
        public UIntPtr MinimumWorkingSetSize;
        public UIntPtr MaximumWorkingSetSize;
        public uint ActiveProcessLimit;
        public UIntPtr Affinity;
        public uint PriorityClass;
        public uint SchedulingClass;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct IO_COUNTERS {
        public ulong ReadOperationCount;
        public ulong WriteOperationCount;
        public ulong OtherOperationCount;
        public ulong ReadTransferCount;
        public ulong WriteTransferCount;
        public ulong OtherTransferCount;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        public JOBOBJECT_BASIC_LIMIT_INFORMATION BasicLimitInformation;
        public IO_COUNTERS IoInfo;
        public UIntPtr ProcessMemoryLimit;
        public UIntPtr JobMemoryLimit;
        public UIntPtr PeakProcessMemoryUsed;
        public UIntPtr PeakJobMemoryUsed;
    }

    [DllImport("kernel32.dll")]
    static extern IntPtr GetCurrentProcess();

    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool IsProcessInJob(IntPtr processHandle, IntPtr jobHandle, out bool result);

    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool QueryInformationJobObject(
        IntPtr jobHandle,
        int infoClass,
        IntPtr infoBuffer,
        uint infoLength,
        out uint returnLength);

    [DllImport("kernel32.dll", SetLastError = true)]
    static extern IntPtr OpenProcess(uint access, bool inheritHandle, int processId);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool QueryFullProcessImageNameW(
        IntPtr processHandle,
        uint flags,
        StringBuilder exeName,
        ref int size);

    [DllImport("kernel32.dll")]
    static extern bool CloseHandle(IntPtr handle);

    static string TryQueryProcessLeafName(int pid) {
        IntPtr handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid);
        if (handle == IntPtr.Zero) return null;
        try {
            var path = new StringBuilder(1024);
            int size = path.Capacity;
            if (!QueryFullProcessImageNameW(handle, 0, path, ref size)) return null;
            return Path.GetFileName(path.ToString());
        } finally {
            CloseHandle(handle);
        }
    }

    public static bool TryReadCurrentJob(out uint limitFlags, out int[] pids) {
        limitFlags = 0;
        pids = new int[0];
        bool inJob;
        if (!IsProcessInJob(GetCurrentProcess(), IntPtr.Zero, out inJob) || !inJob) {
            return false;
        }

        int extSize = Marshal.SizeOf(typeof(JOBOBJECT_EXTENDED_LIMIT_INFORMATION));
        IntPtr extBuffer = Marshal.AllocHGlobal(extSize);
        try {
            uint returned;
            if (!QueryInformationJobObject(IntPtr.Zero, JobObjectExtendedLimitInformation, extBuffer, (uint)extSize, out returned)) {
                return false;
            }
            var ext = (JOBOBJECT_EXTENDED_LIMIT_INFORMATION)Marshal.PtrToStructure(
                extBuffer, typeof(JOBOBJECT_EXTENDED_LIMIT_INFORMATION));
            limitFlags = ext.BasicLimitInformation.LimitFlags;
        } finally {
            Marshal.FreeHGlobal(extBuffer);
        }

        int listBytes = 4096;
        while (listBytes <= 65536) {
            IntPtr listBuffer = Marshal.AllocHGlobal(listBytes);
            try {
                uint returned;
                bool ok = QueryInformationJobObject(
                    IntPtr.Zero, JobObjectBasicProcessIdList, listBuffer, (uint)listBytes, out returned);
                int err = ok ? 0 : Marshal.GetLastWin32Error();
                if (!ok && err == ERROR_MORE_DATA && listBytes < 65536) {
                    listBytes *= 2;
                    continue;
                }
                if (!ok && err != ERROR_MORE_DATA) {
                    return true;
                }
                int count = Marshal.ReadInt32(listBuffer, 4);
                int maxEntries = Math.Max(0, (listBytes - 8) / IntPtr.Size);
                if (count > maxEntries) count = maxEntries;
                var result = new int[count];
                for (int i = 0; i < count; i++) {
                    IntPtr rawPid = Marshal.ReadIntPtr(listBuffer, 8 + i * IntPtr.Size);
                    long numeric = rawPid.ToInt64();
                    result[i] = (numeric > 0 && numeric <= int.MaxValue) ? (int)numeric : 0;
                }
                pids = result;
                return true;
            } finally {
                Marshal.FreeHGlobal(listBuffer);
            }
        }
        return true;
    }

    public static bool IsTrappedInLegacyNxToolsJob() {
        uint limitFlags;
        int[] pids;
        if (!TryReadCurrentJob(out limitFlags, out pids)) return false;
        if ((limitFlags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE) == 0) return false;
        if ((limitFlags & JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK) != 0) return false;

        bool hasPlatformHost = false;
        bool hasDesktop = false;
        foreach (int pid in pids) {
            if (pid <= 0) continue;
            string leaf = TryQueryProcessLeafName(pid);
            if (string.IsNullOrEmpty(leaf)) continue;
            if (string.Equals(leaf, "NxTools.PlatformHost.exe", StringComparison.OrdinalIgnoreCase)) {
                hasPlatformHost = true;
            } else if (string.Equals(leaf, "NxTools.exe", StringComparison.OrdinalIgnoreCase)) {
                hasDesktop = true;
            }
        }
        return hasPlatformHost && !hasDesktop;
    }

    [ComImport, Guid("85CB6900-4D95-11CF-960C-0080C7F4EE85"), InterfaceType(ComInterfaceType.InterfaceIsDual)]
    interface IShellWindows {
        int Count { get; }
        [return: MarshalAs(UnmanagedType.IDispatch)] object Item([MarshalAs(UnmanagedType.Struct)] object index);
        [return: MarshalAs(UnmanagedType.IUnknown)] object _NewEnum();
        void Register([MarshalAs(UnmanagedType.IDispatch)] object pid, int hwnd, int swClass, out int plCookie);
        void RegisterPending(int lThreadId, [MarshalAs(UnmanagedType.Struct)] ref object pvarloc, [MarshalAs(UnmanagedType.Struct)] ref object pvarlocRoot, int swClass, out int plCookie);
        void Revoke(int lCookie);
        void OnNavigate(int lCookie, [MarshalAs(UnmanagedType.Struct)] ref object pvarloc);
        void OnActivated(int lCookie, bool fActive);
        [return: MarshalAs(UnmanagedType.IDispatch)]
        object FindWindowSW(
            [MarshalAs(UnmanagedType.Struct)] ref object pvarloc,
            [MarshalAs(UnmanagedType.Struct)] ref object pvarlocRoot,
            int swClass,
            out int pHWND,
            int swfwOptions);
    }

    [ComImport, Guid("6D5140C1-7436-11CE-8034-00AA006009FA"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IServiceProvider {
        [PreserveSig]
        int QueryService(ref Guid guidService, ref Guid riid, [MarshalAs(UnmanagedType.IUnknown)] out object ppvObject);
    }

    [ComImport, Guid("000214E2-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IShellBrowser {
        void GetWindow(out IntPtr phwnd);
        void ContextSensitiveHelp(bool fEnterMode);
        void InsertMenusSB(IntPtr hmenuShared, IntPtr lpMenuWidths);
        void SetMenuSB(IntPtr hmenuShared, IntPtr holemenuRes, IntPtr hwndActiveObject);
        void RemoveMenusSB(IntPtr hmenuShared);
        void SetStatusTextSB([MarshalAs(UnmanagedType.LPWStr)] string pszStatusText);
        void EnableModelessSB(bool fEnable);
        void TranslateAcceleratorSB(IntPtr lpmsg, ushort wID);
        void BrowseObject(IntPtr pidl, uint wFlags);
        void GetViewStateStream(uint grfMode, out IntPtr ppStrm);
        void GetControlWindow(uint id, out IntPtr lphwnd);
        void SendControlMsg(uint id, uint uMsg, IntPtr wParam, IntPtr lParam, out IntPtr pret);
        void QueryActiveShellView([MarshalAs(UnmanagedType.Interface)] out IShellView ppshv);
    }

    [ComImport, Guid("000214E3-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IShellView {
        void GetWindow(out IntPtr phwnd);
        void ContextSensitiveHelp(bool fEnterMode);
        void TranslateAccelerator(IntPtr lpmsg);
        void EnableModeless(bool fEnable);
        void UIActivate(uint uState);
        void Refresh();
        void CreateViewWindow(IntPtr psvPrevious, IntPtr pfs, IntPtr psb, IntPtr prcView, out IntPtr phWnd);
        void DestroyViewWindow();
        void GetCurrentInfo(IntPtr pfs);
        void AddPropertySheetPages(uint dwReserved, IntPtr pfn, IntPtr lparam);
        void SaveViewState();
        void SelectItem(IntPtr pidlItem, uint uFlags);
        [return: MarshalAs(UnmanagedType.IUnknown)]
        object GetItemObject(uint uItem, ref Guid riid);
    }

    public static void LaunchViaExplorerDesktop(string executablePath, string arguments, string workingDirectory) {
        var shellWindowsType = Type.GetTypeFromCLSID(new Guid("9BA05972-F6A8-11CF-A442-00A0C90A8F39"), true);
        var shellWindows = (IShellWindows)Activator.CreateInstance(shellWindowsType);
        object emptyLoc = null;
        object emptyRoot = null;
        int hwnd;
        object desktopDispatch = shellWindows.FindWindowSW(ref emptyLoc, ref emptyRoot, SWC_DESKTOP, out hwnd, SWFO_NEEDDISPATCH);
        if (desktopDispatch == null) {
            throw new InvalidOperationException("Explorer desktop shell window is unavailable.");
        }
        var sp = (IServiceProvider)desktopDispatch;
        var sidTopLevelBrowser = new Guid("4C96BE40-915C-11CF-99D3-00AA004AE837");
        var iidShellBrowser = new Guid("000214E2-0000-0000-C000-000000000046");
        object browserObj;
        int hr = sp.QueryService(ref sidTopLevelBrowser, ref iidShellBrowser, out browserObj);
        if (hr < 0 || browserObj == null) {
            Marshal.ThrowExceptionForHR(hr < 0 ? hr : unchecked((int)0x80004005));
        }
        var browser = (IShellBrowser)browserObj;
        IShellView view;
        browser.QueryActiveShellView(out view);
        var iidDispatch = new Guid("00020400-0000-0000-C000-000000000046");
        object folderView = view.GetItemObject(SVGIO_BACKGROUND, ref iidDispatch);
        object app = folderView.GetType().InvokeMember(
            "Application",
            System.Reflection.BindingFlags.GetProperty,
            null,
            folderView,
            null);
        app.GetType().InvokeMember(
            "ShellExecute",
            System.Reflection.BindingFlags.InvokeMethod,
            null,
            app,
            new object[] { executablePath, arguments ?? "", workingDirectory ?? "", "open", 1 });
    }
}
'@
}

function Format-DetachedSetupArgument([string]$Arg) {
    if ($null -eq $Arg) { return '' }
    if ($Arg -notmatch '[\s"]') { return $Arg }
    if ($Arg -match '^(/[A-Za-z0-9_-]+=)(.*)$') {
        $prefix = $Matches[1]
        $val = $Matches[2]
        if ($val.Length -ge 2 -and $val.StartsWith('"') -and $val.EndsWith('"')) {
            return $Arg
        }
        return $prefix + '"' + $val.Replace('"', '\"') + '"'
    }
    return '"' + $Arg.Replace('"', '\"') + '"'
}

function Format-DetachedSetupArguments([string[]]$RawArguments) {
    $filtered = [Collections.Generic.List[string]]::new()
    foreach ($arg in @($RawArguments)) {
        if ([string]::IsNullOrWhiteSpace($arg)) { continue }
        if ($arg -match '^/(SL5|SPAWNWND|NOTIFYWND|DEBUGWND)=' -or
            $arg -match '^/(DETACHEDMSG|NXTOOLS-DETACHED)$') {
            continue
        }
        $filtered.Add((Format-DetachedSetupArgument $arg))
    }
    $filtered.Add('/NXTOOLS-DETACHED')
    return ($filtered -join ' ')
}

function Test-LegacyNxToolsJobEntrapment {
    Initialize-LegacyJobEscapeNative
    return [NxToolsLegacyJobEscape]::IsTrappedInLegacyNxToolsJob()
}

function Start-DetachedSetupViaExplorer([string]$ExecutablePath, [string[]]$RawArguments) {
    if ([string]::IsNullOrWhiteSpace($ExecutablePath) -or !(Test-Path -LiteralPath $ExecutablePath -PathType Leaf)) {
        throw [IO.FileNotFoundException]::new('Setup executable is unavailable.', $ExecutablePath)
    }
    Initialize-LegacyJobEscapeNative
    $fullPath = [IO.Path]::GetFullPath($ExecutablePath)
    $workingDir = [IO.Path]::GetDirectoryName($fullPath)
    $formattedArgs = Format-DetachedSetupArguments $RawArguments
    [NxToolsLegacyJobEscape]::LaunchViaExplorerDesktop($fullPath, $formattedArgs, $workingDir)
    return $formattedArgs
}

if ($LibraryOnly) { return }

try {
    if (!(Test-LegacyNxToolsJobEntrapment)) {
        exit 0
    }
    if ($CheckOnly) {
        exit 20
    }
    $rawArgs = @()
    if ($ArgumentsFile -and (Test-Path -LiteralPath $ArgumentsFile -PathType Leaf)) {
        $rawArgs = @(Get-Content -LiteralPath $ArgumentsFile -Encoding UTF8)
    }
    $null = Start-DetachedSetupViaExplorer $SetupPath $rawArgs
    exit 20
} catch {
    exit 21
}
