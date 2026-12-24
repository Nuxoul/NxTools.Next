param(
    [Parameter(Mandatory = $true)][string]$FixtureRoot,
    [Parameter(Mandatory = $true)][string]$ArchiveOracle
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$tests = Join-Path $root 'csharp\NxTools.PlatformHost.Tests\bin\Debug\net8.0-windows\NxTools.PlatformHost.Tests.exe'
if (-not (Test-Path -LiteralPath (Join-Path $FixtureRoot 'archive-r45-n01-long-root-wire.json') -PathType Leaf)) {
    throw 'The virtual tree fixture requires the wire exported by the current Rust workspace tests.'
}
$env:NXTOOLS_TAR_STREAM_EVIDENCE_ROOT = Join-Path $FixtureRoot 'tar-stream'
$env:NXTOOLS_TAR_STREAM_FIXTURES = Join-Path $env:NXTOOLS_TAR_STREAM_EVIDENCE_ROOT 'fixtures'
$env:NXTOOLS_ARCHIVE_SFX_STUB_FIXTURE = Join-Path $root 'rust\crates\nxtools-archive\assets\zip-sfx-x64.bin'
$env:NXTOOLS_ARCHIVE_7ZIP_ORACLE = $ArchiveOracle
$env:NXTOOLS_EDIT_INTERACTION_WORKER_SHA256 = (Get-FileHash -LiteralPath $env:NXTOOLS_ARCHIVE_WORKER_FIXTURE -Algorithm SHA256).Hash
$env:NXTOOLS_HZ3_NATIVE_EVIDENCE = Join-Path $FixtureRoot 'hz3-native-terminal.json'

$env:NXTOOLS_ARCHIVE_OPT_ROOT = Join-Path $FixtureRoot ('archive-product-opt00-' + [guid]::NewGuid())
New-Item -ItemType Directory -Path $env:NXTOOLS_ARCHIVE_OPT_ROOT | Out-Null
Set-Content -LiteralPath (Join-Path $env:NXTOOLS_ARCHIVE_OPT_ROOT 'owned-opt-fixtures') -Value 'OPT-00 owned ZIP and creation fixtures' -Encoding Ascii
$resources = Join-Path $root 'tests\performance\archive-resources'
python (Join-Path $resources 'prepare-opt-formats.py') > $null
if ($LASTEXITCODE -ne 0) { throw 'Independent archive format fixture preparation failed.' }
$env:NXTOOLS_ARCHIVE_OPT_FORMAT_ROOT = (Get-Content -LiteralPath (Join-Path $FixtureRoot 'opt-format-root.txt') -Raw -Encoding UTF8).Trim()
$rar4Root = python (Join-Path $resources 'prepare-opt04-rar4.py')
if ($LASTEXITCODE -ne 0) { throw 'Independent solid RAR4 fixture preparation failed.' }
$env:NXTOOLS_ARCHIVE_OPT04_RAR4_ROOT = $rar4Root.Trim()

# OPT04's registered baseline runs before its comparison. OPT05 and OPT06 need a separate producer pass.
$env:NXTOOLS_ARCHIVE_OPT04_ROOT = Join-Path $FixtureRoot ('archive-product-opt04-' + [guid]::NewGuid())
$env:NXTOOLS_OPT05_NATIVE_ROOT = Join-Path $FixtureRoot ('archive-product-opt05-native-' + [guid]::NewGuid())
$env:NXTOOLS_OPT06_ROOT = Join-Path $FixtureRoot ('archive-product-opt06-' + [guid]::NewGuid())
$env:NXTOOLS_OPT05_FORMAT_REPORT = $null
$env:NXTOOLS_OPT06_REPORT = $null
try {
    $env:NXTOOLS_OPT05_NATIVE_BASELINE = '1'
    $env:NXTOOLS_OPT06_BASELINE = '1'
    $observations = & $tests --fixtures 'archive OPT05 native equivalent observations' 'archive OPT06 binary transfer measurements'
    $result = $LASTEXITCODE
    $observations
    if ($result -ne 0 -or -not ($observations -match '^SUMMARY selected=2 run=2 pass=2 skip=0 fail=0 not_run=0$')) {
        throw 'Incomplete archive measurement baselines.'
    }
}
finally {
    $env:NXTOOLS_OPT05_NATIVE_BASELINE = $null
    $env:NXTOOLS_OPT06_BASELINE = $null
}
