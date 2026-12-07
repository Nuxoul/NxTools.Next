using System.Text.Json;
using NxTools.PlatformHost.Windows.Archive;

namespace NxTools.PlatformHost.Tests;

internal static class ArchiveCacheRetirementTests
{
    private static void Check(bool value, string detail) { if (!value) throw new InvalidOperationException(detail); }
    public static async Task ObstructedRetirementAndRestart()
    {
        var root = ArchiveProductReadTests.Root();
        try {
            string sessionRoot;
            using (var cache = ArchiveEntryCache.ForOwnedTestCache(root)) {
                var lease = cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1); sessionRoot = lease.Root;
                var output = Path.Combine(sessionRoot, "selected.txt"); File.WriteAllText(output, "selected"); lease.Seal(output);
                var unknown = Path.Combine(sessionRoot, "viewer-added.txt"); File.WriteAllText(unknown, "unknown");
                Check(!cache.Release(lease.Id), "output deletion is not complete session retirement");
                Check(!File.Exists(output) && File.ReadAllText(unknown) == "unknown", "preserve only unknown obstruction");
                File.Delete(unknown);
                cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1);
                Check(!Directory.Exists(sessionRoot), "next legal sweep must finish owned retirement");
            }
            string restartRoot;
            using (var cache = ArchiveEntryCache.ForOwnedTestCache(root)) {
                var lease = cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1); restartRoot = lease.Root;
                var output = Path.Combine(restartRoot, "selected.txt"); File.WriteAllText(output, "selected"); lease.Seal(output);
                File.WriteAllText(Path.Combine(restartRoot, "viewer-added.txt"), "unknown");
                Check(!cache.Release(lease.Id), "retirement must remain recoverable");
            }
            File.Delete(Path.Combine(restartRoot, "viewer-added.txt"));
            using (var restarted = ArchiveEntryCache.ForOwnedTestCache(root)) {
                await restarted.StartupCleanup;
                Check(!Directory.Exists(restartRoot), "restart sweep must recover explicit ownership facts");
            }
            string replacedRoot;
            using (var original = ArchiveEntryCache.ForOwnedTestCache(root)) {
                var lease = original.Create(Guid.NewGuid(), Guid.NewGuid(), 1); replacedRoot = lease.Root;
                var output = Path.Combine(replacedRoot, "selected.txt"); File.WriteAllText(output, "selected"); lease.Seal(output);
                File.WriteAllText(Path.Combine(replacedRoot, "unknown.txt"), "unknown");
                Check(!original.Release(lease.Id), "obstructed root must remain recoverable");
            }
            Directory.Move(replacedRoot, replacedRoot + "-original"); Directory.CreateDirectory(replacedRoot);
            using (var restarted = ArchiveEntryCache.ForOwnedTestCache(root)) { await restarted.StartupCleanup; restarted.Sweep(); }
            Check(Directory.Exists(replacedRoot), "retired record must not authorize replacement directory");
            var orphan = Path.Combine(root, "archive", "sessions", Guid.NewGuid().ToString("D")); Directory.CreateDirectory(orphan);
            using (var restarted = ArchiveEntryCache.ForOwnedTestCache(root)) await restarted.StartupCleanup;
            Check(Directory.Exists(orphan), "GUID directory without manifest is not cleanup authority");
        } finally { Directory.Delete(root, true); }
    }

    private sealed class Clock : TimeProvider
    {
        internal DateTimeOffset Now = new(2026, 10, 21, 0, 0, 0, TimeSpan.Zero);
        public override DateTimeOffset GetUtcNow() => Now;
    }
    public static async Task ExpiryStartupAndRetainedOwners()
    {
        var root = ArchiveProductReadTests.Root(); var clock = new Clock();
        try {
            string expiredPath, editedPath, replacedPath;
            using (var first = ArchiveEntryCache.ForOwnedTestCache(root, clock)) {
                var expired = first.Create(Guid.NewGuid(), Guid.NewGuid(), 1); expiredPath = Path.Combine(expired.Root, "selected.txt"); File.WriteAllText(expiredPath, "baseline"); expired.Seal(expiredPath);
                var edited = first.Create(Guid.NewGuid(), Guid.NewGuid(), 1); editedPath = Path.Combine(edited.Root, "selected.txt"); File.WriteAllText(editedPath, "baseline"); edited.Seal(editedPath); File.WriteAllText(editedPath, "edited");
                var replaced = first.Create(Guid.NewGuid(), Guid.NewGuid(), 1); replacedPath = Path.Combine(replaced.Root, "selected.txt"); File.WriteAllText(replacedPath, "baseline"); replaced.Seal(replacedPath);
                var foreign = Path.Combine(root, "foreign-replacement.txt"); File.WriteAllText(foreign, "foreign-file"); File.Move(foreign, replacedPath, true);
            }
            using (var early = ArchiveEntryCache.ForOwnedTestCache(root, clock)) {
                await early.StartupCleanup;
                Check(File.Exists(expiredPath) && File.Exists(editedPath) && File.Exists(replacedPath), "unexpired output cleaned at startup");
            }
            clock.Now += ArchiveEntryCache.Retention + TimeSpan.FromTicks(1);
            using (var locked = File.Open(expiredPath, FileMode.Open, FileAccess.Read, FileShare.Read)) {
                using var restart = ArchiveEntryCache.ForOwnedTestCache(root, clock); await restart.StartupCleanup;
                Check(File.Exists(expiredPath) && !File.Exists(editedPath) && File.ReadAllText(replacedPath) == "foreign-file", "expiry must respect lock and replaced FileId while safely reclaiming expired own modified file");
            }
            using (var restart = ArchiveEntryCache.ForOwnedTestCache(root, clock)) {
                await restart.StartupCleanup;
                Check(!File.Exists(expiredPath) && File.ReadAllText(replacedPath) == "foreign-file", "startup did not clean unlocked expired output or deleted foreign replacement");
                var active = restart.Create(Guid.NewGuid(), Guid.NewGuid(), 1); var activePath = Path.Combine(active.Root, "active.txt"); File.WriteAllText(activePath, "active"); active.Seal(activePath);
                clock.Now += ArchiveEntryCache.Retention + TimeSpan.FromTicks(1);
                using (var peer = ArchiveEntryCache.ForOwnedTestCache(root, clock)) {
                    await peer.StartupCleanup;
                    Check(File.ReadAllText(activePath) == "active", "active exclusive manifest was cleaned");
                }
                Check(restart.Release(active.Id) && !Directory.Exists(active.Root), "active owner explicit release did not retire");
            }
        } finally { Directory.Delete(root, true); }
    }
    public static async Task AncestryAndMalformedRecovery()
    {
        var root = ArchiveProductReadTests.Root(); var clock = new Clock();
        try {
            using (var cache = ArchiveEntryCache.ForOwnedTestCache(root, clock)) {
                var lease = cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1); var files = Path.Combine(lease.Root, "files");
                var output = Path.Combine(files, "selected.txt"); File.WriteAllText(output, "baseline"); lease.Seal(output);
                Directory.Move(files, files + "-original"); Directory.CreateDirectory(files); File.Move(Path.Combine(files + "-original", "selected.txt"), output);
                Check(!cache.Release(lease.Id) && File.ReadAllText(output) == "baseline", "replacement ancestor must reject before output deletion");
            }
            string nestedRoot;
            using (var cache = ArchiveEntryCache.ForOwnedTestCache(root, clock)) {
                var lease = cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1); nestedRoot = lease.Root;
                var output = Path.Combine(nestedRoot, "files", "selected.txt"); File.WriteAllText(output, "baseline"); lease.Seal(output);
                File.WriteAllText(Path.Combine(nestedRoot, "files", "unknown.txt"), "unknown");
                Check(!cache.Release(lease.Id) && !File.Exists(output), "nested obstruction must not report retirement");
                Check(File.Exists(nestedRoot + ".retire.json"), "nested obstruction lost fixed-parent recovery authority");
            }
            using (var retirement = JsonDocument.Parse(File.ReadAllBytes(nestedRoot + ".retire.json"))) {
                Check(retirement.RootElement.GetProperty("Retired").GetBoolean() &&
                    !retirement.RootElement.GetProperty("OutputRemoved").GetBoolean(),
                    "retirement must reuse its durable retired stamp without a second output-removed flush");
            }
            File.Delete(Path.Combine(nestedRoot, "files", "unknown.txt"));
            using (var restart = ArchiveEntryCache.ForOwnedTestCache(root, clock)) { await restart.StartupCleanup; Check(!Directory.Exists(nestedRoot), "nested retirement restart recovery"); }
            string removedRoot;
            using (var cache = ArchiveEntryCache.ForOwnedTestCache(root, clock)) {
                var lease = cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1); removedRoot = lease.Root;
                var output = Path.Combine(removedRoot, "files", "selected.txt"); File.WriteAllText(output, "baseline"); lease.Seal(output);
                File.WriteAllText(Path.Combine(removedRoot, "unknown.txt"), "unknown");
                Check(!cache.Release(lease.Id) && !File.Exists(output), "root obstruction must retain its retired record");
            }
            File.Delete(Path.Combine(removedRoot, "unknown.txt")); Directory.Delete(removedRoot);
            using (var restart = ArchiveEntryCache.ForOwnedTestCache(root, clock)) {
                await restart.StartupCleanup;
                Check(!File.Exists(removedRoot + ".retire.json"), "restart must retire a pending record after its owned root is already gone");
            }
            string legacyManifest, nullManifest, eligibleOutput;
            using (var cache = ArchiveEntryCache.ForOwnedTestCache(root, clock)) {
                var legacy = cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1); legacyManifest = Path.Combine(legacy.Root, "manifest.json");
                var malformed = cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1); nullManifest = Path.Combine(malformed.Root, "manifest.json");
                var eligible = cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1); eligibleOutput = Path.Combine(eligible.Root, "files", "selected.txt"); File.WriteAllText(eligibleOutput, "safe"); eligible.Seal(eligibleOutput);
            }
            File.WriteAllText(legacyManifest, "{\"Version\":1}"); File.WriteAllText(nullManifest, "null");
            clock.Now += ArchiveEntryCache.Retention + TimeSpan.FromTicks(1);
            using (var restart = ArchiveEntryCache.ForOwnedTestCache(root, clock)) { await restart.StartupCleanup; restart.Sweep(); }
            Check(File.ReadAllText(legacyManifest) == "{\"Version\":1}" && File.ReadAllText(nullManifest) == "null", "malformed/legacy state was overwritten");
            Check(!File.Exists(eligibleOutput), "malformed manifest prevented later eligible cleanup");
        } finally { Directory.Delete(root, true); }
    }
    public static async Task LocallyRetiredLeasesRotateWithoutStarvation()
    {
        var root = ArchiveProductReadTests.Root();
        try {
            using var cache = ArchiveEntryCache.ForOwnedTestCache(root);
            await cache.StartupCleanup;
            var leases = new List<ArchiveEntryCache.Lease>();
            for (var index = 0; index < 9; index++) {
                var lease = cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1);
                var output = Path.Combine(lease.Root, "files", "selected.txt");
                File.WriteAllText(output, "sealed output"); lease.Seal(output);
                File.WriteAllText(Path.Combine(lease.Root, "unknown.txt"), "unknown obstruction");
                leases.Add(lease);
            }
            foreach (var lease in leases) {
                Check(!cache.Release(lease.Id), "unknown file must prevent full retirement");
                Check(!File.Exists(Path.Combine(lease.Root, "files", "selected.txt")), "sealed output should be removed");
            }
            File.Delete(Path.Combine(leases[8].Root, "unknown.txt"));
            for (var batch = 0; batch < 2; batch++) cache.Sweep();
            Check(!Directory.Exists(leases[8].Root), "ninth locally retired lease starved behind eight obstructed leases");
            Check(!File.Exists(leases[8].Root + ".retire.json"), "ninth retirement did not complete");
            foreach (var lease in leases.Take(8)) {
                Check(File.ReadAllText(Path.Combine(lease.Root, "unknown.txt")) == "unknown obstruction", "sweep deleted an unknown file");
                Check(File.Exists(lease.Root + ".retire.json"), "obstructed lease lost recovery authority");
            }

            // Removal of the ninth entry and admission of another must not invalidate progress.
            var added = cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1);
            var addedOutput = Path.Combine(added.Root, "files", "selected.txt");
            File.WriteAllText(addedOutput, "sealed output"); added.Seal(addedOutput);
            File.WriteAllText(Path.Combine(added.Root, "unknown.txt"), "unknown obstruction");
            Check(!cache.Release(added.Id), "new obstruction must remain incomplete");
            var remaining = leases.Take(8).Append(added).ToArray();
            foreach (var lease in remaining) File.Delete(Path.Combine(lease.Root, "unknown.txt"));
            cache.Sweep();
            Check(remaining.Any(lease => Directory.Exists(lease.Root)), "one batch exceeded the eight-local-lease budget");
            for (var batch = 0; batch < 2; batch++) cache.Sweep();
            foreach (var lease in remaining) {
                Check(!Directory.Exists(lease.Root), "rotation stalled after collection removal/admission");
                Check(!File.Exists(lease.Root + ".retire.json"), "completed retirement left its recovery record");
            }
        } finally { Directory.Delete(root, true); }
    }

    public static async Task ExternallyModifiedCacheReclaimedWithoutInfiniteRehash()
    {
        var root = ArchiveProductReadTests.Root(); var clock = new Clock();
        try {
            var payload = new byte[256 * 1024];
            new Random(42).NextBytes(payload);
            string modifiedPath, modifiedRoot, foreignPath, foreignManifest, busyPath, busyRoot, busyManifest, restartUnexpiredPath, restartUnexpiredRoot;
            FileStream? externalLocker = null;
            try {
                using var cache = ArchiveEntryCache.ForOwnedTestCache(root, clock);
                await cache.StartupCleanup;

                // 1. In-place attribute/content modification while unexpired must NOT spin or re-hash infinitely.
                var modified = cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1);
                modifiedRoot = modified.Root;
                modifiedPath = Path.Combine(modified.Root, "files", "preview.bin");
                File.WriteAllBytes(modifiedPath, payload);
                modified.Seal(modifiedPath);
                // Flip content in-place keeping the exact NTFS FileId.
                payload[0] ^= 0xFF;
                File.WriteAllBytes(modifiedPath, payload);
                File.SetAttributes(modifiedPath, FileAttributes.Archive | FileAttributes.ReadOnly);
                Check(!cache.Release(modified.Id), "unexpired modified cache file stays preserved until expiry");
                Check(File.Exists(modifiedPath), "unexpired user edit must survive immediate release");
                var countsAfterRelease = cache.RetirementForFixture;
                for (var sweep = 0; sweep < 25; sweep++) cache.Sweep();
                Check(cache.RetirementForFixture == countsAfterRelease,
                    $"unexpired modified lease re-checked/re-hashed in Sweep: before={countsAfterRelease} after={cache.RetirementForFixture}");

                // 2. Replaced file (different NTFS FileId) must NEVER be deleted, AND its Win32 handles must be disposed immediately.
                var foreignLease = cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1);
                foreignManifest = Path.Combine(foreignLease.Root, "manifest.json");
                foreignPath = Path.Combine(foreignLease.Root, "files", "replaced.txt");
                File.WriteAllText(foreignPath, "owned");
                foreignLease.Seal(foreignPath);
                var replacementTemp = Path.Combine(root, "outside-file.txt");
                File.WriteAllText(replacementTemp, "outside-content");
                File.Move(replacementTemp, foreignPath, true);
                Check(!cache.Release(foreignLease.Id), "replaced FileId must be refused");
                Check(!cache.Release(foreignLease.Id), "repeat release of unsafe/foreign lease must still return false");
                using (File.Open(foreignManifest, FileMode.Open, FileAccess.ReadWrite, FileShare.None)) { }

                // 3. Sharing violation lock retries boundedly, then disposes active lease handles so it doesn't leak or block later disk sweep.
                var busyLease = cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1);
                busyRoot = busyLease.Root;
                busyManifest = Path.Combine(busyLease.Root, "manifest.json");
                busyPath = Path.Combine(busyLease.Root, "files", "locked.txt");
                File.WriteAllText(busyPath, "locked-content");
                busyLease.Seal(busyPath);
                externalLocker = File.Open(busyPath, FileMode.Open, FileAccess.Read, FileShare.Read);
                Check(!cache.Release(busyLease.Id), "locked file must defer");
                for (var sweep = 0; sweep < 45; sweep++) cache.Sweep();
                Check(File.Exists(busyPath), "locked file must remain while held");
                Check(!cache.Release(busyLease.Id), "repeat release after busy retry limit must still return false");
                using (File.Open(busyManifest, FileMode.Open, FileAccess.ReadWrite, FileShare.None)) { }

                // 4. Advance past Retention: expired own modified file IS safely reclaimed; replaced FileId stays untouched.
                clock.Now += ArchiveEntryCache.Retention + TimeSpan.FromTicks(1);
                cache.Sweep();
                Check(!File.Exists(modifiedPath) && !Directory.Exists(modifiedRoot),
                    "expired own modified cache file/session root must be safely reclaimed");
                Check(File.ReadAllText(foreignPath) == "outside-content",
                    "replaced FileId must NEVER be deleted even after expiry");

                // 5. Create an unexpired modified lease right before host exit to verify cross-restart deferredDiskExpiry.
                var unexpiredBeforeRestart = cache.Create(Guid.NewGuid(), Guid.NewGuid(), 1);
                restartUnexpiredRoot = unexpiredBeforeRestart.Root;
                restartUnexpiredPath = Path.Combine(unexpiredBeforeRestart.Root, "files", "restart-edited.bin");
                File.WriteAllBytes(restartUnexpiredPath, payload);
                unexpiredBeforeRestart.Seal(restartUnexpiredPath);
                payload[1] ^= 0xFF;
                File.WriteAllBytes(restartUnexpiredPath, payload);
                Check(!cache.Release(unexpiredBeforeRestart.Id), "unexpired pre-restart modified lease stays preserved");
            } finally {
                // External app closes the locked file AFTER the previous host process exited (cache disposed).
                externalLocker?.Dispose();
            }

            // 6. Restart sweep reclaims the previously busy lease AND avoids re-reading unexpired modified disk lease until expiry.
            using (var restarted = ArchiveEntryCache.ForOwnedTestCache(root, clock)) {
                await restarted.StartupCleanup;
                for (var sweep = 0; sweep < 4; sweep++) restarted.Sweep();
                Check(!File.Exists(busyPath) && !Directory.Exists(busyRoot),
                    "unlocked lease deferred by busy retry limit must reclaim on restart sweep");
                Check(File.ReadAllText(foreignPath) == "outside-content",
                    "restart sweep must still refuse foreign FileId");
                Check(File.Exists(restartUnexpiredPath), "unexpired modified lease must survive restart sweep before expiry");

                var countsAfterInitialRestartSweep = restarted.RetirementForFixture;
                for (var sweep = 0; sweep < 20; sweep++) restarted.Sweep();
                Check(restarted.RetirementForFixture == countsAfterInitialRestartSweep,
                    $"restarted cache re-opened/re-hashed unexpired modified disk lease: before={countsAfterInitialRestartSweep} after={restarted.RetirementForFixture}");

                // Advance past Retention again: restarted disk sweep now reclaims the expired modified lease.
                clock.Now += ArchiveEntryCache.Retention + TimeSpan.FromTicks(1);
                for (var sweep = 0; sweep < 4; sweep++) restarted.Sweep();
                Check(!File.Exists(restartUnexpiredPath) && !Directory.Exists(restartUnexpiredRoot),
                    "expired modified disk lease must reclaim on restarted sweep after expiry");
                Check(File.ReadAllText(foreignPath) == "outside-content",
                    "foreign FileId must still remain untouched after expiry");
            }
        } finally {
            foreach (var f in Directory.GetFiles(root, "*", SearchOption.AllDirectories))
                File.SetAttributes(f, FileAttributes.Normal);
            Directory.Delete(root, true);
        }
    }
}
