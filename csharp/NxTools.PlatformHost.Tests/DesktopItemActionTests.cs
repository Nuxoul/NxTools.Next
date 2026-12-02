using System.Text.Json;
using System.Text.Json.Nodes;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;
using NxTools.PlatformHost.Windows.DesktopManagement;

namespace NxTools.PlatformHost.Tests;

internal static class DesktopItemActionTests
{
    internal static async Task RenameAndDeleteRoundtripAndAuth()
    {
        var root = Path.Combine(Path.GetTempPath(), $"nxtools-item-action-{Guid.NewGuid():N}");
        Directory.CreateDirectory(root);
        try
        {
            var fileA = Path.Combine(root, "alpha.txt");
            var fileB = Path.Combine(root, "beta.txt");
            var folder = Path.Combine(root, "sub-dir");
            File.WriteAllText(fileA, "hello");
            File.WriteAllText(fileB, "world");
            Directory.CreateDirectory(folder);
            File.WriteAllText(Path.Combine(folder, "nested.txt"), "inside");

            // Invalid name rejected by contract parser
            var badRename = Envelope("rename_item", new JsonObject
            {
                ["version"] = 1,
                ["operation_id"] = Guid.NewGuid().ToString(),
                ["source_window_handle"] = 71,
                ["source_process_id"] = 42,
                ["path"] = fileA,
                ["new_name"] = "bad/name.txt",
            });
            Check(DesktopManagementContract.Parse(badRename) is null, "Invalid filename passed wire parsing.");

            // Peer & owner validation enforced in session
            await using var coordinator = new DesktopMoveCoordinator((_, _, _) => throw new InvalidOperationException());
            var checkedOwner = 0;
            await using var session = new DesktopManagementSession(
                peerProcessId: 42,
                coordinator,
                NullPlatformLog.Instance,
                validateWindow: (_, _) => { checkedOwner++; return 0; });

            var wrongPeer = await session.Dispatch(Envelope("rename_item", new JsonObject
            {
                ["version"] = 1,
                ["operation_id"] = Guid.NewGuid().ToString(),
                ["source_window_handle"] = 71,
                ["source_process_id"] = 99,
                ["path"] = fileA,
                ["new_name"] = "renamed.txt",
            }));
            Check(!wrongPeer.Success && wrongPeer.Error == "desktop_management_peer_mismatch",
                "Mismatched peer PID reached rename execution.");
            Check(checkedOwner == 0, "Mismatched peer PID invoked window validation.");

            // Real rename success
            var renameId = Guid.NewGuid();
            var renamedResult = await session.Dispatch(Envelope("rename_item", new JsonObject
            {
                ["version"] = 1,
                ["operation_id"] = renameId.ToString(),
                ["source_window_handle"] = 71,
                ["source_process_id"] = 42,
                ["path"] = fileA,
                ["new_name"] = "gamma.txt",
            }));
            Check(renamedResult.Success && renamedResult.Data is not null, "Rename command failed transport.");
            using (var doc = JsonDocument.Parse(renamedResult.Data!))
            {
                Check(doc.RootElement.GetProperty("outcome").GetString() == "completed",
                    "Expected completed rename outcome.");
            }
            var renamedPath = Path.Combine(root, "gamma.txt");
            Check(!File.Exists(fileA) && File.Exists(renamedPath), "Renamed file did not move on disk.");

            // Collision returns already_exists without clobbering target
            var collision = await session.Dispatch(Envelope("rename_item", new JsonObject
            {
                ["version"] = 1,
                ["operation_id"] = Guid.NewGuid().ToString(),
                ["source_window_handle"] = 71,
                ["source_process_id"] = 42,
                ["path"] = renamedPath,
                ["new_name"] = "beta.txt",
            }));
            Check(collision.Success && collision.Data is not null, "Collision response failed transport.");
            using (var doc = JsonDocument.Parse(collision.Data!))
            {
                Check(doc.RootElement.GetProperty("outcome").GetString() == "already_exists",
                    "Expected already_exists outcome on collision.");
            }
            Check(File.Exists(renamedPath) && File.Exists(fileB), "Collision modified existing files.");

            // Delete file + non-empty directory (recycle: false in isolated fixture so user Recycle Bin stays untouched)
            var deleteId = Guid.NewGuid();
            var deleted = await session.Dispatch(Envelope("delete_items", new JsonObject
            {
                ["version"] = 1,
                ["operation_id"] = deleteId.ToString(),
                ["source_window_handle"] = 71,
                ["source_process_id"] = 42,
                ["paths"] = new JsonArray(renamedPath, folder),
                ["recycle"] = false,
            }));
            Check(deleted.Success && deleted.Data is not null, "Delete command failed transport.");
            using (var doc = JsonDocument.Parse(deleted.Data!))
            {
                Check(doc.RootElement.GetProperty("outcome").GetString() == "completed",
                    "Expected completed delete outcome.");
                Check(doc.RootElement.GetProperty("deleted_count").GetUInt32() == 2,
                    "Expected 2 deleted items.");
                Check(doc.RootElement.GetProperty("failed_count").GetUInt32() == 0,
                    "Expected 0 failed deletions.");
            }
            Check(!File.Exists(renamedPath) && !Directory.Exists(folder), "Deleted entries still exist on disk.");

            // Elevated shell target allowlist covers exe/lnk/bat/cmd/msi/msc and rejects plain text/dirs
            var sampleBat = Path.Combine(root, "tool.bat");
            File.WriteAllText(sampleBat, "@echo off");
            Check(ShellTarget.TryCreate(sampleBat, "run_elevated", out _, out _),
                "Expected .bat to be allowed for run_elevated.");
            Check(!ShellTarget.TryCreate(fileB, "run_elevated", out _, out _),
                "Expected .txt to be rejected for run_elevated.");
            Check(!ShellTarget.TryCreate(root, "run_elevated", out _, out _),
                "Expected directory to be rejected for run_elevated.");
        }
        finally
        {
            try { if (Directory.Exists(root)) Directory.Delete(root, recursive: true); }
            catch { }
        }
    }

    private static ProtocolEnvelope Envelope(string action, JsonObject data) =>
        ProtocolEnvelope.Create("platform_command", new JsonObject
        {
            ["command"] = "desktop_management",
            ["data"] = new JsonObject
            {
                ["action"] = action,
                ["data"] = data,
            },
        });

    private static void Check(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }
}
