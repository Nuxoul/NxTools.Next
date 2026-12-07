using System.Runtime.InteropServices;
using System.Text.Json;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Windows.Archive;
using NxTools.ShellSelectionHelper;
using static NxTools.PlatformHost.Tests.ArchiveIntegrationPlanTests;

namespace NxTools.PlatformHost.Tests;

// Reviewed effects: in-memory COM vtables on owned STA, fake capability probe, fake package
// deployment, GUID-owned scratch manifests/profiles only. Never mutates OS PackageManager or Registry.
internal static class ArchiveWin11ContextMenuTests
{
    internal static Task GroupedRootExplorerCommandAndSubCommandsLifecycle() => OnSta(() =>
    {
        var tempRoot = Path.Combine(Path.GetTempPath(), "nxtools-win11-com-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tempRoot);
        try
        {
            var profile = new Win11MenuProfile(true, [".zip", ".7z"], ["open", "extract_smart", "create_zip"]);
            using var lifetime = new ServerLifetime();
            var forwarder = new RecordingForwarder();
            var factory = new ArchiveSelectionClassFactory(
                ShellVerb.Compress,
                forwarder,
                new RecordingLog(),
                lifetime,
                isRoot: true,
                profileProvider: () => profile);

            var explorerIid = typeof(IExplorerCommand).GUID;
            Check(factory.CreateInstance(IntPtr.Zero, ref explorerIid, out var rootPtr) == 0 && rootPtr != IntPtr.Zero,
                "root factory creates IExplorerCommand");
            Check(lifetime.LiveObjects == 1, "root consumes one top-level object slot");

            try
            {
                Check(CallExplorerTitle(rootPtr, IntPtr.Zero, out var titlePtr) == 0, "root title succeeds");
                try { Check(Marshal.PtrToStringUni(titlePtr) == "NxTools", "root title is NxTools"); }
                finally { Marshal.FreeCoTaskMem(titlePtr); }

                Check(CallExplorerCanonicalName(rootPtr, out var canonical) == 0 && canonical == HelperIdentity.RootCommandClsid,
                    "root canonical name matches RootCommandClsid");

                Check(CallExplorerFlags(rootPtr, out var flags) == 0 && flags == 1u,
                    "root declares ECF_HASSUBCOMMANDS");

                // Icon returns S_OK with path when sibling NxTools.exe exists, or S_FALSE when absent.
                var iconHr = CallExplorerIcon(rootPtr, IntPtr.Zero, out var iconPtr);
                if (iconHr == 0)
                {
                    try { Check(Marshal.PtrToStringUni(iconPtr)?.EndsWith(",-2", StringComparison.Ordinal) == true, "icon points to desktop resource -2"); }
                    finally { Marshal.FreeCoTaskMem(iconPtr); }
                }
                else
                {
                    Check(iconHr == 1 && iconPtr == IntPtr.Zero, "absent sibling desktop returns S_FALSE");
                }

                // Selection state: zip file -> enabled; txt file with create_zip -> enabled; txt file without create -> hidden.
                var zipArray = new FakeArray([new FakeItem(@"C:\work\sample.zip")]);
                var zipPtr = Marshal.GetComInterfaceForObject(zipArray, typeof(IShellItemArray));
                try
                {
                    Check(CallExplorerState(rootPtr, zipPtr, out var zipState) == 0 && zipState == 0u,
                        "archive selection enables root menu");
                }
                finally { Marshal.Release(zipPtr); }

                var archiveOnlyProfile = new Win11MenuProfile(true, [".zip"], ["open", "extract_smart"]);
                var archiveOnlyFactory = new ArchiveSelectionClassFactory(
                    ShellVerb.Compress, forwarder, new RecordingLog(), lifetime, isRoot: true, () => archiveOnlyProfile);
                Check(archiveOnlyFactory.CreateInstance(IntPtr.Zero, ref explorerIid, out var archiveOnlyPtr) == 0, "archive-only root");
                var txtPtr = Marshal.GetComInterfaceForObject(new FakeArray([new FakeItem(@"C:\work\readme.txt")]), typeof(IShellItemArray));
                try
                {
                    Check(CallExplorerState(archiveOnlyPtr, txtPtr, out var txtState) == 0 && txtState == 2u,
                        "non-archive selection hides root when only archive commands are enabled");
                }
                finally { Marshal.Release(txtPtr); Marshal.Release(archiveOnlyPtr); }

                // Disabled profile hides root.
                var disabledProfile = new Win11MenuProfile(false, [".zip"], ["open", "create_zip"]);
                var disabledFactory = new ArchiveSelectionClassFactory(
                    ShellVerb.Compress, forwarder, new RecordingLog(), lifetime, isRoot: true, () => disabledProfile);
                Check(disabledFactory.CreateInstance(IntPtr.Zero, ref explorerIid, out var disabledPtr) == 0, "disabled root");
                try
                {
                    Check(CallExplorerState(disabledPtr, IntPtr.Zero, out var disabledState) == 0 && disabledState == 2u,
                        "disabled profile hides root menu");
                }
                finally { Marshal.Release(disabledPtr); }

                // EnumSubCommands yields all 3 configured child commands via real COM IEnumExplorerCommand vtable.
                Check(CallEnumSubCommands(rootPtr, out var enumPtr) == 0 && enumPtr != IntPtr.Zero,
                    "root EnumSubCommands yields IEnumExplorerCommand");
                var childPtrs = new IntPtr[3];
                try
                {
                    Check(CallEnumNext(enumPtr, 1, out var firstChild, out var fetched) == 0 && fetched == 1, "Next(1) fetches first child");
                    childPtrs[0] = firstChild;
                    Check(CallEnumSkip(enumPtr, 1) == 0, "Skip(1) advances");
                    Check(CallEnumNext(enumPtr, 1, out var thirdChild, out fetched) == 0 && fetched == 1, "Next(1) fetches third child (create_zip)");
                    childPtrs[2] = thirdChild;
                    Check(CallEnumNext(enumPtr, 1, out var endChild, out fetched) == 1 && fetched == 0 && endChild == IntPtr.Zero, "end returns S_FALSE");
                    Check(CallEnumReset(enumPtr) == 0, "Reset returns S_OK");
                    IntPtr secondChild = IntPtr.Zero;
                    Check(CallEnumSkip(enumPtr, 1) == 0 && CallEnumNext(enumPtr, 1, out secondChild, out fetched) == 0 && fetched == 1, "Reset + Skip fetches second child");
                    childPtrs[1] = secondChild;

                    // Verify create_zip child dynamic title and single Invoke execution.
                    var createSelection = Marshal.GetComInterfaceForObject(new FakeArray([new FakeItem(@"C:\work\report.txt")]), typeof(IShellItemArray));
                    try
                    {
                        Check(CallExplorerTitle(childPtrs[2], createSelection, out var childTitle) == 0, "child create_zip title");
                        try { Check(Marshal.PtrToStringUni(childTitle) == "压缩为“report.zip”", "child create_zip formats stem title"); }
                        finally { Marshal.FreeCoTaskMem(childTitle); }
                        Check(CallExplorerInvoke(childPtrs[2], createSelection) == 0, "child Invoke forwards selection");
                        Check(forwarder.Calls.Single().Verb == ShellVerb.CompressZip &&
                              forwarder.Calls.Single().Paths.SequenceEqual([@"C:\work\report.txt"]),
                            "child Invoke forwards exact selection once");
                    }
                    finally { Marshal.Release(createSelection); }
                }
                finally
                {
                    foreach (var child in childPtrs) if (child != IntPtr.Zero) Marshal.Release(child);
                    Marshal.Release(enumPtr);
                }
            }
            finally
            {
                Marshal.Release(rootPtr);
            }
            Check(lifetime.LiveObjects == 0 && lifetime.LiveSubObjects == 0 && lifetime.Idle.WaitOne(0),
                "releasing root, enumerator and subcommands retires lifetime cleanly");
        }
        finally { Directory.Delete(tempRoot, true); }
    });

    internal static Task SparseManifestValidationAndCapabilityBoundary()
    {
        var workspace = FindWorkspaceRoot();
        var repoManifest = Path.Combine(workspace, "csharp", "NxTools.ShellSelectionHelper", "Win11Package", "AppxManifest.xml");
        var (valid, reason) = Win11SparseManifestValidator.ValidateFile(repoManifest);
        Check(valid && reason is null, "repo Win11 AppxManifest.xml must pass strict schema/CLSID validation: " + reason);

        var tempRoot = Path.Combine(Path.GetTempPath(), "nxtools-win11-cap-" + Guid.NewGuid().ToString("N"));
        var shellDir = Path.Combine(tempRoot, "win11-shell");
        Directory.CreateDirectory(shellDir);
        try
        {
            var manifestPath = Path.Combine(shellDir, "AppxManifest.xml");
            var msixPath = Path.Combine(shellDir, "NxTools.ShellSparse.msix");
            var originalXml = File.ReadAllText(repoManifest);

            // Missing assets on Win11
            var missingCap = new WindowsWin11CapabilityProbe(() => 22631, () => true, (_, _) => false).Probe(tempRoot);
            Check(missingCap.Capability == Win11RegistrationCapability.MissingSparseAssets && !missingCap.CanRegister,
                "missing sparse assets cannot register");

            File.WriteAllText(manifestPath, originalXml.Replace("NxTools.ShellSelectionHelper.exe", "Evil.exe", StringComparison.Ordinal));
            var badManifestCap = new WindowsWin11CapabilityProbe(() => 22631, () => true, (_, _) => false).Probe(tempRoot);
            Check(badManifestCap.Capability == Win11RegistrationCapability.InvalidSparseManifest && !badManifestCap.CanRegister,
                "tampered ExeServer rejected before capability admission");

            File.WriteAllText(manifestPath, originalXml);
            File.WriteAllBytes(msixPath, [1, 2, 3]);

            var win10Cap = new WindowsWin11CapabilityProbe(() => 19045, () => true, (_, _) => true).Probe(tempRoot);
            Check(win10Cap.Capability == Win11RegistrationCapability.UnsupportedOs && !win10Cap.CanRegister,
                "Win10 build < 22000 reports UnsupportedOs");

            var unsignedNoDev = new WindowsWin11CapabilityProbe(() => 22631, () => false, (_, _) => false).Probe(tempRoot);
            Check(unsignedNoDev.Capability == Win11RegistrationCapability.UnsignedDeveloperModeDisabled && !unsignedNoDev.CanRegister,
                "unsigned MSIX with Developer Mode disabled refuses to fake registration");

            var devMode = new WindowsWin11CapabilityProbe(() => 22631, () => true, (_, _) => false).Probe(tempRoot);
            Check(devMode.Capability == Win11RegistrationCapability.DeveloperModeExternalLocation && devMode.CanRegister,
                "Developer Mode allows unsigned external-location registration");

            var signedNoDev = new WindowsWin11CapabilityProbe(() => 22631, () => false, (_, _) => true).Probe(tempRoot);
            Check(signedNoDev.Capability == Win11RegistrationCapability.TrustedSignedMsix && signedNoDev.CanRegister,
                "trusted signed MSIX works without Developer Mode");
        }
        finally { Directory.Delete(tempRoot, true); }
        return Task.CompletedTask;
    }

    internal static Task CapabilityGatedFallbackAndApplyRevertLifecycle()
    {
        const string executable = @"C:\Program Files\NxTools\NxTools.exe";
        var pkgDir = Path.GetDirectoryName(executable)!;

        // 1. Neither trusted MSIX signature nor Developer Mode: clean fallback to classic + OpenWith, never claims active.
        {
            var store = new FakeArchiveIntegrationStore();
            var ledger = new MemoryLedger();
            var log = new RecordingLog();
            var probe = new FakeCapabilityProbe(Win11RegistrationCapability.UnsignedDeveloperModeDisabled, pkgDir, "unsigned_and_developer_mode_off");
            var deployment = new FakePackageDeployment();
            var profileStore = new MemoryProfileStore();
            var win11 = new Win11SparsePackageService(probe, deployment, profileStore, log);
            var service = ArchiveIntegrationService.CreateProduct(log, store, ledger, () => executable, () => { },
                _ => new ApprovalLease(), null, win11);

            var correlation = Guid.NewGuid();
            var applied = service.Execute(Command("apply", 1, true, true, ".zip"), correlation);
            Check(applied.State == ArchiveShellIntegrationStates.Applied, "classic cascade + OpenWith still apply");
            Check(applied.Win11PrimaryMenu is { Status: "fallback_classic", Active: false, Capability: "unsigned_developer_mode_disabled", Failure: "unsigned_and_developer_mode_off" },
                "unsigned + dev-mode off cleanly reports fallback_classic");
            Check(deployment.RegisterCalls == 0 && !profileStore.Present, "unauthorized registration never attempted");
            Check(log.Entries.Any(e => e.Correlation == correlation && e.Event == "archive.win11_context_menu.terminal"),
                "correlated Win11 diagnostic emitted");
            Check(log.Entries.All(e => e.Fields.Values.All(v => v is not string s || !s.Contains(@"C:\"))),
                "Win11 diagnostics never leak filesystem paths");
        }

        // 2. Developer Mode enabled: Apply registers sparse package, Status confirms active, Revert/Uninstall cleanly removes.
        {
            var store = new FakeArchiveIntegrationStore();
            var ledger = new MemoryLedger();
            var log = new RecordingLog();
            var probe = new FakeCapabilityProbe(Win11RegistrationCapability.DeveloperModeExternalLocation, pkgDir, null);
            var deployment = new FakePackageDeployment();
            var profileStore = new MemoryProfileStore();
            var win11 = new Win11SparsePackageService(probe, deployment, profileStore, log);
            var service = ArchiveIntegrationService.CreateProduct(log, store, ledger, () => executable, () => { },
                _ => new ApprovalLease(), null, win11);

            var applied = service.Execute(Command("apply", 2, true, true, ".zip", ".7z"), Guid.NewGuid());
            Check(applied.State == ArchiveShellIntegrationStates.Applied &&
                  applied.Win11PrimaryMenu is { Status: "active", Active: true, Mode: "developer_mode", Capability: "developer_mode_external_location" } &&
                  deployment.RegisterCalls == 1 && deployment.LastRequest?.AllowUnsigned == true && profileStore.Present,
                "Developer Mode registers sparse package with AllowUnsigned=true and persists menu profile");

            var status = service.Execute(Command("status", 2, true, true, ".zip", ".7z"), Guid.NewGuid());
            Check(status.Win11PrimaryMenu is { Status: "active", Active: true }, "Status observes live sparse package");

            // External location mismatch must not falsely report active!
            deployment.RegisteredExternalLocation = @"C:\OtherInstall\NxTools";
            var mismatched = service.Execute(Command("status", 2, true, true, ".zip", ".7z"), Guid.NewGuid());
            Check(mismatched.Win11PrimaryMenu is { Active: false, Status: "fallback_classic", Failure: "external_location_mismatch" },
                "mismatched external location does not misreport active");
            deployment.RegisteredExternalLocation = pkgDir;

            // Turning off classic cascade via Apply removes Win11 sparse package too.
            var disabledMenu = service.Execute(Command("apply", 3, false, true, ".zip"), Guid.NewGuid());
            Check(disabledMenu.State == ArchiveShellIntegrationStates.Applied &&
                  disabledMenu.Win11PrimaryMenu is { Status: "reverted", Active: false } &&
                  !deployment.IsRegistered && !profileStore.Present,
                "disabling context menu unregisters sparse package and removes profile");

            // Re-apply then Revert via ArchiveInstallCommands (uninstall path)
            Check(service.Execute(Command("apply", 4, true, true, ".zip"), Guid.NewGuid()).Win11PrimaryMenu?.Active == true, "re-applied");
            var exit = ArchiveInstallCommands.Revert(service, Guid.NewGuid());
            Check(exit == 0 && !deployment.IsRegistered && !profileStore.Present && ledger.Facts is null,
                "uninstall Revert cleanly removes both HKCU values and Win11 sparse package");

            // Even when NotApplied (no HKCU ledger), an orphaned Win11 sparse package is removed on Revert.
            deployment.SeedOrphan(pkgDir);
            Check(ArchiveInstallCommands.Revert(service, Guid.NewGuid()) == 0 && !deployment.IsRegistered,
                "orphaned Win11 sparse package is removed even when HKCU ledger was absent");
        }

        // 3. Trusted signed MSIX works without Developer Mode (AllowUnsigned = false).
        {
            var probe = new FakeCapabilityProbe(Win11RegistrationCapability.TrustedSignedMsix, pkgDir, null);
            var deployment = new FakePackageDeployment();
            var profileStore = new MemoryProfileStore();
            var win11 = new Win11SparsePackageService(probe, deployment, profileStore, NullPlatformLog.Instance);
            var service = ArchiveIntegrationService.CreateProduct(NullPlatformLog.Instance, new FakeArchiveIntegrationStore(),
                new MemoryLedger(), () => executable, () => { }, _ => new ApprovalLease(), null, win11);

            var applied = service.Execute(Command("apply", 5, true, false, ".zip"), Guid.NewGuid());
            Check(applied.Win11PrimaryMenu is { Status: "active", Active: true, Mode: "signed_msix", Capability: "trusted_signed_msix" } &&
                  deployment.LastRequest?.AllowUnsigned == false,
                "trusted signed MSIX registers with AllowUnsigned=false");
        }

        // 4. Registration failure falls back cleanly; removal failure during Revert keeps ledger for retry.
        {
            var probe = new FakeCapabilityProbe(Win11RegistrationCapability.DeveloperModeExternalLocation, pkgDir, null);
            var deployment = new FakePackageDeployment { FailRegisterHResult = unchecked((int)0x80073CFB) };
            var profileStore = new MemoryProfileStore();
            var win11 = new Win11SparsePackageService(probe, deployment, profileStore, NullPlatformLog.Instance);
            var ledger = new MemoryLedger();
            var service = ArchiveIntegrationService.CreateProduct(NullPlatformLog.Instance, new FakeArchiveIntegrationStore(),
                ledger, () => executable, () => { }, _ => new ApprovalLease(), null, win11);

            var failedReg = service.Execute(Command("apply", 6, true, true, ".zip"), Guid.NewGuid());
            Check(failedReg.State == ArchiveShellIntegrationStates.Applied &&
                  failedReg.Win11PrimaryMenu is { Status: "fallback_classic", Active: false, NativeErrorCode: unchecked((int)0x80073CFB) } &&
                  !profileStore.Present,
                "registration error cleans profile, keeps classic menu, and reports native error code");

            deployment.FailRegisterHResult = null;
            Check(service.Execute(Command("apply", 7, true, true, ".zip"), Guid.NewGuid()).Win11PrimaryMenu?.Active == true, "registered");
            deployment.FailRemoveHResult = unchecked((int)0x80073CF1);
            Check(ArchiveInstallCommands.Revert(service, Guid.NewGuid()) == 11 && ledger.Facts is not null,
                "failed Win11 package removal during uninstall fails cleanly and retains ledger");
            deployment.FailRemoveHResult = null;
            Check(ArchiveInstallCommands.Revert(service, Guid.NewGuid()) == 0 && ledger.Facts is null && !deployment.IsRegistered,
                "uninstall retry completes sparse package removal");
        }

        // 5. Wire JSON includes win11_primary_menu only when present.
        var wire = ArchiveIntegrationService.Serialize(new ArchiveShellIntegrationResult(1, "applied", 7, 7, 10, 0, 0, 0, null)
        {
            Win11PrimaryMenu = new Win11PrimaryMenuResult("fallback_classic", false, "unsigned_developer_mode_disabled", null, null, "unsigned_and_developer_mode_off", null)
        });
        using (var parsed = JsonDocument.Parse(wire))
        {
            Check(parsed.RootElement.GetProperty("win11_primary_menu").GetProperty("status").GetString() == "fallback_classic" &&
                  !parsed.RootElement.GetProperty("win11_primary_menu").GetProperty("active").GetBoolean(),
                "wire JSON preserves exact win11_primary_menu snake_case fields");
        }
        return Task.CompletedTask;
    }

    private static string FindWorkspaceRoot()
    {
        foreach (var start in new[] { Directory.GetCurrentDirectory(), AppContext.BaseDirectory })
        {
            var dir = new DirectoryInfo(start);
            while (dir is not null)
            {
                if (File.Exists(Path.Combine(dir.FullName, "Cargo.toml"))) return dir.FullName;
                dir = dir.Parent;
            }
        }
        throw new DirectoryNotFoundException("Workspace root not found.");
    }

    private static ArchiveShellIntegrationCommand Command(string action, long revision, bool cascade, bool openWith, params string[] extensions) =>
        new(ArchiveIntegrationService.WireVersion, action, revision, cascade, openWith, extensions)
        {
            MenuCommands = ArchiveIntegrationIntent.DefaultMenuCommands,
        };

    private static unsafe int CallExplorerTitle(IntPtr instance, IntPtr selection, out IntPtr title)
    {
        IntPtr result = IntPtr.Zero;
        var hr = ((delegate* unmanaged[Stdcall]<IntPtr, IntPtr, IntPtr*, int>)Marshal.ReadIntPtr(Marshal.ReadIntPtr(instance), 3 * IntPtr.Size))(instance, selection, &result);
        title = result;
        return hr;
    }
    private static unsafe int CallExplorerIcon(IntPtr instance, IntPtr selection, out IntPtr icon)
    {
        IntPtr result = IntPtr.Zero;
        var hr = ((delegate* unmanaged[Stdcall]<IntPtr, IntPtr, IntPtr*, int>)Marshal.ReadIntPtr(Marshal.ReadIntPtr(instance), 4 * IntPtr.Size))(instance, selection, &result);
        icon = result;
        return hr;
    }
    private static unsafe int CallExplorerCanonicalName(IntPtr instance, out Guid name)
    {
        Guid result = Guid.Empty;
        var hr = ((delegate* unmanaged[Stdcall]<IntPtr, Guid*, int>)Marshal.ReadIntPtr(Marshal.ReadIntPtr(instance), 6 * IntPtr.Size))(instance, &result);
        name = result;
        return hr;
    }
    private static unsafe int CallExplorerState(IntPtr instance, IntPtr selection, out uint state)
    {
        uint result = 0;
        var hr = ((delegate* unmanaged[Stdcall]<IntPtr, IntPtr, int, uint*, int>)Marshal.ReadIntPtr(Marshal.ReadIntPtr(instance), 7 * IntPtr.Size))(instance, selection, 0, &result);
        state = result;
        return hr;
    }
    private static unsafe int CallExplorerInvoke(IntPtr instance, IntPtr selection) =>
        ((delegate* unmanaged[Stdcall]<IntPtr, IntPtr, IntPtr, int>)Marshal.ReadIntPtr(Marshal.ReadIntPtr(instance), 8 * IntPtr.Size))(instance, selection, IntPtr.Zero);
    private static unsafe int CallExplorerFlags(IntPtr instance, out uint flags)
    {
        uint result = 0;
        var hr = ((delegate* unmanaged[Stdcall]<IntPtr, uint*, int>)Marshal.ReadIntPtr(Marshal.ReadIntPtr(instance), 9 * IntPtr.Size))(instance, &result);
        flags = result;
        return hr;
    }
    private static unsafe int CallEnumSubCommands(IntPtr instance, out IntPtr enumerator)
    {
        IntPtr result = IntPtr.Zero;
        var hr = ((delegate* unmanaged[Stdcall]<IntPtr, IntPtr*, int>)Marshal.ReadIntPtr(Marshal.ReadIntPtr(instance), 10 * IntPtr.Size))(instance, &result);
        enumerator = result;
        return hr;
    }
    private static unsafe int CallEnumNext(IntPtr instance, uint celt, out IntPtr child, out uint fetched)
    {
        IntPtr item = IntPtr.Zero;
        uint count = 0;
        var hr = ((delegate* unmanaged[Stdcall]<IntPtr, uint, IntPtr*, uint*, int>)Marshal.ReadIntPtr(Marshal.ReadIntPtr(instance), 3 * IntPtr.Size))(instance, celt, &item, &count);
        child = item;
        fetched = count;
        return hr;
    }
    private static unsafe int CallEnumSkip(IntPtr instance, uint celt) =>
        ((delegate* unmanaged[Stdcall]<IntPtr, uint, int>)Marshal.ReadIntPtr(Marshal.ReadIntPtr(instance), 4 * IntPtr.Size))(instance, celt);
    private static unsafe int CallEnumReset(IntPtr instance) =>
        ((delegate* unmanaged[Stdcall]<IntPtr, int>)Marshal.ReadIntPtr(Marshal.ReadIntPtr(instance), 5 * IntPtr.Size))(instance);

    private static Task OnSta(Action body)
    {
        Exception? failure = null;
        var thread = new Thread(() => { try { body(); } catch (Exception error) { failure = error; } }) { IsBackground = true };
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        if (!thread.Join(TimeSpan.FromSeconds(30))) throw new TimeoutException("STA fixture did not finish.");
        if (failure is not null) throw new InvalidOperationException(failure.Message, failure);
        return Task.CompletedTask;
    }

    private static void Check(bool value, string detail)
    {
        if (!value) throw new InvalidOperationException(detail);
    }

    private sealed class FakeCapabilityProbe(Win11RegistrationCapability capability, string pkgDir, string? failure) : IWin11CapabilityProbe
    {
        public Win11CapabilitySnapshot Probe(string packageDirectory) => new(
            capability,
            capability == Win11RegistrationCapability.UnsupportedOs ? 19045 : 22631,
            capability is not Win11RegistrationCapability.InvalidSparseManifest and not Win11RegistrationCapability.MissingSparseAssets,
            capability != Win11RegistrationCapability.MissingSparseAssets,
            capability == Win11RegistrationCapability.TrustedSignedMsix,
            capability == Win11RegistrationCapability.DeveloperModeExternalLocation,
            Path.Combine(pkgDir, "win11-shell", "AppxManifest.xml"),
            Path.Combine(pkgDir, "win11-shell", "NxTools.ShellSparse.msix"),
            failure);
    }

    private sealed class FakePackageDeployment : IWin11PackageDeployment
    {
        internal int RegisterCalls { get; private set; }
        internal Win11RegistrationRequest? LastRequest { get; private set; }
        internal bool IsRegistered { get; private set; }
        internal string? RegisteredExternalLocation { get; set; }
        internal int? FailRegisterHResult { get; set; }
        internal int? FailRemoveHResult { get; set; }
        private const string FullName = "NxTools.Next.ShellContextMenu_0.7.8.0_x64__8zn9ybdgdzx28";

        internal void SeedOrphan(string externalLocation)
        {
            IsRegistered = true;
            RegisteredExternalLocation = externalLocation;
        }

        public Win11PackageLookupResult FindCurrentUserPackage(string packageFamilyName) =>
            IsRegistered
                ? new Win11PackageLookupResult(true, FullName, RegisteredExternalLocation, null)
                : new Win11PackageLookupResult(false, null, null, null);

        public Win11PackageDeploymentResult RegisterSparsePackage(Win11RegistrationRequest request, CancellationToken cancellation)
        {
            RegisterCalls++;
            LastRequest = request;
            if (FailRegisterHResult is { } hr)
                return new Win11PackageDeploymentResult(false, hr, "win11_register_failed");
            IsRegistered = true;
            RegisteredExternalLocation = request.ExternalLocationDirectory;
            return new Win11PackageDeploymentResult(true, 0, null);
        }

        public Win11PackageDeploymentResult RemovePackage(string packageFullName, CancellationToken cancellation)
        {
            if (FailRemoveHResult is { } hr)
                return new Win11PackageDeploymentResult(false, hr, "win11_remove_failed");
            IsRegistered = false;
            RegisteredExternalLocation = null;
            return new Win11PackageDeploymentResult(true, 0, null);
        }
    }

    private sealed class MemoryProfileStore : IWin11MenuProfileStore
    {
        internal bool Present { get; private set; }
        public void Save(bool enabled, IReadOnlyList<string> extensions, IReadOnlyList<string> menuCommands) => Present = true;
        public void Delete() => Present = false;
    }

    private sealed class ApprovalLease : IDisposable { public void Dispose() { } }

    private sealed class MemoryLedger : IArchiveIntegrationLedger
    {
        internal ArchiveIntegrationAppliedFacts? Facts { get; private set; }
        public ArchiveIntegrationAppliedFacts? Load() => Facts;
        public void Save(ArchiveIntegrationAppliedFacts facts) => Facts = facts;
        public void Delete() => Facts = null;
    }

    private sealed class RecordingLog : IPlatformLog, IHelperLog
    {
        internal readonly List<(string Event, Guid? Correlation, IReadOnlyDictionary<string, object?> Fields)> Entries = [];
        public void Write(string level, string eventName, Guid? correlationId = null, IReadOnlyDictionary<string, object?>? fields = null) =>
            Entries.Add((eventName, correlationId, fields ?? new Dictionary<string, object?>()));
        public void Write(string eventName, Guid correlationId, IReadOnlyDictionary<string, object?> fields) =>
            Entries.Add((eventName, correlationId, fields));
    }

    [ComVisible(true), ClassInterface(ClassInterfaceType.None)]
    private sealed class FakeItem(string? path) : IShellItem
    {
        public int BindToHandler(IntPtr bindContext, ref Guid handler, ref Guid iid, out IntPtr result) { result = IntPtr.Zero; return ArchiveSelectionCommand.EFail; }
        public int GetParent(out IShellItem parent) { parent = null!; return ArchiveSelectionCommand.EFail; }
        public int GetDisplayName(uint sigdnName, out IntPtr name)
        {
            name = IntPtr.Zero;
            if (sigdnName != ShellSelectionReader.SigdnFileSysPath || path is null) return ArchiveSelectionCommand.EFail;
            name = Marshal.StringToCoTaskMemUni(path);
            return 0;
        }
        public int GetAttributes(uint mask, out uint attributes) { attributes = 0; return 0; }
        public int Compare(IShellItem other, uint hint, out int order) { order = 0; return 0; }
    }

    [ComVisible(true), ClassInterface(ClassInterfaceType.None)]
    private sealed class FakeArray(FakeItem[] items) : IShellItemArray
    {
        public int BindToHandler(IntPtr bindContext, ref Guid handler, ref Guid iid, out IntPtr result) { result = IntPtr.Zero; return ArchiveSelectionCommand.EFail; }
        public int GetPropertyStore(int flags, ref Guid iid, out IntPtr result) { result = IntPtr.Zero; return ArchiveSelectionCommand.EFail; }
        public int GetPropertyDescriptionList(IntPtr keyType, ref Guid iid, out IntPtr result) { result = IntPtr.Zero; return ArchiveSelectionCommand.EFail; }
        public int GetAttributes(int attributeFlags, uint mask, out uint attributes) { attributes = 0; return 0; }
        public int GetCount(out uint count) { count = (uint)items.Length; return 0; }
        public int GetItemAt(uint index, out IShellItem item) { item = items[index]; return 0; }
        public int EnumItems(out IntPtr enumerator) { enumerator = IntPtr.Zero; return ArchiveSelectionCommand.EFail; }
    }

    private sealed class RecordingForwarder : ISelectionForwarder
    {
        internal List<(ShellVerb Verb, IReadOnlyList<string> Paths)> Calls { get; } = [];
        public ForwardResult Forward(Guid correlationId, ShellVerb verb, IReadOnlyList<string> paths, CancellationToken cancellation)
        {
            Calls.Add((verb, paths.ToArray()));
            return new(ForwardStatus.Delivered, 0);
        }
    }
}
