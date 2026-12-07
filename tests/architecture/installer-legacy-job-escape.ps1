$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$escapeScript = Join-Path $root 'installer\escape-legacy-job.ps1'
$closeScript = Join-Path $root 'installer\close-owned-processes.ps1'
$issPath = Join-Path $root 'installer\nxtools-next.iss'

. $escapeScript -LibraryOnly

# 1. Argument sanitization & quoting (spaces, Unicode, internal Inno switch stripping)
$formatted = Format-DetachedSetupArguments @(
    '/SL5="$C730C62,42618014,907264,D:\Down\NxTools.Next-setup-0.7.8.exe"',
    '/SPAWNWND=$1234',
    '/NOTIFYWND=$5678',
    '/DEBUGWND=$9999',
    '/DETACHEDMSG',
    '/VERYSILENT',
    '/DIR=D:\中文目录\My NxTools',
    '/LOG=C:\Temp\setup log.txt',
    '/NXTOOLS-DETACHED'
)
if ($formatted -match 'SL5|SPAWNWND|NOTIFYWND|DEBUGWND|DETACHEDMSG') {
    throw "Internal Inno switches leaked into detached arguments: $formatted"
}
if ($formatted -ne '/VERYSILENT /DIR="D:\中文目录\My NxTools" /LOG="C:\Temp\setup log.txt" /NXTOOLS-DETACHED') {
    throw "Unexpected formatted detached arguments: $formatted"
}
Write-Output 'PASS argument sanitization strips Inno internal switches and preserves Unicode/spaced options'

# Helper to spawn processes inside a real Windows Job Object with exact LimitFlags.
Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;

public sealed class TestWin32Job : IDisposable {
    const int JobObjectExtendedLimitInformation = 9;
    [StructLayout(LayoutKind.Sequential)]
    struct JOBOBJECT_BASIC_LIMIT_INFORMATION {
        public long PerProcessUserTimeLimit, PerJobUserTimeLimit;
        public uint LimitFlags;
        public UIntPtr MinimumWorkingSetSize, MaximumWorkingSetSize;
        public uint ActiveProcessLimit;
        public UIntPtr Affinity;
        public uint PriorityClass, SchedulingClass;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct IO_COUNTERS {
        public ulong ReadOperationCount, WriteOperationCount, OtherOperationCount;
        public ulong ReadTransferCount, WriteTransferCount, OtherTransferCount;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        public JOBOBJECT_BASIC_LIMIT_INFORMATION BasicLimitInformation;
        public IO_COUNTERS IoInfo;
        public UIntPtr ProcessMemoryLimit, JobMemoryLimit, PeakProcessMemoryUsed, PeakJobMemoryUsed;
    }
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateJobObjectW(IntPtr attrs, string name);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool SetInformationJobObject(IntPtr job, int infoClass, IntPtr info, uint len);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool CloseHandle(IntPtr handle);

    IntPtr _handle;
    public TestWin32Job(uint limitFlags) {
        _handle = CreateJobObjectW(IntPtr.Zero, null);
        if (_handle == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error());
        int size = Marshal.SizeOf(typeof(JOBOBJECT_EXTENDED_LIMIT_INFORMATION));
        IntPtr buf = Marshal.AllocHGlobal(size);
        try {
            var info = new JOBOBJECT_EXTENDED_LIMIT_INFORMATION();
            info.BasicLimitInformation.LimitFlags = limitFlags;
            Marshal.StructureToPtr(info, buf, false);
            if (!SetInformationJobObject(_handle, JobObjectExtendedLimitInformation, buf, (uint)size))
                throw new Win32Exception(Marshal.GetLastWin32Error());
        } finally {
            Marshal.FreeHGlobal(buf);
        }
    }
    public void Assign(Process p) {
        if (!AssignProcessToJobObject(_handle, p.Handle))
            throw new Win32Exception(Marshal.GetLastWin32Error());
    }
    public void Dispose() {
        if (_handle != IntPtr.Zero) {
            CloseHandle(_handle);
            _handle = IntPtr.Zero;
        }
    }
}
'@

$scratchRoot = if ($env:PI_SCRATCH_DIR) { $env:PI_SCRATCH_DIR } else { [IO.Path]::GetTempPath() }
$work = Join-Path $scratchRoot ('installer-legacy-job-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work -Force | Out-Null

$dummyHostExe = Join-Path $work 'NxTools.PlatformHost.exe'
$dummyDesktopExe = Join-Path $work 'NxTools.exe'
$sleeperCs = 'public static class SleeperStub { public static void Main() { System.Threading.Thread.Sleep(60000); } }'
Add-Type -TypeDefinition $sleeperCs -OutputAssembly $dummyHostExe -OutputType ConsoleApplication
Copy-Item -LiteralPath $dummyHostExe -Destination $dummyDesktopExe

function Invoke-CheckInsideJob([uint32]$LimitFlags, [bool]$IncludeHost, [bool]$IncludeDesktop, [string]$ShellPath) {
    $job = New-Object TestWin32Job($LimitFlags)
    $procs = [Collections.Generic.List[Diagnostics.Process]]::new()
    try {
        if ($IncludeHost) {
            $hp = Start-Process -FilePath $dummyHostExe -WindowStyle Hidden -PassThru
            $procs.Add($hp)
            $job.Assign($hp)
        }
        if ($IncludeDesktop) {
            $dp = Start-Process -FilePath $dummyDesktopExe -WindowStyle Hidden -PassThru
            $procs.Add($dp)
            $job.Assign($dp)
        }
        $psi = New-Object Diagnostics.ProcessStartInfo
        $psi.FileName = $ShellPath
        $psi.Arguments = '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + $escapeScript + '" -CheckOnly'
        $psi.UseShellExecute = $false
        $psi.CreateNoWindow = $true
        $checker = [Diagnostics.Process]::Start($psi)
        $procs.Add($checker)
        $job.Assign($checker)
        if (!$checker.WaitForExit(15000)) { throw 'CheckOnly timed out' }
        return $checker.ExitCode
    } finally {
        $job.Dispose()
        foreach ($p in $procs) {
            try { if (!$p.HasExited) { $p.Kill(); $p.WaitForExit(3000) | Out-Null } } catch {}
            $p.Dispose()
        }
    }
}

# 2. Verify detection matrix on BOTH 32-bit (SysWOW64) and 64-bit (System32) PowerShell
foreach ($archDir in @('SysWOW64', 'System32')) {
    $shellExe = Join-Path $env:SystemRoot ($archDir + '\WindowsPowerShell\v1.0\powershell.exe')
    $cTrapped = Invoke-CheckInsideJob 0x2000 $true $false $shellExe
    if ($cTrapped -ne 20) { throw "[$archDir] Legacy 0x2000 job with PlatformHost only must return 20, got $cTrapped" }

    $cBreakaway = Invoke-CheckInsideJob 0x3000 $true $false $shellExe
    if ($cBreakaway -ne 0) { throw "[$archDir] Sequence 161+ 0x3000 job must return 0, got $cBreakaway" }

    $cPca = Invoke-CheckInsideJob 0x0800 $true $false $shellExe
    if ($cPca -ne 0) { throw "[$archDir] PCA-like 0x0800 job must return 0, got $cPca" }

    $cOuterBoth = Invoke-CheckInsideJob 0x2000 $true $true $shellExe
    if ($cOuterBoth -ne 0) { throw "[$archDir] Outer 0x2000 job containing both NxTools.exe and PlatformHost must return 0, got $cOuterBoth" }

    $cNoHost = Invoke-CheckInsideJob 0x2000 $false $false $shellExe
    if ($cNoHost -ne 0) { throw "[$archDir] Unrelated 0x2000 job without PlatformHost must return 0, got $cNoHost" }

    Write-Output "PASS [$archDir] kernel Job Object detection matrix (trapped=20, 0x3000=0, 0x0800=0, outer-both=0, no-host=0)"
}

# 3. Verify close-owned-processes.ps1 defense-in-depth pre-kill self-guard
$guardDir = Join-Path $work 'guard'
New-Item -ItemType Directory -Path $guardDir -Force | Out-Null
$guardDiag = Join-Path $guardDir 'preparation.jsonl'
$guardManifest = Join-Path $guardDir 'manifest.json'
$guardSig = Join-Path $guardDir 'sig.bin'
[IO.File]::WriteAllText($guardManifest, '{"files":[]}')
[IO.File]::WriteAllText($guardSig, 'sig')

$guardDesktop = Start-Process -FilePath $dummyDesktopExe -WindowStyle Hidden -PassThru
$guardJob = New-Object TestWin32Job(0x2000)
$guardHost = $null
$guardHelper = $null
try {
    $guardHost = Start-Process -FilePath $dummyHostExe -WindowStyle Hidden -PassThru
    $guardJob.Assign($guardHost)

    $guardFixture = Join-Path $guardDir 'close-fixture.ps1'
    $closeSrc = [IO.File]::ReadAllText($closeScript)
    $entry = 'if ($LibraryOnly) { return }'
    $override = @"
function Get-UpgradeTargets { param(`$InstallRoot,`$ProtectedRoot,`$Approval) return @{ '$dummyDesktopExe' = 'installed' } }
function Get-CimInstance { param(`$ClassName,`$Filter)
    if (`$Filter -eq "Name='NxTools.exe'") {
        return [pscustomobject]@{ ProcessId = $($guardDesktop.Id); ExecutablePath = '$dummyDesktopExe' }
    }
    return @()
}
"@
    [IO.File]::WriteAllText($guardFixture, $closeSrc.Replace($entry, $override + "`r`n" + $entry), [Text.UTF8Encoding]::new($true))

    $psi = New-Object Diagnostics.ProcessStartInfo
    $psi.FileName = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $psi.Arguments = '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + $guardFixture + '" -InstallDirectory "' + $work + '" -StatePath "' + (Join-Path $guardDir 'state.json') + '" -CorrelationId "guard-test" -NewManifestPath "' + $guardManifest + '" -NewSignaturePath "' + $guardSig + '" -DiagnosticPath "' + $guardDiag + '"'
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $guardHelper = [Diagnostics.Process]::Start($psi)
    $guardJob.Assign($guardHelper)
    if (!$guardHelper.WaitForExit(15000)) { throw 'Guard helper timed out' }
    if ($guardHelper.ExitCode -ne 1) { throw "Guard helper must refuse with exit 1, got $($guardHelper.ExitCode)" }
    $guardDesktop.Refresh()
    if ($guardDesktop.HasExited) { throw 'Guard helper must NOT terminate NxTools.exe when self-trapped in legacy 0x2000 job' }
    $diagLines = @(Get-Content -LiteralPath $guardDiag -Encoding UTF8 | ForEach-Object { $_ | ConvertFrom-Json })
    $terminal = $diagLines[-1]
    if ($terminal.event -ne 'failed' -or $terminal.stage -ne 'process_close') {
        throw "Expected failed/process_close diagnostic, got: $($terminal | ConvertTo-Json -Compress)"
    }
    Write-Output 'PASS close-owned-processes.ps1 refuses self-kill when trapped in legacy 0x2000 job and persists process_close failure'
} finally {
    $guardJob.Dispose()
    foreach ($p in @($guardHelper, $guardHost, $guardDesktop)) {
        if ($p) {
            try { if (!$p.HasExited) { $p.Kill(); $p.WaitForExit(3000) | Out-Null } } catch {}
            $p.Dispose()
        }
    }
}

# 4. End-to-end REAL 32-bit Inno Setup InitializeSetup() escape via Explorer COM!
$compiler = @(${env:ProgramFiles(x86)}, $env:ProgramFiles) | ForEach-Object { Join-Path $_ 'Inno Setup 6\ISCC.exe' } | Where-Object { Test-Path $_ } | Select-Object -First 1
if (!$compiler) { throw 'Inno Setup 6 ISCC.exe not found' }

$issSrc = [IO.File]::ReadAllText($issPath)
$initBlock = [regex]::Match($issSrc, '(?s)function GetCurrentProcessHandle.*?(?=function NewInstallerCorrelation)').Value
if (!$initBlock) { throw 'Missing production InitializeSetup block in nxtools-next.iss' }

$e2eTarget = Join-Path $work 'e2e-target'
New-Item -ItemType Directory -Path $e2eTarget -Force | Out-Null
$e2eMarkerSrc = Join-Path $work 'marker.txt'
[IO.File]::WriteAllText($e2eMarkerSrc, 'escaped-and-installed')

$e2eIss = @"
[Setup]
AppName=NxTools Legacy Job Escape E2E
AppVersion=1
DefaultDirName=$e2eTarget
OutputDir=$work
OutputBaseFilename=escape-e2e-setup
PrivilegesRequired=lowest
Uninstallable=no
CreateUninstallRegKey=no
UsePreviousAppDir=no
DisableDirPage=yes
DisableProgramGroupPage=yes
CloseApplications=no
[Files]
Source: "$escapeScript"; Flags: dontcopy
Source: "$e2eMarkerSrc"; DestDir: "{app}"
[Code]
$initBlock
"@
$e2eIssPath = Join-Path $work 'escape-e2e.iss'
[IO.File]::WriteAllText($e2eIssPath, $e2eIss, [Text.UTF8Encoding]::new($true))
& $compiler $e2eIssPath *> (Join-Path $work 'e2e-compile.log')
if ($LASTEXITCODE -ne 0) { throw "E2E Inno fixture compile failed: $work\e2e-compile.log" }

$e2eExe = Join-Path $work 'escape-e2e-setup.exe'
$e2eLog = Join-Path $work 'e2e-setup.log'
$e2eJob = New-Object TestWin32Job(0x2000)
$e2eHost = $null
$e2eLauncher = $null
try {
    $e2eHost = Start-Process -FilePath $dummyHostExe -WindowStyle Hidden -PassThru
    $e2eJob.Assign($e2eHost)

    # Launch the Inno Setup fixture FROM INSIDE the 0x2000 job (after stdin signal),
    # guaranteeing both the outer .exe and inner .tmp inherit the exact legacy job with zero race.
    $launcherPsi = New-Object Diagnostics.ProcessStartInfo
    $launcherPsi.FileName = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $launcherPsi.Arguments = '-NoProfile -NonInteractive -Command "[Console]::In.ReadLine() | Out-Null; $p = Start-Process -FilePath ''' + $e2eExe + ''' -ArgumentList ''/VERYSILENT'',''/SUPPRESSMSGBOXES'',''/NORESTART'',''/LOG="' + $e2eLog + '"'' -PassThru; $p.WaitForExit(); exit $p.ExitCode"'
    $launcherPsi.UseShellExecute = $false
    $launcherPsi.CreateNoWindow = $true
    $launcherPsi.RedirectStandardInput = $true
    $e2eLauncher = [Diagnostics.Process]::Start($launcherPsi)
    $e2eJob.Assign($e2eLauncher)
    $e2eLauncher.StandardInput.WriteLine('go')
    $e2eLauncher.StandardInput.Flush()

    # Wait for the trapped instance to detect entrapment, relaunch via Explorer COM, and exit cleanly.
    if (!$e2eLauncher.WaitForExit(25000)) { throw 'Trapped Inno fixture did not exit after Explorer relaunch' }

    # Immediately close the legacy 0x2000 Job Object (kills dummy PlatformHost, simulating legacy NxTools.exe death).
    $e2eJob.Dispose()
    $e2eHost.WaitForExit(3000) | Out-Null
    if (!$e2eHost.HasExited) { throw 'Closing 0x2000 job must terminate trapped PlatformHost' }

    # The Explorer-relaunched instance must SURVIVE job close and finish installing marker.txt!
    $installedMarker = Join-Path $e2eTarget 'marker.txt'
    $deadline = [DateTime]::UtcNow.AddSeconds(25)
    while ([DateTime]::UtcNow -lt $deadline -and !(Test-Path -LiteralPath $installedMarker -PathType Leaf)) {
        Start-Sleep -Milliseconds 200
    }
    if (!(Test-Path -LiteralPath $installedMarker -PathType Leaf)) {
        throw "Explorer-relaunched installer did not survive 0x2000 job teardown or failed to install marker.txt; artifacts=$work"
    }
    if ([IO.File]::ReadAllText($installedMarker) -ne 'escaped-and-installed') {
        throw 'Installed marker content mismatch'
    }
    Write-Output "PASS end-to-end 32-bit Inno Setup escaped real 0x2000 legacy job via Explorer COM and survived job teardown; artifacts=$work"
} finally {
    $e2eJob.Dispose()
    foreach ($p in @($e2eLauncher, $e2eHost)) {
        if ($p) {
            try { if (!$p.HasExited) { $p.Kill(); $p.WaitForExit(3000) | Out-Null } } catch {}
            $p.Dispose()
        }
    }
}
