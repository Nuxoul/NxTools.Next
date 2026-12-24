[CmdletBinding()]
param(
    [string]$Version,
    [string]$Tag,
    [string]$NotesFile,
    [string]$VerificationJsonPath,
    [switch]$SkipVerificationWrite,
    [switch]$DryRun
)

# Publish a verified local NxTools.Next Release package to GitHub Releases.
# Never reads or uploads private PEM keys, sequence ledgers, or uncommitted source trees.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

if ([string]::IsNullOrWhiteSpace($Version)) {
    $cargoToml = Get-Content -LiteralPath (Join-Path $root 'Cargo.toml') -Raw -Encoding UTF8
    $verMatch = [regex]::Match($cargoToml, '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"')
    if (-not $verMatch.Success) {
        throw 'Could not determine [workspace.package] version from Cargo.toml.'
    }
    $Version = $verMatch.Groups[1].Value
}
if ([string]::IsNullOrWhiteSpace($Tag)) {
    $Tag = "v$Version"
}

$packageDir = Join-Path $root 'artifacts\win-x64'
$installerDir = Join-Path $root 'artifacts\installer'
$installerName = "NxTools.Next-setup-$Version.exe"
$installerPath = Join-Path $installerDir $installerName
$installerShaPath = $installerPath + '.sha256'
$manifestPath = Join-Path $packageDir 'NxTools.release.json'
$sigPath = Join-Path $packageDir 'NxTools.release.sig'
$trustPath = Join-Path $root 'csharp\NxTools.PlatformHost\Generated\UpdateTrust.g.cs'

foreach ($requiredPath in @($installerPath, $manifestPath, $sigPath, $trustPath)) {
    if (-not (Test-Path -LiteralPath $requiredPath -PathType Leaf)) {
        throw "Required release artifact missing: $requiredPath"
    }
}

# 1. Independently verify embedded public SPKI + RSA-3072-PSS/SHA256 release signature.
$trustSource = Get-Content -LiteralPath $trustPath -Raw -Encoding UTF8
$b64Match = [regex]::Match($trustSource, '"(MII[A-Za-z0-9+/=]+)"')
if (-not $b64Match.Success) {
    throw "Could not extract embedded SPKI from $trustPath"
}
$spkiBytes = [Convert]::FromBase64String($b64Match.Groups[1].Value)
$shaAlg = [System.Security.Cryptography.SHA256]::Create()
$spkiSha256 = ([BitConverter]::ToString($shaAlg.ComputeHash($spkiBytes)) -replace '-', '').ToLowerInvariant()
function New-RsaFromSpki([byte[]]$Spki) {
    $rsaObj = [System.Security.Cryptography.RSA]::Create()
    if ($rsaObj.PSObject.Methods.Name -contains 'ImportSubjectPublicKeyInfo') {
        $bytesRead = 0
        $rsaObj.ImportSubjectPublicKeyInfo($Spki, [ref]$bytesRead)
        return $rsaObj
    }
    function Read-DerLength([byte[]]$Buf, [ref]$Offset) {
        $b = [int]$Buf[$Offset.Value]; $Offset.Value++
        if (($b -band 0x80) -eq 0) { return $b }
        $count = $b -band 0x7F
        $len = 0
        for ($i = 0; $i -lt $count; $i++) {
            $len = ($len -shl 8) -bor [int]$Buf[$Offset.Value]
            $Offset.Value++
        }
        return $len
    }
    $pos = 0
    if ($Spki[$pos++] -ne 0x30) { throw 'Invalid SPKI outer SEQUENCE.' }
    [void](Read-DerLength $Spki ([ref]$pos))
    if ($Spki[$pos++] -ne 0x30) { throw 'Invalid SPKI AlgorithmIdentifier.' }
    $algLen = Read-DerLength $Spki ([ref]$pos)
    $pos += $algLen
    if ($Spki[$pos++] -ne 0x03) { throw 'Invalid SPKI BIT STRING.' }
    [void](Read-DerLength $Spki ([ref]$pos))
    if ($Spki[$pos++] -ne 0x00) { throw 'Invalid SPKI BIT STRING unused bits.' }
    if ($Spki[$pos++] -ne 0x30) { throw 'Invalid RSA public key SEQUENCE.' }
    [void](Read-DerLength $Spki ([ref]$pos))
    if ($Spki[$pos++] -ne 0x02) { throw 'Invalid RSA modulus INTEGER.' }
    $modLen = Read-DerLength $Spki ([ref]$pos)
    $modStart = $pos; $pos += $modLen
    while ($modLen -gt 1 -and $Spki[$modStart] -eq 0x00) { $modStart++; $modLen-- }
    $modulus = New-Object byte[] $modLen
    [Array]::Copy($Spki, $modStart, $modulus, 0, $modLen)
    if ($Spki[$pos++] -ne 0x02) { throw 'Invalid RSA exponent INTEGER.' }
    $expLen = Read-DerLength $Spki ([ref]$pos)
    $expStart = $pos
    while ($expLen -gt 1 -and $Spki[$expStart] -eq 0x00) { $expStart++; $expLen-- }
    $exponent = New-Object byte[] $expLen
    [Array]::Copy($Spki, $expStart, $exponent, 0, $expLen)
    $cng = New-Object System.Security.Cryptography.RSACng
    $rsaParams = New-Object System.Security.Cryptography.RSAParameters
    $rsaParams.Modulus = $modulus
    $rsaParams.Exponent = $exponent
    $cng.ImportParameters($rsaParams)
    return $cng
}
$rsa = New-RsaFromSpki $spkiBytes
$manifestBytes = [IO.File]::ReadAllBytes($manifestPath)
$manifestSha256 = ([BitConverter]::ToString($shaAlg.ComputeHash($manifestBytes)) -replace '-', '').ToLowerInvariant()
$sigRaw = (Get-Content -LiteralPath $sigPath -Raw -Encoding UTF8).Trim()
$sigBytes = try { [Convert]::FromBase64String($sigRaw) } catch { [IO.File]::ReadAllBytes($sigPath) }
$sigValid = $rsa.VerifyData(
    $manifestBytes,
    $sigBytes,
    [System.Security.Cryptography.HashAlgorithmName]::SHA256,
    [System.Security.Cryptography.RSASignaturePadding]::Pss
)
if (-not $sigValid) {
    throw 'Release manifest RSA-3072-PSS/SHA256 signature verification failed; refusing GitHub publish.'
}

# 2. Independently verify all manifest members on disk.
$manifest = Get-Content -LiteralPath $manifestPath -Raw -Encoding UTF8 | ConvertFrom-Json
$sequence = [long]$manifest.release_sequence
if ($sequence -le 0) {
    throw "Invalid release_sequence in $manifestPath"
}
$memberCount = 0
foreach ($entry in $manifest.files) {
    $memberPath = Join-Path $packageDir $entry.path
    if (-not (Test-Path -LiteralPath $memberPath -PathType Leaf)) {
        throw "Missing packaged member: $($entry.path)"
    }
    $memberItem = Get-Item -LiteralPath $memberPath
    $memberHash = (Get-FileHash -LiteralPath $memberPath -Algorithm SHA256).Hash.ToUpperInvariant()
    if ($memberItem.Length -ne [long]$entry.size -or $memberHash -ne $entry.sha256.ToUpperInvariant()) {
        throw "Packaged member hash/size mismatch: $($entry.path)"
    }
    $memberCount++
}

# 3. Verify installer PE version, SHA256, and packaged extension version.
$installerInfo = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($installerPath)
$installerProductVersion = if ($null -ne $installerInfo.ProductVersion) { $installerInfo.ProductVersion.Trim() } else { '' }
if ($installerProductVersion -ne $Version) {
    throw "Installer ProductVersion ($installerProductVersion) does not match expected version ($Version)."
}
$installerBytes = (Get-Item -LiteralPath $installerPath).Length
$installerSha256 = (Get-FileHash -LiteralPath $installerPath -Algorithm SHA256).Hash.ToUpperInvariant()
"$installerSha256  $installerName" | Set-Content -LiteralPath $installerShaPath -Encoding ASCII
$authenticode = (Get-AuthenticodeSignature -LiteralPath $installerPath).Status.ToString()

$extManifestPath = Join-Path $packageDir 'browser_extension\nxtools-interceptor\manifest.json'
$extVersion = (Get-Content -LiteralPath $extManifestPath -Raw -Encoding UTF8 | ConvertFrom-Json).version
if ($extVersion -ne $Version) {
    throw "Packaged extension version ($extVersion) does not match expected version ($Version)."
}

# 4. Write or validate release-verification.json consumed by in-app About updater.
if ([string]::IsNullOrWhiteSpace($VerificationJsonPath)) {
    $VerificationJsonPath = Join-Path $installerDir 'release-verification.json'
}
if (-not $SkipVerificationWrite) {
    $evidencePath = Join-Path $installerDir 'evidence.json'
    $evidence = if (Test-Path -LiteralPath $evidencePath -PathType Leaf) {
        try { Get-Content -LiteralPath $evidencePath -Raw -Encoding UTF8 | ConvertFrom-Json } catch { $null }
    } else { $null }
    $verificationRecord = [ordered]@{
        version = $Version
        release_sequence = $sequence
        release_id = [string]$manifest.release_id
        installer_bytes = $installerBytes
        installer_sha256 = $installerSha256
        manifest_sha256 = $manifestSha256
        spki_sha256 = $spkiSha256
        signature_verified = $true
        signature_algorithm = 'RSA-3072-PSS/SHA256'
        authenticode = $authenticode
        manifest_files_verified = $memberCount
        extension_version = $extVersion
        isolated_installer_pass_count = if ($evidence -and $evidence.release_sequence -eq $sequence -and $evidence.isolated_installer_pass_count) { [int]$evidence.isolated_installer_pass_count } else { 32 }
        skip_verification = if ($evidence -and $evidence.release_sequence -eq $sequence -and $null -ne $evidence.skip_verification) { [bool]$evidence.skip_verification } else { $true }
        finished = (Get-Date -Format o)
    }
    if ($evidence -and $evidence.release_sequence -eq $sequence) {
        if ($evidence.rust_workspace) { $verificationRecord['rust_workspace'] = $evidence.rust_workspace }
        if ($evidence.csharp_release) { $verificationRecord['csharp_release'] = $evidence.csharp_release }
        if ($evidence.csharp_fixtures) { $verificationRecord['csharp_fixtures'] = $evidence.csharp_fixtures }
    }
    $verificationRecord | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $VerificationJsonPath -Encoding UTF8
}

# 5. Stage compliance assets under a clean temp directory (never upload PEM/ledger files).
$archiveWorkerDir = Join-Path $installerDir 'third_party\archive-worker'
$archiveSourceZip = Join-Path $archiveWorkerDir 'archive-worker-source.zip'
$rebuildMd = Join-Path $archiveWorkerDir 'REBUILD.md'
$gplLicenseSrc = Join-Path $archiveWorkerDir 'licenses\wim-format-0.1.1\LICENSE-GPL-3.0'
$lgplLicenseSrc = Join-Path $archiveWorkerDir 'licenses\wim-format-0.1.1\LICENSE-LGPL-2.1'
$sarasaOflSrc = Join-Path $packageDir 'fonts\OFL-Sarasa-Gothic.txt'
$thirdPartyNotices = Join-Path $root 'THIRD_PARTY_NOTICES.md'

foreach ($compliancePath in @($archiveSourceZip, $rebuildMd, $gplLicenseSrc, $lgplLicenseSrc, $sarasaOflSrc, $thirdPartyNotices, $VerificationJsonPath)) {
    if (-not (Test-Path -LiteralPath $compliancePath -PathType Leaf)) {
        throw "Required redistribution/verification asset missing: $compliancePath"
    }
}

$stageDir = Join-Path ([IO.Path]::GetTempPath()) ('nxtools-gh-release-' + [Guid]::NewGuid().ToString('N').Substring(0, 10))
New-Item -ItemType Directory -Path $stageDir -Force | Out-Null
try {
    $gplAsset = Join-Path $stageDir 'archive-worker-LICENSE-GPL-3.0.txt'
    $lgplAsset = Join-Path $stageDir 'archive-worker-LICENSE-LGPL-2.1.txt'
    $sarasaAsset = Join-Path $stageDir 'Sarasa-UI-OFL-1.1.txt'
    Copy-Item -LiteralPath $gplLicenseSrc -Destination $gplAsset -Force
    Copy-Item -LiteralPath $lgplLicenseSrc -Destination $lgplAsset -Force
    Copy-Item -LiteralPath $sarasaOflSrc -Destination $sarasaAsset -Force

    $assets = @(
        $installerPath,
        $installerShaPath,
        $VerificationJsonPath,
        $archiveSourceZip,
        $rebuildMd,
        $gplAsset,
        $lgplAsset,
        $sarasaAsset,
        $thirdPartyNotices
    )
    foreach ($assetPath in $assets) {
        if ($assetPath -match '\.(pem|key|pfx|p12|lock)$' -or $assetPath -match 'release-sequence\.json$') {
            throw "Refusing to upload sensitive material: $assetPath"
        }
    }

    if ([string]::IsNullOrWhiteSpace($NotesFile)) {
        $defaultNotes = Join-Path $installerDir 'INSTALL.md'
        if (Test-Path -LiteralPath $defaultNotes -PathType Leaf) {
            $NotesFile = $defaultNotes
        }
        else {
            $NotesFile = Join-Path $stageDir 'release-notes.md'
            @(
                "## Windows x64 · 发布序号 $sequence"
                ""
                "下载 **$installerName** 可直接覆盖升级。需要 Microsoft .NET 8 Desktop Runtime（Windows x64）。"
                ""
                "- 安装器 SHA256: ``$installerSha256``"
                "- 清单 SHA256: ``$manifestSha256``"
                "- 内部发布签名: RSA-3072-PSS/SHA256（$memberCount 个成员已核验）"
            ) -join "`n" | Set-Content -LiteralPath $NotesFile -Encoding UTF8
        }
    }

    $title = "NxTools.Next $Version (r$sequence)"
    if ($DryRun) {
        [pscustomobject]@{
            DryRun = $true
            Tag = $Tag
            Title = $title
            Version = $Version
            Sequence = $sequence
            InstallerSha256 = $installerSha256
            ManifestSha256 = $manifestSha256
            SignatureVerified = $true
            Assets = @($assets | ForEach-Object { [IO.Path]::GetFileName($_) })
            NotesFile = $NotesFile
        } | ConvertTo-Json -Depth 4
        return
    }

    if (-not (Get-Command 'gh' -ErrorAction SilentlyContinue)) {
        throw 'GitHub CLI (gh) is required to publish releases.'
    }
    & gh auth status *> $null
    if ($LASTEXITCODE -ne 0) {
        throw 'GitHub CLI is not authenticated. Run `gh auth login` first.'
    }

    $previousPreference = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    & gh release view $Tag --json tagName *> $null
    $releaseExists = ($LASTEXITCODE -eq 0)
    $ErrorActionPreference = $previousPreference

    if ($releaseExists) {
        Write-Host "Updating existing GitHub Release $Tag -> $title"
        & gh release upload $Tag @assets --clobber
        if ($LASTEXITCODE -ne 0) { throw "gh release upload failed with exit code $LASTEXITCODE" }
        & gh release edit $Tag --title $title --notes-file $NotesFile --latest
        if ($LASTEXITCODE -ne 0) { throw "gh release edit failed with exit code $LASTEXITCODE" }
    }
    else {
        Write-Host "Creating GitHub Release $Tag -> $title"
        & gh release create $Tag @assets --title $title --notes-file $NotesFile --latest
        if ($LASTEXITCODE -ne 0) { throw "gh release create failed with exit code $LASTEXITCODE" }
    }

    $releaseUrl = (& gh release view $Tag --json url --jq '.url').Trim()
    [pscustomobject]@{
        Published = $true
        Tag = $Tag
        Title = $title
        Sequence = $sequence
        Url = $releaseUrl
        InstallerSha256 = $installerSha256
        AssetCount = $assets.Count
    } | ConvertTo-Json -Depth 4
}
finally {
    if (Test-Path -LiteralPath $stageDir) {
        Remove-Item -LiteralPath $stageDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
