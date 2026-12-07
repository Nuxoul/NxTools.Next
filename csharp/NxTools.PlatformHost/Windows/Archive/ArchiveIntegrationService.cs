using System.Diagnostics;
using System.Text.Json;
using NxTools.PlatformHost.Diagnostics;

namespace NxTools.PlatformHost.Windows.Archive;

/// <summary>
/// Wire request for the explicit P206 owner. Rust owns the saved desired intent/revision;
/// this command never carries an executable path or registry location.
/// </summary>
[System.Text.Json.Serialization.JsonUnmappedMemberHandling(System.Text.Json.Serialization.JsonUnmappedMemberHandling.Disallow)]
internal sealed record ArchiveShellIntegrationCommand(
    int Version,
    string Action,
    long DesiredRevision,
    bool ClassicCascade,
    bool OpenWith,
    string[]? Extensions)
{
    public string DoubleClickAction { get; init; } = "open";
    public bool SetDefault { get; init; }
    public string MenuLayout { get; init; } = "cascade";
    public string[] MenuCommands { get; init; } = ArchiveIntegrationIntent.RecommendedMenuCommands;

    internal ArchiveIntegrationIntent ToIntent() => new(ClassicCascade, OpenWith, Extensions)
    {
        DoubleClickAction = DoubleClickAction,
        SetDefault = SetDefault,
        MenuLayout = MenuLayout,
        MenuCommands = MenuCommands,
    };
}

/// <summary>Observed outcome. A saved setting is never reported as an applied state.</summary>
internal sealed record ArchiveShellIntegrationResult(
    int Version,
    string State,
    long? DesiredRevision,
    long? AppliedRevision,
    int AppliedValues,
    int Removed,
    int Restored,
    int Preserved,
    string? Failure)
{
    [System.Text.Json.Serialization.JsonPropertyName("win11_primary_menu")]
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public Win11PrimaryMenuResult? Win11PrimaryMenu { get; init; }
}

/// <summary>Persisted observed facts. Owned by the native side because only it observed them.</summary>
internal interface IArchiveIntegrationLedger
{
    ArchiveIntegrationAppliedFacts? Load();
    void Save(ArchiveIntegrationAppliedFacts facts);
    void Delete();
}

internal static class ArchiveShellIntegrationStates
{
    internal const string NotApplied = "not_applied";
    internal const string Applied = "applied";
    internal const string Reverted = "reverted";
    internal const string RevertRequired = "revert_required";
    internal const string Disabled = "disabled";
    internal const string Failed = "failed";
}

/// <summary>
/// Formal P206 owner: explicit Apply/Revert/Status over the existing pure plan and its
/// compensation transaction. Apply replaces an earlier applied revision through the same
/// compare-before-restore uninstall before writing the new plan.
/// </summary>
internal sealed class ArchiveIntegrationService
{
    internal const int WireVersion = 1;

    /// <summary>
    /// Product functionality is authorized for explicit user Apply/Revert requests. This is not
    /// permission for development tools/tests to mutate the workstation's Windows settings.
    /// </summary>
    internal const bool ProductApplyAuthorized = true;

    private static readonly object ServiceGate = new();
    private readonly IArchiveIntegrationStore _store;
    private readonly IArchiveIntegrationLedger _ledger;
    private readonly IPlatformLog _log;
    private readonly Func<string?> _executablePath;
    private readonly Action _notifyAssociationsChanged;
    private readonly bool _applyEnabled;
    private readonly Func<string, IDisposable>? _approveSelectionHelper;
    private readonly IArchiveDefaultClaim? _defaultClaim;
    private readonly IWin11SparsePackageService? _win11PackageService;

    internal ArchiveIntegrationService(
        IArchiveIntegrationStore store,
        IArchiveIntegrationLedger ledger,
        IPlatformLog log,
        Func<string?> executablePath,
        Action notifyAssociationsChanged,
        bool applyEnabled,
        Func<string, IDisposable>? approveSelectionHelper = null,
        IArchiveDefaultClaim? defaultClaim = null,
        IWin11SparsePackageService? win11PackageService = null)
    {
        _store = store;
        _ledger = ledger;
        _log = log;
        _executablePath = executablePath;
        _notifyAssociationsChanged = notifyAssociationsChanged;
        _applyEnabled = applyEnabled;
        _approveSelectionHelper = approveSelectionHelper;
        _defaultClaim = defaultClaim;
        _win11PackageService = win11PackageService;
    }

    internal static ArchiveIntegrationService CreateProduct(IPlatformLog log) =>
        CreateProduct(log, new WindowsArchiveIntegrationStore(), FileArchiveIntegrationLedger.CreateDefault(),
            WindowsPlatformAdapter.ResolveApprovedDesktopExecutablePath,
            WindowsArchiveIntegrationStore.NotifyAssociationsChanged,
            // Original stable-handle release owner authenticates every helper member. No new trust source.
            executable => IndexerServiceInstaller.OpenArchiveRelease(Path.GetDirectoryName(executable)!),
            new WindowsArchiveDefaultClaim(),
            Win11SparsePackageService.CreateProduct(log));

    // Same product policy/composition with injectable effects; fixtures never instantiate native stores.
    internal static ArchiveIntegrationService CreateProduct(
        IPlatformLog log, IArchiveIntegrationStore store, IArchiveIntegrationLedger ledger,
        Func<string?> executablePath, Action notifyAssociationsChanged,
        Func<string, IDisposable> approveSelectionHelper, IArchiveDefaultClaim? defaultClaim = null,
        IWin11SparsePackageService? win11PackageService = null) =>
        new(store, ledger, log, executablePath, notifyAssociationsChanged,
            ProductApplyAuthorized, approveSelectionHelper, defaultClaim, win11PackageService);

    internal bool ApplyEnabled => _applyEnabled;

    // Reuse the original bounded STA owner; its slot survives timeout until actual native cleanup.
    internal ArchiveShellIntegrationResult ExecuteBounded(ArchiveShellIntegrationCommand command,
        Guid correlationId, CancellationToken cancellation = default, TimeSpan? timeout = null)
    {
        var started = Stopwatch.GetTimestamp();
        if (BoundedStaOperationRunner.TryRun("NxTools.ArchiveShellIntegration", timeout ?? TimeSpan.FromSeconds(15),
            token => Execute(command, correlationId, token), out ArchiveShellIntegrationResult? result, out _, cancellation)
            && result is not null)
            return result;
        var unconfirmed = Failed(command.DesiredRevision, cancellation.IsCancellationRequested ? "cancelled" : "native_operation_unconfirmed");
        Write("warn", "archive.shell_integration.unconfirmed", correlationId, new Dictionary<string, object?>
        {
            ["action"] = command.Action, ["state"] = unconfirmed.State, ["failure"] = unconfirmed.Failure,
            ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds, ["native_error_code"] = null,
        });
        return unconfirmed; // Never assert that cancellation/timeout left Windows unchanged or applied.
    }

    internal ArchiveShellIntegrationResult Execute(ArchiveShellIntegrationCommand command, Guid correlationId,
        CancellationToken cancellation = default)
    {
        ArgumentNullException.ThrowIfNull(command);
        var started = Stopwatch.GetTimestamp();
        var action = command.Action;
        Write("info", "archive.shell_integration.accepted", correlationId, new Dictionary<string, object?>
        {
            ["action"] = action,
            ["desired_revision"] = command.DesiredRevision,
        });
        ArchiveShellIntegrationResult result;
        Exception? failure = null;
        try
        {
            cancellation.ThrowIfCancellationRequested();
            if (command.Version != WireVersion)
                result = Failed(command.DesiredRevision, "unsupported_version");
            else if (!ValidIntent(command))
                result = Failed(command.DesiredRevision, "invalid_intent");
            else
            {
                lock (ServiceGate)
                {
                    cancellation.ThrowIfCancellationRequested();
                    Write("info", "archive.shell_integration.started", correlationId, new Dictionary<string, object?> { ["action"] = action });
                    result = action switch
                    {
                        "status" => Status(command.DesiredRevision),
                        "apply" => Apply(command, correlationId, cancellation),
                        "revert" => Revert(command.DesiredRevision, correlationId, cancellation),
                        _ => Failed(command.DesiredRevision, "invalid_action"),
                    };
                }
            }
        }
        catch (OperationCanceledException error) when (cancellation.IsCancellationRequested)
        {
            failure = error;
            result = Failed(command.DesiredRevision, "cancelled");
        }
        catch (Exception error)
        {
            failure = error;
            result = Failed(command.DesiredRevision, "unexpected_failure");
        }
        var fields = new Dictionary<string, object?>
        {
            ["action"] = action,
            ["state"] = result.State,
            ["failure"] = result.Failure,
            ["desired_revision"] = result.DesiredRevision,
            ["applied_revision"] = result.AppliedRevision,
            ["value_count"] = result.AppliedValues,
            ["removed"] = result.Removed,
            ["restored"] = result.Restored,
            ["preserved"] = result.Preserved,
            ["elapsed_ms"] = Stopwatch.GetElapsedTime(started).TotalMilliseconds,
        };
        if (failure is not null)
        {
            fields["exception_type"] = failure.GetType().Name;
            fields["native_error_code"] = failure.HResult;
        }
        Write(result.State == ArchiveShellIntegrationStates.Failed ? "warn" : "info",
            "archive.shell_integration.terminal", correlationId, fields);
        return result;
    }

    private ArchiveShellIntegrationResult Status(long desiredRevision)
    {
        ArchiveIntegrationAppliedFacts? facts;
        try { facts = _ledger.Load(); }
        catch (Exception) { return Failed(desiredRevision, "ledger_unreadable"); }
        var win11 = _win11PackageService?.GetStatus(_executablePath());
        if (facts is { PendingChoiceRestorations.Count: > 0 })
            return new(WireVersion, ArchiveShellIntegrationStates.RevertRequired, desiredRevision,
                facts.DesiredRevision, facts.Values.Count, 0, 0, 0, "revert_incomplete") { Win11PrimaryMenu = win11 };
        return facts is null
            ? new(WireVersion, ArchiveShellIntegrationStates.NotApplied, desiredRevision, null, 0, 0, 0, 0, null) { Win11PrimaryMenu = win11 }
            : new(WireVersion, ArchiveShellIntegrationStates.Applied, desiredRevision, facts.DesiredRevision,
                facts.Values.Count, 0, 0, 0, null) { Win11PrimaryMenu = win11 };
    }

    private static bool ValidIntent(ArchiveShellIntegrationCommand command)
    {
        try
        {
            if (command.DesiredRevision < 0) return false;
            ArchiveIntegrationPlan.NormalizeIntent(command.ToIntent());
            return true;
        }
        catch (ArgumentException) { return false; }
    }

    private ArchiveShellIntegrationResult Apply(ArchiveShellIntegrationCommand command, Guid correlationId,
        CancellationToken cancellation)
    {
        if (!_applyEnabled)
            return new(WireVersion, ArchiveShellIntegrationStates.Disabled, command.DesiredRevision, null,
                0, 0, 0, 0, "apply_not_authorized");

        ArchiveIntegrationAppliedFacts? existing;
        try { existing = _ledger.Load(); }
        catch (Exception) { return Failed(command.DesiredRevision, "ledger_unreadable"); }

        var executable = _executablePath();
        if (string.IsNullOrWhiteSpace(executable))
            return Failed(command.DesiredRevision, "desktop_identity_unavailable");

        IDisposable? helperApproval;
        try
        {
            helperApproval = command.ClassicCascade && command.MenuCommands.Length > 0 && _approveSelectionHelper is not null
                ? _approveSelectionHelper(executable) : null;
        }
        catch (Exception) { return Failed(command.DesiredRevision, "selection_helper_identity_unavailable"); }
        using var retainedHelperApproval = helperApproval;
        if (command.ClassicCascade && command.MenuCommands.Length > 0 && helperApproval is null &&
            (_approveSelectionHelper is not null || command.MenuCommands.Any(ArchiveSelectionHandlerPlan.IsCreation)))
            return Failed(command.DesiredRevision, "selection_helper_identity_unavailable");
        ArchiveIntegrationPlan plan;
        try
        {
            cancellation.ThrowIfCancellationRequested();
            plan = ArchiveIntegrationPlan.Create(
                executable,
                command.DesiredRevision,
                command.ToIntent(),
                helperApproval is null ? null : Path.Combine(Path.GetDirectoryName(executable)!, ArchiveSelectionHandlerPlan.HelperExecutableName));
        }
        catch (ArgumentException) { return Failed(command.DesiredRevision, "invalid_intent"); }
        if (plan.Changes.Count == 0 && existing is null)
        {
            var win11Absent = _win11PackageService?.Remove(executable, correlationId, cancellation);
            return new(WireVersion, ArchiveShellIntegrationStates.NotApplied, command.DesiredRevision, null,
                0, 0, 0, 0, null) { Win11PrimaryMenu = win11Absent };
        }

        // Every gate passed: the earlier revision is replaced through the exact Revert transaction,
        // so foreign or user-modified values survive and only this application's values change.
        var replaced = new ArchiveIntegrationUninstallResult(0, 0, 0);
        if (existing is not null)
        {
            cancellation.ThrowIfCancellationRequested();
            if (!RestoreChoices(existing, correlationId))
                return new(WireVersion, ArchiveShellIntegrationStates.Failed, command.DesiredRevision,
                    existing.DesiredRevision, existing.Values.Count, 0, 0, 0, "replace_revert_incomplete");
            try { replaced = ArchiveIntegrationTransaction.Uninstall(_store, existing); }
            catch (Exception)
            {
                NotifyChanged();
                return new(WireVersion, ArchiveShellIntegrationStates.Failed, command.DesiredRevision,
                    existing.DesiredRevision, existing.Values.Count, 0, 0, 0, "replace_revert_incomplete");
            }

            try { _ledger.Delete(); }
            catch (Exception)
            {
                NotifyChanged();
                return new(WireVersion, ArchiveShellIntegrationStates.Failed, command.DesiredRevision,
                    existing.DesiredRevision, existing.Values.Count, replaced.RemovedInstalledValues,
                    replaced.RestoredPriorValues, replaced.PreservedModifiedValues, "ledger_retire_failed");
            }
            Write("info", "archive.shell_integration.replaced", correlationId, new Dictionary<string, object?>
            {
                ["previous_revision"] = existing.DesiredRevision,
                ["removed"] = replaced.RemovedInstalledValues,
                ["restored"] = replaced.RestoredPriorValues,
                ["preserved"] = replaced.PreservedModifiedValues,
            });
            if (plan.Changes.Count == 0)
            {
                var win11Cleared = _win11PackageService?.Remove(executable, correlationId, cancellation);
                NotifyChanged();
                return new(WireVersion, ArchiveShellIntegrationStates.NotApplied, command.DesiredRevision, null, 0,
                    replaced.RemovedInstalledValues, replaced.RestoredPriorValues, replaced.PreservedModifiedValues, null)
                { Win11PrimaryMenu = win11Cleared };
            }
        }
        ArchiveShellIntegrationResult Fail(string failure)
        {
            if (existing is not null) NotifyChanged();
            return Failed(command.DesiredRevision, failure);
        }

        // Do not overwrite a user choice whose prior value could not be observed.
        Dictionary<string, string?>? priors = null;
        var unobservedChoices = 0;
        if (command.SetDefault && _defaultClaim is not null)
        {
            priors = new(StringComparer.OrdinalIgnoreCase);
            foreach (var extension in plan.Extensions)
            {
                try
                {
                    var current = _defaultClaim.Current(extension);
                    priors[extension] = SameChoice(current, ArchiveIntegrationPlan.ProgId) ? null : current;
                }
                catch (Exception) { unobservedChoices++; }
            }
        }

        ArchiveIntegrationAppliedFacts facts;
        try { facts = ArchiveIntegrationTransaction.Apply(_store, plan, cancellation); }
        catch (AggregateException) { return Fail("compensation_incomplete"); }
        catch (Exception) { return Fail("write_failed_compensated"); }

        if (priors is not null)
            facts = facts with { PriorUserChoices = priors };

        // Observed facts become durable before success is reported. If the ledger cannot be
        // persisted, Revert could not prove ownership later, so the applied values are compensated.
        try
        {
            cancellation.ThrowIfCancellationRequested();
            _ledger.Save(facts);
        }
        catch (Exception)
        {
            // Same convention as ArchiveIntegrationTransaction: attempt EVERY value in reverse;
            // one failed Restore never stops independent later restorations.
            var compensationFailures = 0;
            for (var index = facts.Values.Count - 1; index >= 0; index--)
            {
                try { _store.Restore(facts.Values[index].Target, facts.Values[index].Prior); }
                catch (Exception) { compensationFailures++; }
            }
            return Fail(compensationFailures > 0 ? "ledger_failed_compensation_incomplete" : "ledger_failed_compensated");
        }

        // Explorer resolves icons and double-click through the per-user choice, which outranks the
        // class default. Write a valid choice for the owned ProgID, refresh, then read it back.
        string? defaultFailure = null;
        if (command.SetDefault && _defaultClaim is not null)
        {
            var unresolved = unobservedChoices;
            foreach (var extension in priors!.Keys)
            {
                try { _defaultClaim.Set(extension, ArchiveIntegrationPlan.ProgId); }
                catch (Exception) { unresolved++; }
            }
            NotifyChanged();
            var resolved = plan.Extensions.Count(extension => Resolves(extension));
            unresolved = Math.Max(unresolved, plan.Extensions.Count - resolved);
            if (unresolved > 0) defaultFailure = "user_choice_locked";
            Write(unresolved > 0 ? "warn" : "info", "archive.shell_integration.default_claimed", correlationId, new Dictionary<string, object?>
            {
                ["extension_count"] = plan.Extensions.Count,
                ["resolved"] = resolved,
                ["unresolved"] = unresolved,
            });
            var win11AfterDefault = ApplyOrRemoveWin11PrimaryMenu(command, executable, plan.SavedIntent, correlationId, cancellation);
            return new(WireVersion, ArchiveShellIntegrationStates.Applied, command.DesiredRevision,
                facts.DesiredRevision, facts.Values.Count, replaced.RemovedInstalledValues,
                replaced.RestoredPriorValues, replaced.PreservedModifiedValues, defaultFailure)
            { Win11PrimaryMenu = win11AfterDefault };
        }
        var win11 = ApplyOrRemoveWin11PrimaryMenu(command, executable, plan.SavedIntent, correlationId, cancellation);
        NotifyChanged();
        return new(WireVersion, ArchiveShellIntegrationStates.Applied, command.DesiredRevision,
            facts.DesiredRevision, facts.Values.Count, replaced.RemovedInstalledValues,
            replaced.RestoredPriorValues, replaced.PreservedModifiedValues, defaultFailure)
        { Win11PrimaryMenu = win11 };
    }

    private Win11PrimaryMenuResult? ApplyOrRemoveWin11PrimaryMenu(
        ArchiveShellIntegrationCommand command,
        string executable,
        ArchiveIntegrationIntent intent,
        Guid correlationId,
        CancellationToken cancellation)
    {
        if (_win11PackageService is null) return null;
        return command.ClassicCascade && command.MenuCommands.Length > 0
            ? _win11PackageService.Apply(executable, intent, correlationId, cancellation)
            : _win11PackageService.Remove(executable, correlationId, cancellation);
    }

    private bool Resolves(string extension)
    {
        try { return _defaultClaim!.Resolves(extension, ArchiveIntegrationPlan.ProgId); }
        catch (Exception) { return false; }
    }

    /// <summary>Restores still-owned choices before removing their Classes evidence.</summary>
    private bool RestoreChoices(ArchiveIntegrationAppliedFacts facts, Guid correlationId)
    {
        if (facts.PriorUserChoices is not { Count: > 0 } prior) return true;
        if (_defaultClaim is null) return false;

        var durablePending = new HashSet<string>(facts.PendingChoiceRestorations ?? [], StringComparer.OrdinalIgnoreCase);
        var pending = new HashSet<string>(durablePending, StringComparer.OrdinalIgnoreCase);
        var attempts = new List<string>();
        int restored = 0, preserved = 0, failed = 0;
        int? nativeCode = null;
        void RecordFailure(Exception error)
        {
            failed++;
            nativeCode ??= error is System.ComponentModel.Win32Exception native ? native.NativeErrorCode : error.HResult;
        }
        foreach (var (extension, original) in prior)
        {
            try
            {
                var current = _defaultClaim.Current(extension);
                if (SameChoice(current, ArchiveIntegrationPlan.ProgId) ||
                    (pending.Contains(extension) && (current is null || SameChoice(current, original)) &&
                        !ChoiceRestored(extension, current, original)))
                {
                    attempts.Add(extension);
                    pending.Add(extension);
                }
                else
                {
                    pending.Remove(extension);
                    preserved++;
                }
            }
            catch (Exception error) { RecordFailure(error); }
        }

        // A restore may remove the old choice before throwing. Record the attempt before
        // mutation so retry can recover it without overwriting a different later user choice.
        bool SavePending()
        {
            if (durablePending.SetEquals(pending)) return true;
            try { _ledger.Save(facts with { PendingChoiceRestorations = pending.ToArray() }); }
            catch (Exception error) { RecordFailure(error); return false; }
            durablePending.Clear();
            durablePending.UnionWith(pending);
            return true;
        }
        if (SavePending() && attempts.Count > 0)
        {
            var written = new List<string>();
            foreach (var extension in attempts)
            {
                try { _defaultClaim.Set(extension, prior[extension]); written.Add(extension); }
                catch (Exception error) { RecordFailure(error); }
            }
            NotifyChanged();
            foreach (var extension in written)
            {
                try
                {
                    if (ChoiceRestored(extension, _defaultClaim.Current(extension), prior[extension]))
                    {
                        pending.Remove(extension);
                        restored++;
                    }
                    else failed++;
                }
                catch (Exception error) { RecordFailure(error); }
            }
            SavePending();
        }
        Write(failed > 0 ? "warn" : "info", "archive.shell_integration.default_restored", correlationId, new Dictionary<string, object?>
        {
            ["restored"] = restored, ["preserved"] = preserved, ["failed"] = failed, ["native_error_code"] = nativeCode,
        });
        return failed == 0;
    }

    private static bool SameChoice(string? left, string? right) =>
        string.Equals(left, right, StringComparison.OrdinalIgnoreCase);

    private bool ChoiceRestored(string extension, string? current, string? original) =>
        SameChoice(current, original) && (original is null || _defaultClaim!.Resolves(extension, original));

    private ArchiveShellIntegrationResult Revert(long desiredRevision, Guid correlationId, CancellationToken cancellation)
    {
        ArchiveIntegrationAppliedFacts? facts;
        try { facts = _ledger.Load(); }
        catch (Exception) { return Failed(desiredRevision, "ledger_unreadable"); }
        if (facts is null)
        {
            if (!_applyEnabled)
                return new(WireVersion, ArchiveShellIntegrationStates.NotApplied, desiredRevision, null, 0, 0, 0, 0, null);
            var win11WhenNotApplied = _win11PackageService?.Remove(_executablePath(), correlationId, cancellation);
            if (win11WhenNotApplied is { Status: "failed" })
                return Failed(desiredRevision, win11WhenNotApplied.Failure ?? "win11_remove_failed")
                    with { Win11PrimaryMenu = win11WhenNotApplied };
            return new(WireVersion, ArchiveShellIntegrationStates.NotApplied, desiredRevision, null, 0, 0, 0, 0, null)
            { Win11PrimaryMenu = win11WhenNotApplied };
        }
        if (!_applyEnabled)
            return new(WireVersion, ArchiveShellIntegrationStates.Disabled, desiredRevision, facts.DesiredRevision,
                facts.Values.Count, 0, 0, 0, "apply_not_authorized");

        cancellation.ThrowIfCancellationRequested();
        if (!RestoreChoices(facts, correlationId))
            return new(WireVersion, ArchiveShellIntegrationStates.Failed, desiredRevision, facts.DesiredRevision,
                facts.Values.Count, 0, 0, 0, "revert_incomplete");
        ArchiveIntegrationUninstallResult outcome;
        try { outcome = ArchiveIntegrationTransaction.Uninstall(_store, facts); }
        catch (Exception)
        {
            // Keep the ledger: already-restored values no longer match and are skipped on retry.
            NotifyChanged();
            return new(WireVersion, ArchiveShellIntegrationStates.Failed, desiredRevision, facts.DesiredRevision,
                facts.Values.Count, 0, 0, 0, "revert_incomplete");
        }

        var win11 = _win11PackageService?.Remove(_executablePath(), correlationId, cancellation);
        if (win11 is { Status: "failed" })
        {
            NotifyChanged();
            return new(WireVersion, ArchiveShellIntegrationStates.Failed, desiredRevision, facts.DesiredRevision,
                facts.Values.Count, outcome.RemovedInstalledValues, outcome.RestoredPriorValues,
                outcome.PreservedModifiedValues, win11.Failure ?? "win11_remove_failed")
            { Win11PrimaryMenu = win11 };
        }

        try { _ledger.Delete(); }
        catch (Exception)
        {
            NotifyChanged();
            return new(WireVersion, ArchiveShellIntegrationStates.Failed, desiredRevision, facts.DesiredRevision,
                facts.Values.Count, outcome.RemovedInstalledValues, outcome.RestoredPriorValues,
                outcome.PreservedModifiedValues, "ledger_retire_failed")
            { Win11PrimaryMenu = win11 };
        }
        NotifyChanged();
        return new(WireVersion, ArchiveShellIntegrationStates.Reverted, desiredRevision, null, 0,
            outcome.RemovedInstalledValues, outcome.RestoredPriorValues, outcome.PreservedModifiedValues, null)
        { Win11PrimaryMenu = win11 };
    }

    private void NotifyChanged()
    {
        try { _notifyAssociationsChanged(); }
        catch (Exception) { /* A refresh hint cannot change the observed registry result. */ }
    }

    private static ArchiveShellIntegrationResult Failed(long desiredRevision, string failure) =>
        new(WireVersion, ArchiveShellIntegrationStates.Failed, desiredRevision, null, 0, 0, 0, 0, failure);

    private void Write(string level, string eventName, Guid correlationId, IReadOnlyDictionary<string, object?> fields)
    {
        try { _log.Write(level, eventName, correlationId, fields); }
        catch (Exception) { /* Diagnostics never change the operation result. */ }
    }

    internal static string Serialize(ArchiveShellIntegrationResult result) =>
        JsonSerializer.Serialize(result, NxTools.PlatformHost.Protocol.JsonDefaults.Options);
}

/// <summary>Atomic JSON ledger of observed applied facts beside other per-user NxTools data.</summary>
internal sealed class FileArchiveIntegrationLedger(string path) : IArchiveIntegrationLedger
{
    private const int Version = 1;
    private const int MaxBytes = 1024 * 1024;

    internal static FileArchiveIntegrationLedger CreateDefault() => new(Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "NxTools", "NxTools.Next", "data", "archive-shell-integration-applied.json"));

    internal string FilePath => path;

    public ArchiveIntegrationAppliedFacts? Load()
    {
        FileStream stream;
        try { stream = File.OpenRead(path); }
        catch (FileNotFoundException) { return null; }
        catch (DirectoryNotFoundException) { return null; }
        using var retained = stream;
        if (stream.Length > MaxBytes) throw new InvalidDataException("Archive integration ledger exceeds its bound.");
        var document = JsonSerializer.Deserialize<LedgerDocument>(stream, Protocol.JsonDefaults.Options)
            ?? throw new InvalidDataException("Archive integration ledger was empty.");
        if (document.Version != Version || document.Values is null)
            throw new InvalidDataException("Unsupported archive integration ledger.");
        return new ArchiveIntegrationAppliedFacts(
            document.DesiredRevision,
            document.Values.Select(value => new ArchiveAppliedValueFact(
                new ArchiveRegistryValueTarget(value.KeyPath, value.ValueName, value.CleanupRootPath),
                FromWire(value.Applied),
                new ArchiveRegistryValueSnapshot(
                    value.PriorExists,
                    value.Prior is null ? null : FromWire(value.Prior),
                    value.MissingOwnedKeyPaths ?? []))).ToArray(),
            document.PriorUserChoices is null ? null
                : new Dictionary<string, string?>(document.PriorUserChoices, StringComparer.OrdinalIgnoreCase),
            document.PendingChoiceRestorations);
    }

    public void Save(ArchiveIntegrationAppliedFacts facts)
    {
        var document = new LedgerDocument(Version, facts.DesiredRevision, facts.Values.Select(fact => new LedgerFact(
            fact.Target.KeyPath,
            fact.Target.ValueName,
            fact.Target.CleanupRootPath,
            ToWire(fact.AppliedValue),
            fact.Prior.Exists,
            fact.Prior.Value is null ? null : ToWire(fact.Prior.Value),
            fact.Prior.MissingOwnedKeyPaths.ToArray())).ToArray(),
            facts.PriorUserChoices?.ToDictionary(pair => pair.Key, pair => pair.Value),
            facts.PendingChoiceRestorations?.ToArray());
        var bytes = JsonSerializer.SerializeToUtf8Bytes(document, Protocol.JsonDefaults.Options);
        if (bytes.Length > MaxBytes) throw new InvalidDataException("Archive integration ledger exceeds its bound.");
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
        File.Delete(path);
    }

    private static LedgerValue ToWire(ArchiveRegistryValue value) => value.Data switch
    {
        string text => new(value.Kind.ToString(), text, null, null, null),
        int number => new(value.Kind.ToString(), null, number, null, null),
        long number => new(value.Kind.ToString(), null, number, null, null),
        string[] strings => new(value.Kind.ToString(), null, null, strings, null),
        byte[] bytes => new(value.Kind.ToString(), null, null, null, Convert.ToBase64String(bytes)),
        _ => throw new InvalidDataException("Unsupported archive integration value data."),
    };

    private static ArchiveRegistryValue FromWire(LedgerValue value)
    {
        if (!Enum.TryParse<ArchiveRegistryValueKind>(value.Kind, false, out var kind))
            throw new InvalidDataException("Unsupported archive integration value kind.");
        object data = kind switch
        {
            ArchiveRegistryValueKind.String or ArchiveRegistryValueKind.ExpandString =>
                value.Text ?? throw new InvalidDataException("Missing string data."),
            ArchiveRegistryValueKind.Dword => checked((int)(value.Number ?? throw new InvalidDataException("Missing DWORD."))),
            ArchiveRegistryValueKind.Qword => value.Number ?? throw new InvalidDataException("Missing QWORD."),
            ArchiveRegistryValueKind.MultiString => value.Strings ?? throw new InvalidDataException("Missing strings."),
            _ => Convert.FromBase64String(value.Base64 ?? throw new InvalidDataException("Missing binary.")),
        };
        return new ArchiveRegistryValue(kind, data);
    }

    private sealed record LedgerDocument(int Version, long DesiredRevision, LedgerFact[]? Values,
        Dictionary<string, string?>? PriorUserChoices = null,
        [property: System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
        string[]? PendingChoiceRestorations = null);
    private sealed record LedgerFact(
        string KeyPath,
        string ValueName,
        string CleanupRootPath,
        LedgerValue Applied,
        bool PriorExists,
        LedgerValue? Prior,
        string[]? MissingOwnedKeyPaths);
    private sealed record LedgerValue(string Kind, string? Text, long? Number, string[]? Strings, string? Base64);
}
