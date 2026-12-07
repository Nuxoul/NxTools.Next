using System.Diagnostics;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Serialization;
using Microsoft.Win32.SafeHandles;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows.Archive;

// One selected file per GUID lease. Never recursive cleanup or Shell-process lifetime inference.
internal sealed partial class ArchiveEntryCache : IDisposable
{
    internal static readonly TimeSpan Retention = TimeSpan.FromHours(24);
    private const int MaxLocalBusyRetries = 32;
    private readonly string cacheRoot;
    private readonly TimeProvider clock;
    private readonly IPlatformLog? log;
    private readonly Dictionary<Guid, Lease> leases = [];
    private readonly HashSet<Guid> released = [];
    private readonly Queue<Guid> releasedOrder = new();
    private readonly Queue<Guid> localRetirements = new();
    private readonly HashSet<Guid> localRetirementQueued = [];
    private readonly Dictionary<Guid, int> localBusyRetries = [];
    private readonly HashSet<Guid> deferredModifiedLeases = [];
    private readonly Dictionary<Guid, DateTimeOffset> deferredDiskExpiry = [];
    private readonly HashSet<Guid> incompleteRetiredLeases = [];
    private readonly HashSet<Guid> unsafeRetirementSkips = [];
    private readonly Dictionary<Guid, int> externalHolds = [];
    private readonly Dictionary<Guid, (Guid Operation, Guid Session, ulong Generation)> releasedOwners = [];
    private readonly Dictionary<string, IEnumerator<string>> sweeps = new(StringComparer.OrdinalIgnoreCase);
    private int nextSweepRoot;
    private long totalReleaseHashBytes;
    private long totalReleaseChecks;
    private bool disposed;
    internal Task StartupCleanup { get; }
    internal readonly record struct VerificationCounts(long SealHashBytes, long CursorHashBytes, long CursorChecks, long CursorOpens);
    internal readonly record struct RetirementCounts(long HashBytes, long Checks);
    internal VerificationCounts VerificationForFixture {
        get { lock (this) return new(leases.Values.Sum(lease => lease.sealHashBytes), leases.Values.Sum(lease => lease.cursorHashBytes),
            leases.Values.Sum(lease => lease.cursorChecks), leases.Values.Sum(lease => lease.cursorOpens)); }
    }
    internal RetirementCounts RetirementForFixture {
        get { lock (this) return new(totalReleaseHashBytes, totalReleaseChecks); }
    }
    internal int ActiveLeaseCountForFixture {
        get { lock (this) return leases.Count; }
    }

    private ArchiveEntryCache(string root, TimeProvider? clock = null, IPlatformLog? log = null)
    {
        cacheRoot = Path.Combine(root, "archive", "sessions");
        this.clock = clock ?? TimeProvider.System; this.log = log;
        StartupCleanup = Task.Run(() => { lock (this) { if (!disposed) Sweep(); } });
    }
    internal static ArchiveEntryCache Production(IPlatformLog? log = null)
    {
        var local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        if (!Path.IsPathFullyQualified(local)) throw new ArchiveOutputException("source_unavailable");
        return new(Path.Combine(local, "NxTools", "NxTools.Next", "cache"), log: log);
    }
    internal static ArchiveEntryCache ForOwnedTestCache(string root, TimeProvider? clock = null)
    { ArchiveReadHelper.GuardOwnedRoot(root); return new(root, clock); }

    private sealed record FileId(ulong Volume, ulong Low, ulong High)
    {
        internal static FileId Read(SafeFileHandle handle) { var id = OutputNative.Identity(handle); return new(id.Volume, id.IdLow, id.IdHigh); }
    }
    private sealed record DirectoryStamp(string Relative, FileId Identity);
    private sealed record OutputStamp(string Relative, FileId Identity, long Size, long Modified,
        string Digest, uint Attributes, bool ZonePresent, string? ZoneDigest);
    [JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
    private sealed record ManifestRecord(int Version, Guid LeaseId, Guid OperationId, Guid SessionId,
        ulong Generation, long ExpiresUtcTicks, FileId RootIdentity, OutputStamp? Output,
        DirectoryStamp[] Directories, bool OutputRemoved, bool Retired);

    internal sealed class Lease : IDisposable
    {
        internal Guid Id => record.LeaseId;
        internal Guid Operation => record.OperationId;
        internal Guid Session => record.SessionId;
        internal ulong Generation => record.Generation;
        internal string Root { get; }
        internal DateTimeOffset Expires => new(record.ExpiresUtcTicks, TimeSpan.Zero);
        private readonly List<SafeFileHandle> parents = [];
        internal ArchiveTempPolicy Policy { get; } = ArchiveTempPolicy.Default;
        private SafeFileHandle? root;
        private FileStream? manifest;
        private ManifestRecord record = null!;
        private byte[] manifestBytes = [];
        private bool retirementRecord;
        private bool disposed;
        private ArchiveSourceActivity.Reservation? sourceActivity;
        internal long sealHashBytes, cursorHashBytes, cursorChecks, cursorOpens;
        internal long releaseHashBytes, releaseChecks;
        internal enum ReleaseResult { Completed, Busy, DeferredModified, UnsafeOrForeign }
        internal long? SealedSize => !disposed && !record.Retired ? record.Output?.Size : null;
        internal void BindSourceActivity(ArchiveSourceActivity.Reservation reservation) {
            if (disposed || sourceActivity is not null) throw new ArchiveOutputException("source_unavailable");
            sourceActivity = reservation;
        }
        private SafeFileHandle Base => parents[^1];
        private SafeFileHandle RootHandle => root ?? throw new ArchiveOutputException("source_unavailable");
        private string RetiredName => $"{Id:D}.retire.json";

        internal Lease(string baseRoot, Guid id, Guid operation, Guid session, ulong generation, DateTimeOffset expires, ArchiveTempPolicy policy)
        {
            Root = Path.Combine(baseRoot, id.ToString("D"));
            Policy = policy;
            try {
                using var prepared = ArchiveOutputSession.Open(baseRoot, operation);
                OpenBase(baseRoot);
                root = OutputNative.Open(Base, id.ToString("D"), true, create: true, exclusive: true);
                using var files = OutputNative.Open(root, "files", true, create: true, exclusive: true);
                record = new(2, id, operation, session, generation, expires.UtcTicks, FileId.Read(root), null,
                    [new("files", FileId.Read(files))], false, false);
                manifest = new FileStream(OutputNative.Open(root, "manifest.json", false, create: true, exclusive: true), FileAccess.ReadWrite);
                Persist();
            } catch { Dispose(); throw; }
        }
        private Lease(string baseRoot, Guid id, bool retired)
        {
            Root = Path.Combine(baseRoot, id.ToString("D")); retirementRecord = retired;
            try {
                OpenBase(baseRoot);
                if (!retired) root = OutputNative.Open(Base, id.ToString("D"), true);
                manifest = new FileStream(OutputNative.Open(retired ? Base : RootHandle,
                    retired ? $"{id:D}.retire.json" : "manifest.json", false), FileAccess.ReadWrite);
                if (manifest.Length is < 1 or > 65536) throw new InvalidDataException();
                manifestBytes = new byte[(int)manifest.Length]; manifest.ReadExactly(manifestBytes);
                record = JsonSerializer.Deserialize<ManifestRecord>(manifestBytes) ?? throw new InvalidDataException();
                Validate(id);
                if (retired) {
                    if (!record.Retired) throw new InvalidDataException();
                    try { root = OutputNative.Open(Base, id.ToString("D"), true); }
                    catch (ArchiveOutputException missing) when (missing.NativeCode is 2 or 3) { }
                }
                if (root is not null && FileId.Read(root) != record.RootIdentity) throw new ArchiveOutputException("source_changed");
            } catch { Dispose(); throw; }
        }
        private void OpenBase(string baseRoot)
        {
            var full = Path.GetFullPath(baseRoot);
            parents.Add(OutputNative.Open(null, "\\??\\" + char.ToUpperInvariant(full[0]) + ":\\", true));
            foreach (var part in full[3..].Split('\\')) { ArchiveOutputSession.Validate(part); parents.Add(OutputNative.Open(parents[^1], part, true)); }
        }
        private void Validate(Guid id)
        {
            if (record.Version != 2 || record.LeaseId != id || record.OperationId == Guid.Empty || record.SessionId == Guid.Empty ||
                record.Generation == 0 || record.ExpiresUtcTicks <= DateTimeOffset.MinValue.UtcTicks || record.ExpiresUtcTicks > DateTimeOffset.MaxValue.UtcTicks ||
                record.RootIdentity is null || record.Directories is null || record.Directories.Length > 64 || record.OutputRemoved && !record.Retired) throw new InvalidDataException();
            var names = new HashSet<string>(StringComparer.Ordinal);
            foreach (var directory in record.Directories) {
                if (directory is null || directory.Identity is null) throw new InvalidDataException();
                ValidateRelative(directory.Relative); if (!names.Add(directory.Relative)) throw new InvalidDataException();
            }
            if (record.Output is { } output) {
                ValidateRelative(output.Relative);
                if (output.Identity is null || output.Size is < 0 || output.Digest is null || output.Digest.Length != 64 ||
                    !output.Digest.All(Uri.IsHexDigit) || output.ZonePresent != (output.ZoneDigest is { Length: 64 }) ||
                    output.ZoneDigest is not null && !output.ZoneDigest.All(Uri.IsHexDigit)) throw new InvalidDataException();
            } else if (record.OutputRemoved && !record.Retired) throw new InvalidDataException();
        }
        private static string[] ValidateRelative(string name)
        {
            if (name is null || name.Length is < 1 or > 32767 || name.Contains('\\')) throw new InvalidDataException();
            var parts = name.Split('/'); if (parts.Length > 64) throw new InvalidDataException();
            foreach (var part in parts) ArchiveOutputSession.Validate(part);
            return parts;
        }
        private bool MatchesManifest()
        {
            if (manifest is null || manifest.Length != manifestBytes.Length) return false;
            manifest.Position = 0; var actual = new byte[manifestBytes.Length]; manifest.ReadExactly(actual);
            return actual.AsSpan().SequenceEqual(manifestBytes);
        }
        private void Persist()
        {
            manifestBytes = JsonSerializer.SerializeToUtf8Bytes(record);
            if (manifestBytes.Length > 65536) throw new InvalidDataException();
            var stream = manifest ?? throw new InvalidDataException();
            stream.Position = 0; stream.SetLength(0); stream.Write(manifestBytes); stream.Flush(true);
        }
        private SafeFileHandle OpenOutput(string name, bool readOnly, List<SafeFileHandle>? retainedParents = null)
        {
            var parts = ValidateRelative(name); var held = retainedParents ?? [];
            try {
                var parent = RootHandle;
                if (FileId.Read(parent) != record.RootIdentity) throw new ArchiveOutputException("source_changed");
                for (var index = 0; index < parts.Length - 1; index++) {
                    var next = OutputNative.Open(parent, parts[index], true); held.Add(next); parent = next;
                    var relative = string.Join('/', parts[..(index + 1)]);
                    var expected = record.Directories.FirstOrDefault(item => item.Relative == relative);
                    if ((record.Output is not null || expected is not null) && (expected is null || FileId.Read(next) != expected.Identity)) throw new ArchiveOutputException("source_changed");
                }
                return OutputNative.Open(parent, parts[^1], false, readOnly: readOnly, metadataCleanup: !readOnly);
            } finally { if (retainedParents is null) foreach (var handle in held.AsEnumerable().Reverse()) handle.Dispose(); }
        }
        internal long Seal(string output)
        {
            var prefix = Root + "\\";
            if (record.Retired || !output.StartsWith(prefix, StringComparison.OrdinalIgnoreCase)) throw new ArchiveOutputException("invalid_component");
            var name = output[prefix.Length..].Replace('\\', '/'); var parts = ValidateRelative(name);
            using var handle = OpenOutput(name, true);
            var baseline = OutputNative.Identity(handle);
            if (baseline.Size < 0) throw new ArchiveOutputException("resource_limit");
            using var stream = new FileStream(handle, FileAccess.Read);
            var attributes = ArchiveMetadataNative.Attributes(handle);
            var mark = ArchiveMotw.Read(handle); string? zoneDigest;
            try { zoneDigest = mark is null ? null : Convert.ToHexString(SHA256.HashData(mark)); }
            finally { if (mark is not null) CryptographicOperations.ZeroMemory(mark); }
            var digest = Convert.ToHexString(SHA256.HashData(stream));
            sealHashBytes += stream.Position;
            var stamp = new OutputStamp(name, new(baseline.Volume, baseline.IdLow, baseline.IdHigh), baseline.Size, baseline.Modified,
                digest, attributes, zoneDigest is not null, zoneDigest);
            var directories = record.Directories.ToDictionary(item => item.Relative, StringComparer.Ordinal);
            var held = new List<SafeFileHandle>();
            try {
                var parent = RootHandle;
                for (var index = 0; index < parts.Length - 1; index++) {
                    var next = OutputNative.Open(parent, parts[index], true); held.Add(next); parent = next;
                    var relative = string.Join('/', parts[..(index + 1)]); var identity = FileId.Read(next);
                    if (directories.TryGetValue(relative, out var original) && original.Identity != identity) throw new ArchiveOutputException("source_changed");
                    directories[relative] = new(relative, identity);
                }
            } finally { foreach (var directory in held.AsEnumerable().Reverse()) directory.Dispose(); }
            record = record with { Output = stamp, Directories = directories.Values.ToArray() }; Persist();
            return stamp.Size;
        }
        private sealed class ShellOutputLease(SafeFileHandle handle, List<SafeFileHandle> ancestry) : IDisposable
        {
            public void Dispose() { handle.Dispose(); CloseChain(ancestry); }
        }
        internal IDisposable OpenShellOutput(out string path)
        {
            if (disposed || record.Retired || record.Output is not { } output || !MatchesManifest()) throw new ArchiveOutputException("source_unavailable");
            var ancestry = OpenRootChain(Root); SafeFileHandle? handle = null;
            try {
                if (FileId.Read(ancestry[^1]) != record.RootIdentity) throw new ArchiveOutputException("source_changed");
                handle = OpenOutput(output.Relative, true, ancestry);
                var baseline = OutputNative.Identity(handle);
                if (new FileId(baseline.Volume, baseline.IdLow, baseline.IdHigh) != output.Identity || baseline.Size != output.Size || baseline.Modified != output.Modified ||
                    ArchiveMetadataNative.Attributes(handle) != output.Attributes) throw new ArchiveOutputException("source_changed");
                var mark = ArchiveMotw.Read(handle);
                try { if ((mark is not null) != output.ZonePresent || mark is not null && !CryptographicOperations.FixedTimeEquals(SHA256.HashData(mark), Convert.FromHexString(output.ZoneDigest!))) throw new ArchiveOutputException("source_changed"); }
                finally { if (mark is not null) CryptographicOperations.ZeroMemory(mark); }
                using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
                var bytes = new byte[65536]; long offset = 0;
                while (offset < output.Size) { var read = RandomAccess.Read(handle, bytes, offset); if (read == 0) throw new ArchiveOutputException("source_changed"); hash.AppendData(bytes, 0, read); offset += read; }
                if (!CryptographicOperations.FixedTimeEquals(hash.GetHashAndReset(), Convert.FromHexString(output.Digest)) || OutputNative.Identity(handle) != baseline) throw new ArchiveOutputException("source_changed");
                path = Path.Combine(Root, output.Relative.Replace('/', '\\'));
                return new ShellOutputLease(handle, ancestry); // Keep the entire exact ancestry through native launch.
            } catch { handle?.Dispose(); CloseChain(ancestry); throw; }
        }
        internal IntPtr OpenVirtualStream(long? expectedSize,CancellationToken cancellationToken,out long actualSize)
        {
            if(disposed||record.Retired||record.Output is not {} output||!MatchesManifest())throw new ArchiveOutputException("source_unavailable");
            using var held=OpenOutput(output.Relative,true);
            var stamp=OutputNative.Identity(held);
            var expected=$"v2:{output.Identity.Volume:X}:{output.Identity.High:X16}{output.Identity.Low:X16}:{output.Size:X}:{output.Modified:X}:{output.Digest}";
            var actualIdentity=ArchiveOutputSession.TargetIdentity(held,cancellationToken);
            // TargetIdentity reads this write-denied held object completely before returning.
            cursorHashBytes+=stamp.Size;cursorChecks++;
            if(actualIdentity!=expected||stamp.Size!=output.Size||expectedSize is {} size&&stamp.Size!=size)throw new ArchiveOutputException("source_changed");
            cancellationToken.ThrowIfCancellationRequested();
            var stable=OutputNative.StableDirectoryPath(held); // Final path of the exact held, verified FILE object.
            var result=OpenNativeVirtualStream(stable,0x20,0,false,IntPtr.Zero,out var stream); // STGM_READ|SHARE_DENY_WRITE
            if(result<0)throw new System.Runtime.InteropServices.COMException("virtual_stream_open",result);
            cursorOpens++;
            actualSize=stamp.Size;
            return stream; // Native +1 is transferred in STGMEDIUM; held binding closes only after this open.
        }
        [System.Runtime.InteropServices.DllImport("shlwapi.dll",EntryPoint="SHCreateStreamOnFileEx",CharSet=System.Runtime.InteropServices.CharSet.Unicode,ExactSpelling=true)]
        private static extern int OpenNativeVirtualStream(string path,uint mode,uint attributes,[System.Runtime.InteropServices.MarshalAs(System.Runtime.InteropServices.UnmanagedType.Bool)]bool create,IntPtr template,out IntPtr stream);
        internal bool Eligible(DateTimeOffset now) => record.Retired || record.ExpiresUtcTicks <= now.UtcTicks;
        internal bool Release() => ReleaseDetailed(allowExpiredModified: false, out _) == ReleaseResult.Completed;
        internal ReleaseResult ReleaseDetailed(bool allowExpiredModified, out string? diagnosticReason)
        {
            diagnosticReason = null;
            try {
                if (!MatchesManifest()) { diagnosticReason = "manifest_mismatch"; return ReleaseResult.UnsafeOrForeign; }
                if (!record.Retired) { record = record with { Retired = true }; Persist(); }
                if (!record.OutputRemoved && retirementRecord && root is null)
                    record = record with { OutputRemoved = true };
                if (!record.OutputRemoved && record.Output is { } output) {
                    SafeFileHandle handle;
                    try { handle = OpenOutput(output.Relative, false); }
                    catch (ArchiveOutputException missing) when (missing.NativeCode is 2 or 3) {
                        // The exact owned manifest records the only output; no replacement is followed.
                        record = record with { OutputRemoved = true }; return FinishRetireEmpty(ref diagnosticReason);
                    }
                    catch (ArchiveOutputException unsafeFailure) when (unsafeFailure.Stage is "source_changed" or "reparse_component") {
                        diagnosticReason = unsafeFailure.Stage;
                        return ReleaseResult.UnsafeOrForeign;
                    }
                    catch (ArchiveOutputException busyFailure) when (busyFailure.NativeCode is 32 or 33) {
                        diagnosticReason = "sharing_violation";
                        return ReleaseResult.Busy;
                    }
                    catch (Exception busy) when (busy is IOException or UnauthorizedAccessException) {
                        diagnosticReason = "io_busy";
                        return ReleaseResult.Busy;
                    }
                    using (handle) {
                        releaseChecks++;
                        var baseline = OutputNative.Identity(handle);
                        if (new FileId(baseline.Volume, baseline.IdLow, baseline.IdHigh) != output.Identity) {
                            diagnosticReason = "file_id_mismatch";
                            return ReleaseResult.UnsafeOrForeign;
                        }
                        var metadataMatches = baseline.Size == output.Size &&
                            baseline.Modified == output.Modified &&
                            ArchiveMetadataNative.Attributes(handle) == output.Attributes;
                        if (allowExpiredModified) {
                            // RootIdentity, every ancestor directory FileId, no-reparse, manifest bytes,
                            // and output FileId all match our owned cache file; safe to reclaim on expiry.
                            if (!metadataMatches) diagnosticReason = "expired_owned_modified";
                            ArchiveMetadataNative.ClearOwnedReadOnly(handle);
                            OutputNative.DeleteHandle(handle);
                        } else {
                            if (!metadataMatches) {
                                diagnosticReason = "owned_modified_unexpired";
                                return ReleaseResult.DeferredModified;
                            }
                            var mark = ArchiveMotw.Read(handle, shareDelete: true);
                            try {
                                if ((mark is not null) != output.ZonePresent || mark is not null && !CryptographicOperations.FixedTimeEquals(SHA256.HashData(mark), Convert.FromHexString(output.ZoneDigest!))) {
                                    diagnosticReason = "owned_modified_unexpired";
                                    return ReleaseResult.DeferredModified;
                                }
                            }
                            finally { if (mark is not null) CryptographicOperations.ZeroMemory(mark); }
                            using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
                            var bytes = new byte[65536]; long offset = 0;
                            while (offset < output.Size) {
                                var read = RandomAccess.Read(handle, bytes, offset);
                                if (read == 0) { diagnosticReason = "owned_modified_unexpired"; return ReleaseResult.DeferredModified; }
                                hash.AppendData(bytes, 0, read);
                                offset += read;
                                releaseHashBytes += read;
                            }
                            if (!CryptographicOperations.FixedTimeEquals(hash.GetHashAndReset(), Convert.FromHexString(output.Digest)) || OutputNative.Identity(handle) != baseline) {
                                diagnosticReason = "owned_modified_unexpired";
                                return ReleaseResult.DeferredModified;
                            }
                            ArchiveMetadataNative.ClearOwnedReadOnly(handle); OutputNative.DeleteHandle(handle);
                        }
                    }
                }
                // Recovery rechecks the durable retired stamp if deletion preceded a restart.
                if (!record.OutputRemoved) record = record with { OutputRemoved = true };
                return FinishRetireEmpty(ref diagnosticReason);
            }
            catch (ArchiveOutputException unsafeFailure) when (unsafeFailure.Stage is "source_changed" or "reparse_component") {
                diagnosticReason = unsafeFailure.Stage;
                return ReleaseResult.UnsafeOrForeign;
            }
            catch (Exception failure) when (Recoverable(failure)) {
                diagnosticReason = "recoverable_busy";
                return ReleaseResult.Busy;
            }
        }
        private ReleaseResult FinishRetireEmpty(ref string? diagnosticReason)
        {
            try {
                if (RetireEmpty()) return ReleaseResult.Completed;
                diagnosticReason = "retire_incomplete";
                return ReleaseResult.Busy;
            }
            catch (ArchiveOutputException unsafeFailure) when (unsafeFailure.Stage is "source_changed" or "reparse_component") {
                diagnosticReason = unsafeFailure.Stage;
                return ReleaseResult.UnsafeOrForeign;
            }
            catch (Exception failure) when (Recoverable(failure)) {
                diagnosticReason = "directory_busy";
                return ReleaseResult.Busy;
            }
        }
        internal bool Abort() => Release();
        private bool RetireEmpty()
        {
            if (!MatchesManifest() || !record.OutputRemoved || !record.Retired) return false;
            if (root is null && retirementRecord) {
                try { root = OutputNative.Open(Base, Id.ToString("D"), true); }
                catch (ArchiveOutputException missing) when (missing.NativeCode is 2 or 3) { }
                if (root is not null && FileId.Read(root) != record.RootIdentity) throw new ArchiveOutputException("source_changed");
            }
            if (root is not null) {
                if (FileId.Read(root) != record.RootIdentity) throw new ArchiveOutputException("source_changed");
                // Preserve recovery authority before any directory deletion can fail.
                if (!retirementRecord) {
                    OutputNative.RenameNoReplace(manifest!.SafeFileHandle, Base, RetiredName);
                    retirementRecord = true;
                }
                foreach (var directory in record.Directories.OrderByDescending(item => item.Relative.Count(c => c == '/'))) RetireDirectory(directory);
                root.Dispose(); root = null;
                try {
                    using var current = OutputNative.Open(Base, Id.ToString("D"), true, retireDirectory: true);
                    if (FileId.Read(current) != record.RootIdentity) throw new ArchiveOutputException("source_changed");
                    OutputNative.DeleteHandle(current);
                } catch (ArchiveOutputException missing) when (missing.NativeCode is 2 or 3) { }
            }
            // A record survives every failed root retirement; no GUID-name ownership inference.
            if (!retirementRecord) return false;
            OutputNative.DeleteHandle(manifest!.SafeFileHandle); manifest.Dispose(); manifest = null;
            return true;
        }
        private void RetireDirectory(DirectoryStamp target)
        {
            var parts = ValidateRelative(target.Relative); var held = new List<SafeFileHandle>();
            try {
                var parent = RootHandle;
                for (var index = 0; index < parts.Length - 1; index++) {
                    var next = OutputNative.Open(parent, parts[index], true); held.Add(next); parent = next;
                    var relative = string.Join('/', parts[..(index + 1)]);
                    var expected = record.Directories.FirstOrDefault(item => item.Relative == relative);
                    if (expected is null || FileId.Read(next) != expected.Identity) throw new ArchiveOutputException("source_changed");
                }
                using var current = OutputNative.Open(parent, parts[^1], true, retireDirectory: true);
                if (FileId.Read(current) != target.Identity) throw new ArchiveOutputException("source_changed");
                OutputNative.DeleteHandle(current); // Windows refuses unknown nonempty directories.
            } catch (ArchiveOutputException missing) when (missing.NativeCode is 2 or 3) { }
            finally { foreach (var directory in held.AsEnumerable().Reverse()) directory.Dispose(); }
        }
        internal static Lease Reopen(string baseRoot, Guid id, bool retired) => new(baseRoot, id, retired);
        public void Dispose()
        {
            if (disposed) return; disposed = true;
            manifest?.Dispose(); root?.Dispose();
            foreach (var parent in parents.AsEnumerable().Reverse()) parent.Dispose(); parents.Clear();
            sourceActivity?.Dispose(); sourceActivity = null;
        }
    }
    private static bool Recoverable(Exception failure) => failure is IOException or InvalidDataException or UnauthorizedAccessException or ArchiveOutputException or JsonException or InvalidOperationException or KeyNotFoundException or FormatException or OverflowException or ArgumentException;

    private void EnqueueLocalRetirement(Guid id)
    {
        if (leases.ContainsKey(id) && localRetirementQueued.Add(id)) localRetirements.Enqueue(id);
    }

    private Lease.ReleaseResult TryRetireLease(Lease lease, bool allowExpiredModified, out string? reason)
    {
        var hashBefore = lease.releaseHashBytes;
        var checksBefore = lease.releaseChecks;
        var outcome = lease.ReleaseDetailed(allowExpiredModified, out reason);
        totalReleaseHashBytes += lease.releaseHashBytes - hashBefore;
        totalReleaseChecks += lease.releaseChecks - checksBefore;
        if (outcome == Lease.ReleaseResult.Completed && reason == "expired_owned_modified")
        {
            try { log?.Write("info", "archive.cache.expired_modified_reclaimed", lease.Operation, new Dictionary<string, object?> { ["reason"] = reason }); } catch { }
        }
        return outcome;
    }

    private void RemoveRetiredLease(Guid id, Lease lease)
    {
        leases.Remove(id);
        localBusyRetries.Remove(id);
        deferredModifiedLeases.Remove(id);
        localRetirementQueued.Remove(id);
        lease.Dispose();
    }

    private void HandleIncompleteLocalRetirement(Guid id, Lease lease, Lease.ReleaseResult outcome, string? reason)
    {
        switch (outcome)
        {
            case Lease.ReleaseResult.Busy:
                var retries = localBusyRetries.GetValueOrDefault(id) + 1;
                localBusyRetries[id] = retries;
                if (retries < MaxLocalBusyRetries) EnqueueLocalRetirement(id);
                else
                {
                    if (incompleteRetiredLeases.Count < 4096) incompleteRetiredLeases.Add(id);
                    try { log?.Write("info", "archive.cache.retirement_deferred", lease.Operation, new Dictionary<string, object?> { ["reason"] = "busy_retry_limit", ["retries"] = retries }); } catch { }
                    RemoveRetiredLease(id, lease);
                }
                break;
            case Lease.ReleaseResult.DeferredModified:
                localBusyRetries.Remove(id);
                if (deferredModifiedLeases.Add(id))
                {
                    try { log?.Write("info", "archive.cache.retirement_deferred", lease.Operation, new Dictionary<string, object?> { ["reason"] = reason ?? "owned_modified_unexpired" }); } catch { }
                }
                break;
            case Lease.ReleaseResult.UnsafeOrForeign:
                if (unsafeRetirementSkips.Count < 4096 && unsafeRetirementSkips.Add(id))
                {
                    try { log?.Write("warn", "archive.cache.retirement_skipped", lease.Operation, new Dictionary<string, object?> { ["reason"] = reason ?? "identity_mismatch" }); } catch { }
                }
                RemoveRetiredLease(id, lease);
                break;
        }
    }

    // One startup/admission batch, max8 filesystem entries; no timer or replacement worker.
    internal void Sweep()
    {
        lock (this) {
            if (disposed) return;
            var timer = Stopwatch.StartNew(); var inspected = 0; var removed = 0; var eligible = 0;
            var now = clock.GetUtcNow();
            try {
                if (deferredModifiedLeases.Count > 0) {
                    List<Guid>? newlyExpired = null;
                    foreach (var deferredId in deferredModifiedLeases) {
                        if (!leases.TryGetValue(deferredId, out var deferredLease)) { (newlyExpired ??= []).Add(deferredId); continue; }
                        if (deferredLease.Expires <= now && !externalHolds.ContainsKey(deferredId) && !consumerHolds.ContainsKey(deferredId)) {
                            (newlyExpired ??= []).Add(deferredId);
                            EnqueueLocalRetirement(deferredId);
                        }
                    }
                    if (newlyExpired is not null) foreach (var deferredId in newlyExpired) deferredModifiedLeases.Remove(deferredId);
                }
                var localBatchSize = Math.Min(8, localRetirements.Count);
                for (var index = 0; index < localBatchSize; index++) {
                    var id = localRetirements.Dequeue();
                    localRetirementQueued.Remove(id);
                    if (!leases.TryGetValue(id, out var inactive)) continue;
                    if (externalHolds.ContainsKey(id) || consumerHolds.ContainsKey(id)) { EnqueueLocalRetirement(id); continue; }
                    var outcome = TryRetireLease(inactive, inactive.Expires <= now, out var reason);
                    if (outcome == Lease.ReleaseResult.Completed) { RemoveRetiredLease(id, inactive); removed++; }
                    else HandleIncompleteLocalRetirement(id, inactive, outcome, reason);
                }
                var roots = InventoryRoots();
                // One entry from each root per turn: a busy/default root cannot starve old bases.
                var exhausted = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                while (inspected < 8 && exhausted.Count < roots.Length) {
                    var baseRoot = roots[nextSweepRoot % roots.Length]; nextSweepRoot = (nextSweepRoot + 1) % roots.Length;
                    if (exhausted.Contains(baseRoot)) continue;
                    try {
                        using var protectedRoot = ProtectSweepRoot(baseRoot);
                        if (!sweeps.TryGetValue(baseRoot, out var iterator)) sweeps[baseRoot] = iterator = Directory.EnumerateFileSystemEntries(baseRoot).GetEnumerator();
                        if (!iterator.MoveNext()) { iterator.Dispose(); sweeps.Remove(baseRoot); exhausted.Add(baseRoot); continue; }
                        inspected++; var name = Path.GetFileName(iterator.Current);
                        var retired = name.EndsWith(".retire.json", StringComparison.Ordinal);
                        var rawId = retired ? name[..^12] : name;
                        if (!Guid.TryParseExact(rawId, "D", out var id) || leases.ContainsKey(id) || unsafeRetirementSkips.Contains(id)) continue;
                        if (deferredDiskExpiry.TryGetValue(id, out var deferredUntil))
                        {
                            if (deferredUntil > now) continue;
                            deferredDiskExpiry.Remove(id);
                        }
                        try {
                            using var inactive = Lease.Reopen(baseRoot, id, retired);
                            if (!inactive.Eligible(now)) continue;
                            eligible++;
                            var outcome = TryRetireLease(inactive, inactive.Expires <= now, out var reason);
                            if (outcome == Lease.ReleaseResult.Completed) {
                                removed++;
                                deferredDiskExpiry.Remove(id);
                                incompleteRetiredLeases.Remove(id);
                            }
                            else if (outcome == Lease.ReleaseResult.DeferredModified)
                            {
                                if (deferredDiskExpiry.Count < 4096) deferredDiskExpiry[id] = inactive.Expires;
                            }
                            else if (outcome == Lease.ReleaseResult.UnsafeOrForeign)
                            {
                                incompleteRetiredLeases.Remove(id);
                                if (unsafeRetirementSkips.Count < 4096 && unsafeRetirementSkips.Add(id))
                                {
                                    try { log?.Write("warn", "archive.cache.retirement_skipped", inactive.Operation, new Dictionary<string, object?> { ["reason"] = reason ?? "identity_mismatch" }); } catch { }
                                }
                            }
                        } catch (Exception failure) when (Recoverable(failure)) { }
                    } catch (Exception failure) when (Recoverable(failure)) {
                        if (sweeps.Remove(baseRoot, out var iterator)) iterator.Dispose();
                        exhausted.Add(baseRoot);
                    }
                }
            } catch (Exception failure) when (Recoverable(failure)) { }
            try { log?.Write("info", "archive.cache.sweep", Guid.NewGuid(), new Dictionary<string, object?> {
                ["inspected"] = inspected, ["eligible"] = eligible, ["removed"] = removed, ["elapsed_ms"] = timer.ElapsedMilliseconds }); } catch { }
        }
    }
    internal Lease Create(Guid operation, Guid session, ulong generation, Guid? requestedId = null, ArchiveTempPolicy? tempPolicy = null)
    {
        lock (this) {
            if (disposed) throw new ObjectDisposedException(nameof(ArchiveEntryCache));
            var policy = tempPolicy ?? ArchiveTempPolicy.Default; policy.Validate();
            Sweep();
            var id = requestedId ?? Guid.NewGuid();
            if (id == Guid.Empty || leases.ContainsKey(id) || released.Contains(id)) throw new ArchiveOutputException("invalid_request");
            var root = policy.BaseDirectory.Length == 0 ? cacheRoot : AdmitCustomRoot(policy);
            var lease = new Lease(root, id, operation, session, generation, clock.GetUtcNow().AddHours(policy.RetentionHours), policy); leases.Add(id, lease); return lease;
        }
    }
    internal bool Owns(Guid id, Guid operation, Guid session, ulong generation)
    { lock (this) return !released.Contains(id) && leases.TryGetValue(id, out var lease) && lease.Operation == operation && lease.Session == session && lease.Generation == generation; }
    internal IntPtr OpenVirtualStream(Guid id,Guid operation,Guid session,ulong generation,long? expectedSize,CancellationToken cancellationToken,out long actualSize)
    { lock(this) {
        if(!Owns(id,operation,session,generation))throw new ArchiveOutputException("source_unavailable");
        return leases[id].OpenVirtualStream(expectedSize,cancellationToken,out actualSize);
    } }
    internal bool OwnsOrReleased(Guid id, Guid operation, Guid session, ulong generation)
    { lock (this) return leases.TryGetValue(id, out var lease) && lease.Operation == operation && lease.Session == session && lease.Generation == generation ||
        releasedOwners.TryGetValue(id, out var owner) && owner == (operation, session, generation); }
    internal bool HoldExternal(Guid id, Guid operation, Guid session, ulong generation)
    {
        lock (this) {
            if (!Owns(id, operation, session, generation) || externalHolds.ContainsKey(id)) return false;
            externalHolds[id] = 1; return true;
        }
    }
    internal IDisposable OpenShellOutput(Guid id, out string path, out bool cleanupOnExit)
    { lock (this) { cleanupOnExit = leases[id].Policy.CleanupOnChildExit; return leases[id].OpenShellOutput(out path); } }
    internal bool EndExternal(Guid id, bool cleanupOnExit)
    {
        lock (this) {
            externalHolds.Remove(id);
            return (cleanupOnExit || released.Contains(id)) && Release(id);
        }
    }
    internal bool Release(Guid id)
    {
        lock (this) {
            if (!leases.TryGetValue(id, out var lease))
                return releasedOwners.ContainsKey(id) && !unsafeRetirementSkips.Contains(id) && !incompleteRetiredLeases.Contains(id);
            RememberReleased(id, enqueueLocal: false);
            if (externalHolds.ContainsKey(id) || consumerHolds.ContainsKey(id)) { EnqueueLocalRetirement(id); return false; }
            var outcome = TryRetireLease(lease, lease.Expires <= clock.GetUtcNow(), out var reason);
            if (outcome == Lease.ReleaseResult.Completed) { RemoveRetiredLease(id, lease); return true; }
            HandleIncompleteLocalRetirement(id, lease, outcome, reason);
            return false;
        }
    }
    private void RememberReleased(Guid id, bool enqueueLocal = true)
    {
        if (!released.Add(id)) return;
        if (leases.TryGetValue(id, out var lease)) releasedOwners[id] = (lease.Operation, lease.Session, lease.Generation);
        releasedOrder.Enqueue(id);
        if (enqueueLocal) EnqueueLocalRetirement(id);
        if (releasedOrder.Count > 4096) { var oldest = releasedOrder.Dequeue(); if (!leases.ContainsKey(oldest)) { released.Remove(oldest); releasedOwners.Remove(oldest); } }
    }
    internal bool Abort(Guid id)
    {
        lock (this) {
            if (!leases.Remove(id, out var lease)) return false;
            localBusyRetries.Remove(id);
            deferredModifiedLeases.Remove(id);
            localRetirementQueued.Remove(id);
            RememberReleased(id, enqueueLocal: false); var removed = lease.Abort(); lease.Dispose(); return removed;
        }
    }
    public void Dispose()
    {
        lock (this) {
            if (disposed) return; disposed = true;
            foreach (var iterator in sweeps.Values) iterator.Dispose(); sweeps.Clear();
            var now = clock.GetUtcNow();
            foreach (var lease in leases.Values) {
                if (released.Contains(lease.Id) && !externalHolds.ContainsKey(lease.Id) && !consumerHolds.ContainsKey(lease.Id))
                    TryRetireLease(lease, lease.Expires <= now, out _);
                lease.Dispose();
            }
            leases.Clear();
            localBusyRetries.Clear();
            deferredModifiedLeases.Clear();
            deferredDiskExpiry.Clear();
            incompleteRetiredLeases.Clear();
            localRetirementQueued.Clear();
        }
    }
}
