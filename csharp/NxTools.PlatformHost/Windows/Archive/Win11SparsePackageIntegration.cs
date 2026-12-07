using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Xml;
using System.Xml.Linq;
using Microsoft.Win32;
using NxTools.PlatformHost.Diagnostics;

namespace NxTools.PlatformHost.Windows.Archive;

internal static class Win11SparsePackageIdentity
{
    internal const string PackageName = "NxTools.Next.ShellContextMenu";
    internal const string PackagePublisher = "CN=NxTools";
    internal const string PackageFamilyName = "NxTools.Next.ShellContextMenu_8zn9ybdgdzx28";
    internal const string VerbId = "NxToolsArchiveMenu";
    internal static readonly Guid RootCommandClsid = new("6B7A4F21-9D38-4E6B-A8B2-71C4E90D52F3");

    internal const string SparseDirectoryName = "win11-shell";
    internal const string ManifestRelativePath = "win11-shell/AppxManifest.xml";
    internal const string MsixRelativePath = "win11-shell/NxTools.ShellSparse.msix";
    internal const string Logo44RelativePath = "win11-shell/Assets/Square44x44Logo.png";
    internal const string Logo150RelativePath = "win11-shell/Assets/Square150x150Logo.png";
    internal const int MinimumWin11Build = 22000;
}

internal enum Win11RegistrationCapability
{
    UnsupportedOs,
    MissingSparseAssets,
    InvalidSparseManifest,
    UnsignedDeveloperModeDisabled,
    DeveloperModeExternalLocation,
    TrustedSignedMsix,
}

internal sealed record Win11CapabilitySnapshot(
    Win11RegistrationCapability Capability,
    int OsBuild,
    bool ManifestValid,
    bool HasMsix,
    bool HasTrustedMsixSignature,
    bool DeveloperModeEnabled,
    string? ManifestPath,
    string? MsixPath,
    string? FailureReason)
{
    internal bool CanRegister => Capability is Win11RegistrationCapability.TrustedSignedMsix
        or Win11RegistrationCapability.DeveloperModeExternalLocation;

    internal string CapabilityWireName => Capability switch
    {
        Win11RegistrationCapability.TrustedSignedMsix => "trusted_signed_msix",
        Win11RegistrationCapability.DeveloperModeExternalLocation => "developer_mode_external_location",
        Win11RegistrationCapability.UnsupportedOs => "unsupported_os",
        Win11RegistrationCapability.MissingSparseAssets => "missing_sparse_assets",
        Win11RegistrationCapability.InvalidSparseManifest => "invalid_sparse_manifest",
        _ => "unsigned_developer_mode_disabled",
    };
}

internal sealed record Win11PackageLookupResult(
    bool Found,
    string? PackageFullName,
    string? ExternalLocation,
    int? NativeErrorCode);

internal sealed record Win11PackageDeploymentResult(
    bool Succeeded,
    int? NativeErrorCode,
    string? FailureCode);

internal sealed record Win11RegistrationRequest(
    string ExternalLocationDirectory,
    string? MsixPath,
    string ManifestPath,
    bool AllowUnsigned,
    bool UseManifestRegister);

internal sealed record Win11PrimaryMenuResult(
    [property: JsonPropertyName("status")] string Status,
    [property: JsonPropertyName("active")] bool Active,
    [property: JsonPropertyName("capability")] string Capability,
    [property: JsonPropertyName("mode")] string? Mode,
    [property: JsonPropertyName("package_full_name")] string? PackageFullName,
    [property: JsonPropertyName("failure")] string? Failure,
    [property: JsonPropertyName("native_error_code")] int? NativeErrorCode);

internal interface IWin11CapabilityProbe
{
    Win11CapabilitySnapshot Probe(string packageDirectory);
}

internal interface IWin11PackageDeployment
{
    Win11PackageLookupResult FindCurrentUserPackage(string packageFamilyName);
    Win11PackageDeploymentResult RegisterSparsePackage(Win11RegistrationRequest request, CancellationToken cancellation);
    Win11PackageDeploymentResult RemovePackage(string packageFullName, CancellationToken cancellation);
}

internal interface IWin11MenuProfileStore
{
    void Save(bool enabled, IReadOnlyList<string> extensions, IReadOnlyList<string> menuCommands);
    void Delete();
}

internal interface IWin11SparsePackageService
{
    Win11PrimaryMenuResult GetStatus(string? executablePath);
    Win11PrimaryMenuResult Apply(string executablePath, ArchiveIntegrationIntent intent, Guid correlationId, CancellationToken cancellation);
    Win11PrimaryMenuResult Remove(string? executablePath, Guid correlationId, CancellationToken cancellation);
}

internal static class Win11SparseManifestValidator
{
    private const int MaxManifestBytes = 256 * 1024;
    private static readonly XNamespace NsDefault = "http://schemas.microsoft.com/appx/manifest/foundation/windows10";
    private static readonly XNamespace NsUap10 = "http://schemas.microsoft.com/appx/manifest/uap/windows10/10";
    private static readonly XNamespace NsDesktop4 = "http://schemas.microsoft.com/appx/manifest/desktop/windows10/4";
    private static readonly XNamespace NsDesktop5 = "http://schemas.microsoft.com/appx/manifest/desktop/windows10/5";
    private static readonly XNamespace NsCom = "http://schemas.microsoft.com/appx/manifest/com/windows10";

    internal static (bool Valid, string? Reason) ValidateFile(string manifestPath)
    {
        try
        {
            var info = new FileInfo(manifestPath);
            if (!info.Exists || info.Length <= 0 || info.Length > MaxManifestBytes)
                return (false, "manifest_size_invalid");
            if ((info.Attributes & FileAttributes.ReparsePoint) != 0)
                return (false, "manifest_reparse_rejected");
            using var stream = File.OpenRead(manifestPath);
            return ValidateStream(stream);
        }
        catch (Exception)
        {
            return (false, "manifest_unreadable");
        }
    }

    internal static (bool Valid, string? Reason) ValidateStream(Stream stream)
    {
        try
        {
            var settings = new XmlReaderSettings
            {
                DtdProcessing = DtdProcessing.Prohibit,
                XmlResolver = null,
                MaxCharactersInDocument = MaxManifestBytes,
            };
            using var reader = XmlReader.Create(stream, settings);
            var doc = XDocument.Load(reader, LoadOptions.None);
            var pkg = doc.Root;
            if (pkg is null || pkg.Name != NsDefault + "Package")
                return (false, "invalid_package_root");

            var identity = pkg.Element(NsDefault + "Identity");
            if (identity is null ||
                !string.Equals((string?)identity.Attribute("Name"), Win11SparsePackageIdentity.PackageName, StringComparison.Ordinal) ||
                !string.Equals((string?)identity.Attribute("Publisher"), Win11SparsePackageIdentity.PackagePublisher, StringComparison.Ordinal) ||
                !string.Equals((string?)identity.Attribute("ProcessorArchitecture"), "x64", StringComparison.OrdinalIgnoreCase))
                return (false, "identity_mismatch");

            var properties = pkg.Element(NsDefault + "Properties");
            var allowExternal = (string?)properties?.Element(NsUap10 + "AllowExternalContent");
            if (!string.Equals(allowExternal, "true", StringComparison.OrdinalIgnoreCase))
                return (false, "allow_external_content_missing");

            var applications = pkg.Element(NsDefault + "Applications")?.Elements(NsDefault + "Application").ToArray() ?? [];
            var app = applications.FirstOrDefault(node =>
                string.Equals((string?)node.Attribute("Executable"), "NxTools.exe", StringComparison.OrdinalIgnoreCase));
            if (app is null) return (false, "application_executable_mismatch");

            var extensions = app.Element(NsDefault + "Extensions");
            if (extensions is null) return (false, "extensions_missing");

            var contextExt = extensions.Elements(NsDesktop4 + "Extension")
                .FirstOrDefault(e => string.Equals((string?)e.Attribute("Category"), "windows.fileExplorerContextMenus", StringComparison.Ordinal));
            var menus = contextExt?.Element(NsDesktop4 + "FileExplorerContextMenus");
            if (menus is null) return (false, "context_menu_extension_missing");

            var rootClsid = Win11SparsePackageIdentity.RootCommandClsid.ToString("D");
            var hasStarVerb = menus.Elements(NsDesktop4 + "ItemType")
                .Where(item => string.Equals((string?)item.Attribute("Type"), "*", StringComparison.Ordinal))
                .SelectMany(item => item.Elements(NsDesktop4 + "Verb"))
                .Any(verb => VerbMatches(verb, Win11SparsePackageIdentity.VerbId, rootClsid));
            var hasDirVerb = menus.Elements(NsDesktop5 + "ItemType")
                .Where(item => string.Equals((string?)item.Attribute("Type"), "Directory", StringComparison.Ordinal))
                .SelectMany(item => item.Elements(NsDesktop5 + "Verb"))
                .Any(verb => VerbMatches(verb, Win11SparsePackageIdentity.VerbId, rootClsid));
            if (!hasStarVerb || !hasDirVerb)
                return (false, "context_menu_verbs_missing");

            var comExt = extensions.Elements(NsCom + "Extension")
                .FirstOrDefault(e => string.Equals((string?)e.Attribute("Category"), "windows.comServer", StringComparison.Ordinal));
            var exeServer = comExt?.Element(NsCom + "ComServer")?.Elements(NsCom + "ExeServer")
                .FirstOrDefault(server => string.Equals((string?)server.Attribute("Executable"), ArchiveSelectionHandlerPlan.HelperExecutableName, StringComparison.OrdinalIgnoreCase));
            if (exeServer is null) return (false, "com_exeserver_missing");

            var registeredClsids = exeServer.Elements(NsCom + "Class")
                .Select(c => (string?)c.Attribute("Id"))
                .Where(id => Guid.TryParse(id, out _))
                .Select(id => Guid.Parse(id!))
                .ToHashSet();
            if (!registeredClsids.Contains(Win11SparsePackageIdentity.RootCommandClsid))
                return (false, "root_clsid_missing");
            foreach (var command in ArchiveSelectionHandlerPlan.Commands)
            {
                if (!registeredClsids.Contains(command.Clsid))
                    return (false, "verb_clsid_missing");
            }
            return (true, null);
        }
        catch (Exception)
        {
            return (false, "manifest_parse_failed");
        }
    }

    private static bool VerbMatches(XElement verb, string expectedId, string expectedClsid) =>
        string.Equals((string?)verb.Attribute("Id"), expectedId, StringComparison.Ordinal) &&
        Guid.TryParse((string?)verb.Attribute("Clsid"), out var parsed) &&
        string.Equals(parsed.ToString("D"), expectedClsid, StringComparison.OrdinalIgnoreCase);
}

internal sealed class WindowsWin11CapabilityProbe : IWin11CapabilityProbe
{
    private readonly Func<int> _osBuild;
    private readonly Func<bool> _developerMode;
    private readonly Func<string, string, bool> _verifyMsixTrust;

    internal WindowsWin11CapabilityProbe(
        Func<int>? osBuild = null,
        Func<bool>? developerMode = null,
        Func<string, string, bool>? verifyMsixTrust = null)
    {
        _osBuild = osBuild ?? (() => Environment.OSVersion.Version.Build);
        _developerMode = developerMode ?? ReadDeveloperModeEnabled;
        _verifyMsixTrust = verifyMsixTrust ?? VerifyAuthenticodeTrust;
    }

    public Win11CapabilitySnapshot Probe(string packageDirectory)
    {
        var build = _osBuild();
        if (build < Win11SparsePackageIdentity.MinimumWin11Build)
        {
            return new(Win11RegistrationCapability.UnsupportedOs, build, false, false, false, false,
                null, null, "os_build_below_win11");
        }

        var manifestPath = Path.Combine(packageDirectory, Win11SparsePackageIdentity.ManifestRelativePath.Replace('/', Path.DirectorySeparatorChar));
        var msixPath = Path.Combine(packageDirectory, Win11SparsePackageIdentity.MsixRelativePath.Replace('/', Path.DirectorySeparatorChar));
        var hasManifest = File.Exists(manifestPath);
        var hasMsix = File.Exists(msixPath) && (File.GetAttributes(msixPath) & FileAttributes.ReparsePoint) == 0;
        if (!hasManifest && !hasMsix)
        {
            return new(Win11RegistrationCapability.MissingSparseAssets, build, false, false, false, false,
                null, null, "sparse_assets_missing");
        }

        var manifestValid = true;
        if (hasManifest)
        {
            var (valid, reason) = Win11SparseManifestValidator.ValidateFile(manifestPath);
            if (!valid)
            {
                return new(Win11RegistrationCapability.InvalidSparseManifest, build, false, hasMsix, false, false,
                    manifestPath, hasMsix ? msixPath : null, reason);
            }
        }

        var trustedSigned = hasMsix && _verifyMsixTrust(msixPath, Win11SparsePackageIdentity.PackagePublisher);
        if (trustedSigned)
        {
            return new(Win11RegistrationCapability.TrustedSignedMsix, build, manifestValid, true, true, _developerMode(),
                hasManifest ? manifestPath : null, msixPath, null);
        }

        var devMode = _developerMode();
        if (devMode)
        {
            return new(Win11RegistrationCapability.DeveloperModeExternalLocation, build, manifestValid, hasMsix, false, true,
                hasManifest ? manifestPath : null, hasMsix ? msixPath : null, null);
        }

        return new(Win11RegistrationCapability.UnsignedDeveloperModeDisabled, build, manifestValid, hasMsix, false, false,
            hasManifest ? manifestPath : null, hasMsix ? msixPath : null, "unsigned_and_developer_mode_off");
    }

    internal static bool ReadDeveloperModeEnabled()
    {
        try
        {
            using var key = Registry.LocalMachine.OpenSubKey(@"SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock", false);
            var value = key?.GetValue("AllowDevelopmentWithoutDevLicense");
            return value is int intVal && intVal == 1;
        }
        catch (Exception)
        {
            return false;
        }
    }

    internal static bool VerifyAuthenticodeTrust(string filePath, string expectedPublisher)
    {
        try
        {
            if (!File.Exists(filePath) || (File.GetAttributes(filePath) & FileAttributes.ReparsePoint) != 0)
                return false;
            var fileInfo = new WinTrustFileInfo(filePath);
            var data = new WinTrustData(fileInfo);
            var action = new Guid("00AAC56B-CD44-11d0-8CC2-00C04FC295EE"); // WINTRUST_ACTION_GENERIC_VERIFY_V2
            var status = WinVerifyTrust(IntPtr.Zero, ref action, ref data);
            try
            {
                if (status != 0) return false;
#pragma warning disable SYSLIB0057
                using var cert = new X509Certificate2(X509Certificate.CreateFromSignedFile(filePath));
#pragma warning restore SYSLIB0057
                return MatchesExpectedPublisher(cert, expectedPublisher);
            }
            finally
            {
                data.StateAction = 2; // WTD_STATEACTION_CLOSE
                _ = WinVerifyTrust(IntPtr.Zero, ref action, ref data);
                data.Dispose();
                fileInfo.Dispose();
            }
        }
        catch (Exception)
        {
            return false;
        }
    }

    internal static bool MatchesExpectedPublisher(X509Certificate2 cert, string expectedPublisher)
    {
        if (string.IsNullOrWhiteSpace(expectedPublisher)) return false;
        try
        {
            var expectedDn = new X500DistinguishedName(expectedPublisher);
            if (cert.SubjectName.RawData.AsSpan().SequenceEqual(expectedDn.RawData))
            {
                return true;
            }
            var actualFormatted = cert.SubjectName.Format(multiLine: false).Trim();
            var expectedFormatted = expectedDn.Format(multiLine: false).Trim();
            return string.Equals(actualFormatted, expectedFormatted, StringComparison.OrdinalIgnoreCase);
        }
        catch (System.Security.Cryptography.CryptographicException)
        {
            return string.Equals(cert.Subject.Trim(), expectedPublisher.Trim(), StringComparison.OrdinalIgnoreCase);
        }
    }

    [DllImport("wintrust.dll", ExactSpelling = true, SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern int WinVerifyTrust(IntPtr hwnd, ref Guid pgActionId, ref WinTrustData pWVTData);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct WinTrustFileInfo : IDisposable
    {
        public uint StructSize;
        public IntPtr FilePathPtr;
        public IntPtr FileHandle;
        public IntPtr KnownSubject;

        public WinTrustFileInfo(string path)
        {
            StructSize = (uint)Marshal.SizeOf<WinTrustFileInfo>();
            FilePathPtr = Marshal.StringToCoTaskMemUni(path);
            FileHandle = IntPtr.Zero;
            KnownSubject = IntPtr.Zero;
        }

        public void Dispose()
        {
            if (FilePathPtr != IntPtr.Zero)
            {
                Marshal.FreeCoTaskMem(FilePathPtr);
                FilePathPtr = IntPtr.Zero;
            }
        }
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct WinTrustData : IDisposable
    {
        public uint StructSize;
        public IntPtr PolicyCallbackData;
        public IntPtr SipClientData;
        public uint UIChoice;
        public uint RevocationChecks;
        public uint UnionChoice;
        public IntPtr FileInfoPtr;
        public uint StateAction;
        public IntPtr StateData;
        public IntPtr UrlReference;
        public uint ProvFlags;
        public uint UIContext;
        public IntPtr SignatureSettings;

        public WinTrustData(WinTrustFileInfo fileInfo)
        {
            StructSize = (uint)Marshal.SizeOf<WinTrustData>();
            PolicyCallbackData = IntPtr.Zero;
            SipClientData = IntPtr.Zero;
            UIChoice = 2; // WTD_UI_NONE
            RevocationChecks = 0; // WTD_REVOKE_NONE
            UnionChoice = 1; // WTD_CHOICE_FILE
            FileInfoPtr = Marshal.AllocHGlobal(Marshal.SizeOf<WinTrustFileInfo>());
            Marshal.StructureToPtr(fileInfo, FileInfoPtr, false);
            StateAction = 1; // WTD_STATEACTION_VERIFY
            StateData = IntPtr.Zero;
            UrlReference = IntPtr.Zero;
            ProvFlags = 0x00000010; // WTD_SAFER_FLAG
            UIContext = 0;
            SignatureSettings = IntPtr.Zero;
        }

        public void Dispose()
        {
            if (FileInfoPtr != IntPtr.Zero)
            {
                Marshal.FreeHGlobal(FileInfoPtr);
                FileInfoPtr = IntPtr.Zero;
            }
        }
    }
}

internal sealed class WindowsWin11PackageDeployment : IWin11PackageDeployment
{
    private const int ErrorInsufficientBuffer = 122;
    private const int PackagePathTypeEffectiveExternal = 5;

    public Win11PackageLookupResult FindCurrentUserPackage(string packageFamilyName)
    {
        try
        {
            uint count = 0;
            uint bufferLen = 0;
            var rc = GetPackagesByPackageFamily(packageFamilyName, ref count, IntPtr.Zero, ref bufferLen, IntPtr.Zero);
            if (rc == 0 || count == 0)
                return new Win11PackageLookupResult(false, null, null, rc == 0 ? null : rc);
            if (rc != ErrorInsufficientBuffer)
                return new Win11PackageLookupResult(false, null, null, rc);

            var ptrs = Marshal.AllocHGlobal(checked((int)(count * (uint)IntPtr.Size)));
            var buffer = Marshal.AllocHGlobal(checked((int)(bufferLen * sizeof(char))));
            try
            {
                rc = GetPackagesByPackageFamily(packageFamilyName, ref count, ptrs, ref bufferLen, buffer);
                if (rc != 0 || count == 0)
                    return new Win11PackageLookupResult(false, null, null, rc == 0 ? null : rc);
                var firstPtr = Marshal.ReadIntPtr(ptrs, 0);
                var fullName = Marshal.PtrToStringUni(firstPtr);
                if (string.IsNullOrEmpty(fullName))
                    return new Win11PackageLookupResult(false, null, null, null);
                var external = QueryPackageExternalPath(fullName);
                return new Win11PackageLookupResult(true, fullName, external, null);
            }
            finally
            {
                Marshal.FreeHGlobal(ptrs);
                Marshal.FreeHGlobal(buffer);
            }
        }
        catch (Exception error)
        {
            return new Win11PackageLookupResult(false, null, null, error.HResult);
        }
    }

    private static string? QueryPackageExternalPath(string packageFullName)
    {
        uint length = 0;
        var rc = GetPackagePathByFullName2(packageFullName, PackagePathTypeEffectiveExternal, ref length, null);
        if (rc != ErrorInsufficientBuffer || length == 0) return null;
        var builder = new StringBuilder(checked((int)length));
        rc = GetPackagePathByFullName2(packageFullName, PackagePathTypeEffectiveExternal, ref length, builder);
        return rc == 0 ? builder.ToString() : null;
    }

    public Win11PackageDeploymentResult RegisterSparsePackage(Win11RegistrationRequest request, CancellationToken cancellation)
    {
        var script = """
            $ErrorActionPreference = 'Stop'
            Add-Type -AssemblyName System.Runtime.WindowsRuntime
            [Windows.Management.Deployment.PackageManager, Windows.Management.Deployment, ContentType=WindowsRuntime] | Out-Null
            [Windows.Management.Deployment.DeploymentResult, Windows.Management.Deployment, ContentType=WindowsRuntime] | Out-Null
            [Windows.Management.Deployment.DeploymentProgress, Windows.Management.Deployment, ContentType=WindowsRuntime] | Out-Null
            $asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
                $_.Name -eq 'AsTask' -and $_.IsGenericMethodDefinition -and $_.GetGenericArguments().Count -eq 2 -and $_.GetParameters().Count -eq 1
            })[0]
            $asTask = $asTaskGeneric.MakeGenericMethod([Windows.Management.Deployment.DeploymentResult], [Windows.Management.Deployment.DeploymentProgress])
            $pm = [Windows.Management.Deployment.PackageManager]::new()
            $externalUri = [Uri]::new($env:NXTOOLS_WIN11_EXTERNAL)
            if ($env:NXTOOLS_WIN11_USE_MANIFEST -eq '1') {
                $opts = [Windows.Management.Deployment.RegisterPackageOptions]::new()
                $opts.ExternalLocationUri = $externalUri
                $opts.DeveloperMode = $true
                $opts.AllowUnsigned = $true
                $opts.ForceUpdateFromAnyVersion = $true
                $op = $pm.RegisterPackageByUriAsync([Uri]::new($env:NXTOOLS_WIN11_MANIFEST), $opts)
            } else {
                $opts = [Windows.Management.Deployment.AddPackageOptions]::new()
                $opts.ExternalLocationUri = $externalUri
                $opts.AllowUnsigned = ($env:NXTOOLS_WIN11_ALLOW_UNSIGNED -eq '1')
                $opts.ForceUpdateFromAnyVersion = $true
                $op = $pm.AddPackageByUriAsync([Uri]::new($env:NXTOOLS_WIN11_MSIX), $opts)
            }
            $res = $asTask.Invoke($null, @($op)).GetAwaiter().GetResult()
            $hr = if ($res.ExtendedErrorCode) { $res.ExtendedErrorCode.HResult } else { 0 }
            [pscustomobject]@{ ok = ($hr -eq 0); hresult = $hr } | ConvertTo-Json -Compress
            """;

        var env = new Dictionary<string, string>
        {
            ["NXTOOLS_WIN11_EXTERNAL"] = new Uri(request.ExternalLocationDirectory).AbsoluteUri,
            ["NXTOOLS_WIN11_MANIFEST"] = new Uri(request.ManifestPath).AbsoluteUri,
            ["NXTOOLS_WIN11_MSIX"] = request.MsixPath is null ? "" : new Uri(request.MsixPath).AbsoluteUri,
            ["NXTOOLS_WIN11_ALLOW_UNSIGNED"] = request.AllowUnsigned ? "1" : "0",
            ["NXTOOLS_WIN11_USE_MANIFEST"] = request.UseManifestRegister ? "1" : "0",
        };
        return RunDeploymentScript(script, env, "register", cancellation);
    }

    public Win11PackageDeploymentResult RemovePackage(string packageFullName, CancellationToken cancellation)
    {
        var script = """
            $ErrorActionPreference = 'Stop'
            Add-Type -AssemblyName System.Runtime.WindowsRuntime
            [Windows.Management.Deployment.PackageManager, Windows.Management.Deployment, ContentType=WindowsRuntime] | Out-Null
            [Windows.Management.Deployment.DeploymentResult, Windows.Management.Deployment, ContentType=WindowsRuntime] | Out-Null
            [Windows.Management.Deployment.DeploymentProgress, Windows.Management.Deployment, ContentType=WindowsRuntime] | Out-Null
            $asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
                $_.Name -eq 'AsTask' -and $_.IsGenericMethodDefinition -and $_.GetGenericArguments().Count -eq 2 -and $_.GetParameters().Count -eq 1
            })[0]
            $asTask = $asTaskGeneric.MakeGenericMethod([Windows.Management.Deployment.DeploymentResult], [Windows.Management.Deployment.DeploymentProgress])
            $pm = [Windows.Management.Deployment.PackageManager]::new()
            $op = $pm.RemovePackageAsync($env:NXTOOLS_WIN11_FULLNAME)
            $res = $asTask.Invoke($null, @($op)).GetAwaiter().GetResult()
            $hr = if ($res.ExtendedErrorCode) { $res.ExtendedErrorCode.HResult } else { 0 }
            [pscustomobject]@{ ok = ($hr -eq 0); hresult = $hr } | ConvertTo-Json -Compress
            """;
        var env = new Dictionary<string, string> { ["NXTOOLS_WIN11_FULLNAME"] = packageFullName };
        return RunDeploymentScript(script, env, "remove", cancellation);
    }

    private static Win11PackageDeploymentResult RunDeploymentScript(
        string script,
        IReadOnlyDictionary<string, string> environment,
        string action,
        CancellationToken cancellation)
    {
        try
        {
            cancellation.ThrowIfCancellationRequested();
            var powershell = Path.Combine(Environment.SystemDirectory, "WindowsPowerShell", "v1.0", "powershell.exe");
            var encoded = Convert.ToBase64String(Encoding.Unicode.GetBytes(script));
            var start = new ProcessStartInfo(powershell)
            {
                Arguments = $"-NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {encoded}",
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                StandardOutputEncoding = Encoding.UTF8,
            };
            foreach (var (key, value) in environment)
                start.Environment[key] = value;

            using var process = Process.Start(start);
            if (process is null)
                return new Win11PackageDeploymentResult(false, null, $"win11_{action}_launch_failed");

            var outputTask = process.StandardOutput.ReadToEndAsync(cancellation);
            var errorTask = process.StandardError.ReadToEndAsync(cancellation);
            var deadline = DateTime.UtcNow + TimeSpan.FromSeconds(12);
            while (!process.WaitForExit(50))
            {
                if (cancellation.IsCancellationRequested || DateTime.UtcNow >= deadline)
                {
                    try { process.Kill(true); } catch { }
                    return new Win11PackageDeploymentResult(false, null,
                        cancellation.IsCancellationRequested ? "cancelled" : $"win11_{action}_timeout");
                }
            }
            var stdout = outputTask.GetAwaiter().GetResult().Trim();
            _ = errorTask.GetAwaiter().GetResult();
            if (string.IsNullOrEmpty(stdout))
                return new Win11PackageDeploymentResult(false, process.ExitCode, $"win11_{action}_failed");

            using var doc = JsonDocument.Parse(stdout);
            var ok = doc.RootElement.TryGetProperty("ok", out var okProp) && okProp.GetBoolean();
            int? hresult = doc.RootElement.TryGetProperty("hresult", out var hrProp) && hrProp.TryGetInt32(out var hrVal)
                ? hrVal : null;
            if (ok && process.ExitCode == 0)
                return new Win11PackageDeploymentResult(true, hresult, null);
            return new Win11PackageDeploymentResult(false, hresult ?? process.ExitCode, $"win11_{action}_failed");
        }
        catch (OperationCanceledException)
        {
            return new Win11PackageDeploymentResult(false, null, "cancelled");
        }
        catch (Win32Exception error)
        {
            return new Win11PackageDeploymentResult(false, error.NativeErrorCode, $"win11_{action}_failed");
        }
        catch (Exception error)
        {
            return new Win11PackageDeploymentResult(false, error.HResult, $"win11_{action}_failed");
        }
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern int GetPackagesByPackageFamily(
        string packageFamilyName,
        ref uint count,
        IntPtr packageFullNames,
        ref uint bufferLength,
        IntPtr buffer);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern int GetPackagePathByFullName2(
        string packageFullName,
        int packagePathType,
        ref uint pathLength,
        StringBuilder? path);
}

internal sealed class FileWin11MenuProfileStore(string path) : IWin11MenuProfileStore
{
    internal static FileWin11MenuProfileStore CreateDefault() => new(Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "NxTools", "NxTools.Next", "data", "archive-win11-menu-profile.json"));

    public void Save(bool enabled, IReadOnlyList<string> extensions, IReadOnlyList<string> menuCommands)
    {
        var payload = new
        {
            version = 1,
            enabled,
            extensions = extensions.ToArray(),
            menu_commands = menuCommands.ToArray(),
        };
        var bytes = JsonSerializer.SerializeToUtf8Bytes(payload, Protocol.JsonDefaults.Options);
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        var temporary = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            using (var stream = new FileStream(temporary, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                stream.Write(bytes);
                stream.Flush(true);
            }
            File.Move(temporary, path, true);
        }
        finally
        {
            if (File.Exists(temporary)) File.Delete(temporary);
        }
    }

    public void Delete()
    {
        try
        {
            if (File.Exists(path)) File.Delete(path);
        }
        catch (Exception) { /* best-effort profile cleanup */ }
    }
}

internal sealed class Win11SparsePackageService : IWin11SparsePackageService
{
    private readonly IWin11CapabilityProbe _probe;
    private readonly IWin11PackageDeployment _deployment;
    private readonly IWin11MenuProfileStore _profileStore;
    private readonly IPlatformLog _log;

    internal Win11SparsePackageService(
        IWin11CapabilityProbe probe,
        IWin11PackageDeployment deployment,
        IWin11MenuProfileStore profileStore,
        IPlatformLog log)
    {
        _probe = probe;
        _deployment = deployment;
        _profileStore = profileStore;
        _log = log;
    }

    internal static Win11SparsePackageService CreateProduct(IPlatformLog log) =>
        new(new WindowsWin11CapabilityProbe(),
            new WindowsWin11PackageDeployment(),
            FileWin11MenuProfileStore.CreateDefault(),
            log);

    public Win11PrimaryMenuResult GetStatus(string? executablePath)
    {
        var directory = string.IsNullOrWhiteSpace(executablePath)
            ? AppContext.BaseDirectory
            : Path.GetDirectoryName(executablePath) ?? AppContext.BaseDirectory;
        var cap = _probe.Probe(directory);
        var lookup = _deployment.FindCurrentUserPackage(Win11SparsePackageIdentity.PackageFamilyName);
        if (!lookup.Found || string.IsNullOrWhiteSpace(lookup.PackageFullName))
        {
            return new Win11PrimaryMenuResult(
                cap.CanRegister ? "not_registered" : "fallback_classic",
                false,
                cap.CapabilityWireName,
                null,
                null,
                cap.FailureReason,
                lookup.NativeErrorCode);
        }

        var externalMatches = !string.IsNullOrWhiteSpace(lookup.ExternalLocation) &&
            string.Equals(
                Path.GetFullPath(lookup.ExternalLocation).TrimEnd('\\'),
                Path.GetFullPath(directory).TrimEnd('\\'),
                StringComparison.OrdinalIgnoreCase);
        if (!externalMatches)
        {
            return new Win11PrimaryMenuResult(
                "fallback_classic",
                false,
                cap.CapabilityWireName,
                null,
                lookup.PackageFullName,
                "external_location_mismatch",
                null);
        }

        var mode = cap.Capability == Win11RegistrationCapability.TrustedSignedMsix ? "signed_msix" : "developer_mode";
        return new Win11PrimaryMenuResult(
            "active",
            true,
            cap.CapabilityWireName,
            mode,
            lookup.PackageFullName,
            null,
            null);
    }

    public Win11PrimaryMenuResult Apply(
        string executablePath,
        ArchiveIntegrationIntent intent,
        Guid correlationId,
        CancellationToken cancellation)
    {
        var started = Stopwatch.GetTimestamp();
        var directory = Path.GetDirectoryName(executablePath) ?? AppContext.BaseDirectory;
        var cap = _probe.Probe(directory);
        Write("info", "archive.win11_context_menu.accepted", correlationId, new Dictionary<string, object?>
        {
            ["action"] = "apply",
            ["capability"] = cap.CapabilityWireName,
            ["os_build"] = cap.OsBuild,
            ["developer_mode"] = cap.DeveloperModeEnabled,
            ["trusted_msix"] = cap.HasTrustedMsixSignature,
        });

        if (!cap.CanRegister)
        {
            _profileStore.Delete();
            CleanupExistingIfAny(correlationId, cancellation);
            var fallback = new Win11PrimaryMenuResult(
                "fallback_classic",
                false,
                cap.CapabilityWireName,
                null,
                null,
                cap.FailureReason ?? "capability_unavailable",
                null);
            WriteTerminal(correlationId, "apply", fallback, started);
            return fallback;
        }

        Write("info", "archive.win11_context_menu.started", correlationId, new Dictionary<string, object?>
        {
            ["action"] = "apply",
            ["capability"] = cap.CapabilityWireName,
        });

        _profileStore.Save(true, intent.Extensions ?? [], intent.MenuCommands);

        var request = new Win11RegistrationRequest(
            directory,
            cap.MsixPath,
            cap.ManifestPath ?? Path.Combine(directory, Win11SparsePackageIdentity.ManifestRelativePath.Replace('/', Path.DirectorySeparatorChar)),
            AllowUnsigned: cap.Capability == Win11RegistrationCapability.DeveloperModeExternalLocation,
            UseManifestRegister: cap.Capability == Win11RegistrationCapability.DeveloperModeExternalLocation && !cap.HasMsix);

        var deployResult = _deployment.RegisterSparsePackage(request, cancellation);
        if (!deployResult.Succeeded)
        {
            _profileStore.Delete();
            var fallback = new Win11PrimaryMenuResult(
                "fallback_classic",
                false,
                cap.CapabilityWireName,
                null,
                null,
                deployResult.FailureCode ?? "registration_failed",
                deployResult.NativeErrorCode);
            WriteTerminal(correlationId, "apply", fallback, started);
            return fallback;
        }

        var verified = _deployment.FindCurrentUserPackage(Win11SparsePackageIdentity.PackageFamilyName);
        if (!verified.Found || string.IsNullOrWhiteSpace(verified.PackageFullName))
        {
            _profileStore.Delete();
            var unverified = new Win11PrimaryMenuResult(
                "fallback_classic",
                false,
                cap.CapabilityWireName,
                null,
                null,
                "registration_not_observed",
                verified.NativeErrorCode);
            WriteTerminal(correlationId, "apply", unverified, started);
            return unverified;
        }

        var mode = cap.Capability == Win11RegistrationCapability.TrustedSignedMsix ? "signed_msix" : "developer_mode";
        var active = new Win11PrimaryMenuResult(
            "active",
            true,
            cap.CapabilityWireName,
            mode,
            verified.PackageFullName,
            null,
            null);
        WriteTerminal(correlationId, "apply", active, started);
        return active;
    }

    public Win11PrimaryMenuResult Remove(string? executablePath, Guid correlationId, CancellationToken cancellation)
    {
        var started = Stopwatch.GetTimestamp();
        var directory = string.IsNullOrWhiteSpace(executablePath)
            ? AppContext.BaseDirectory
            : Path.GetDirectoryName(executablePath) ?? AppContext.BaseDirectory;
        var cap = _probe.Probe(directory);
        _profileStore.Delete();

        var existing = _deployment.FindCurrentUserPackage(Win11SparsePackageIdentity.PackageFamilyName);
        if (!existing.Found || string.IsNullOrWhiteSpace(existing.PackageFullName))
        {
            var absent = new Win11PrimaryMenuResult(
                "not_registered",
                false,
                cap.CapabilityWireName,
                null,
                null,
                null,
                existing.NativeErrorCode);
            WriteTerminal(correlationId, "remove", absent, started);
            return absent;
        }

        Write("info", "archive.win11_context_menu.started", correlationId, new Dictionary<string, object?>
        {
            ["action"] = "remove",
            ["capability"] = cap.CapabilityWireName,
        });

        var removed = _deployment.RemovePackage(existing.PackageFullName, cancellation);
        if (!removed.Succeeded)
        {
            var failed = new Win11PrimaryMenuResult(
                "failed",
                true,
                cap.CapabilityWireName,
                null,
                existing.PackageFullName,
                removed.FailureCode ?? "win11_remove_failed",
                removed.NativeErrorCode);
            WriteTerminal(correlationId, "remove", failed, started);
            return failed;
        }

        var postCheck = _deployment.FindCurrentUserPackage(Win11SparsePackageIdentity.PackageFamilyName);
        if (postCheck.Found)
        {
            var stillPresent = new Win11PrimaryMenuResult(
                "failed",
                true,
                cap.CapabilityWireName,
                null,
                postCheck.PackageFullName,
                "win11_remove_incomplete",
                postCheck.NativeErrorCode);
            WriteTerminal(correlationId, "remove", stillPresent, started);
            return stillPresent;
        }

        var result = new Win11PrimaryMenuResult(
            "reverted",
            false,
            cap.CapabilityWireName,
            null,
            null,
            null,
            null);
        WriteTerminal(correlationId, "remove", result, started);
        return result;
    }

    private void CleanupExistingIfAny(Guid correlationId, CancellationToken cancellation)
    {
        try
        {
            var existing = _deployment.FindCurrentUserPackage(Win11SparsePackageIdentity.PackageFamilyName);
            if (existing.Found && !string.IsNullOrWhiteSpace(existing.PackageFullName))
                _ = _deployment.RemovePackage(existing.PackageFullName, cancellation);
        }
        catch (Exception)
        {
            Write("warn", "archive.win11_context_menu.cleanup_failed", correlationId, new Dictionary<string, object?>());
        }
    }

    private void WriteTerminal(Guid correlationId, string action, Win11PrimaryMenuResult result, long started)
    {
        Write(result.Status == "failed" ? "warn" : "info", "archive.win11_context_menu.terminal", correlationId,
            new Dictionary<string, object?>
            {
                ["action"] = action,
                ["status"] = result.Status,
                ["active"] = result.Active,
                ["capability"] = result.Capability,
                ["mode"] = result.Mode,
                ["failure"] = result.Failure,
                ["native_error_code"] = result.NativeErrorCode,
                ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds,
            });
    }

    private void Write(string level, string eventName, Guid correlationId, IReadOnlyDictionary<string, object?> fields)
    {
        try { _log.Write(level, eventName, correlationId, fields); }
        catch (Exception) { /* Diagnostics never change the operation result. */ }
    }
}
