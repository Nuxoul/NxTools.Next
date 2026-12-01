# Desktop management source evidence

## Evidence level
Source review for the desktop-management plan. No product launch, build, native gesture, file movement, installer or service operation was performed. The Windows experiments in implement.md remain implementation-stage work. Existing unrelated working-tree changes are outside this task.

## Product decisions
- The feature belongs under 其他工具 and is named 桌面管理; each named drawer is a 收纳筐.
- Tabs support all four edges, hover/click expansion and direct dragging to change placement.
- Desktop originals must physically move into the basket, not remain alongside a second launcher reference.
- Shortcuts, ordinary files and complete folders are in scope.
- The user authorized planning artifacts. Product implementation requires approval of the final planning summary.

## Existing Next sources
| Evidence | Confirmed fact | Design consequence |
| --- | --- | --- |
| `repo:rust/apps/nxtools-desktop/src/main_window/tools_page.rs#render_tools`, lines136,250 | Other Tools uses180x160 ListItem-based entries arranged with flex-wrap; Configure is separate from enable. | Add one tool tile, not a new top-level module or prose catalog. |
| `repo:rust/apps/nxtools-desktop/src/tools/floating_assistant/application.rs#open_surface`, line386 | Hidden, non-focusing popup construction retains one surface; Prepare/Update/Show and pending phases control reveal. | Reuse the lifecycle pattern, not its single-ball controller. |
| Same file, lines700,754 | Enter/leave controls edge_hidden; snap uses all four work-area edges with DPI conversion. | Keep logical placement Rust-owned; replace offscreen hiding with a real tab-size client. |
| `repo:csharp/NxTools.PlatformHost/Windows/FloatingAssistantCoordinator.cs#Prepare`, line293 | Windows styles, effective monitor DPI, client readback, ShowWindow(SW_SHOWNA), and input policy are native-owned. | Add multi-basket geometry ownership without reusing its single lease or image staging. |
| `repo:csharp/NxTools.PlatformHost/Windows/FloatingAssistantInputSurface.cs`, lines30,100 | The assistant has its own C# input HWND with an elliptical region covering the ball. | It is not a suitable transparent input overlay for ordinary GPUI drawer controls. |
| `repo:rust/apps/nxtools-desktop/src/quick_launch/actions.rs#platform_command_for_action`, line834 | Typed Shell open/launch commands already represent ordinary and packaged-app activation. | Open the collected file/shortcut through existing Shell ownership; do not resolve .lnk and move its target. |
| `repo:csharp/NxTools.PlatformHost/Windows/ShellIconExtractor.cs`, lines238,349 | Native Shell icon extraction already exists. | Reuse resolution-aware extraction/cache rather than adding a second extractor. |
| `repo:rust/crates/nxtools-core/src/lib.rs#AppConfig::update_section`, lines1748,1804 | Settings lock, reread and merge their own section. | Add basket metadata to a dedicated Core section; no new database. |
| `repo:rust/crates/nxtools-core/src/paths.rs#AppPaths`, lines23,59 | Software config/data can relocate, while runtime cache remains separate. | Basket content needs an independent persistent user directory. |
| `repo:rust/apps/nxtools-desktop/src/data_directory.rs#DataMigration::execute`, lines42,64,106,130 | Software-data migration recursively copies data, retains source on success, and deletes its destination on failure; only selected existing paths are rebased. | Do not place real collected user content under data_dir and accidentally enroll it in that migration. |
| `repo:installer/nxtools-next.iss#InitializeUninstall`, line441; `repo:installer/uninstall-cleanup.ps1`, lines277,439 | Uninstall defaults to personal-data removal, but cleanup deletes known owned categories, not the entire DataRoot; upgrade/repair skip this cleanup. | Do not claim existing cleanup deletes every new data directory. Explicitly retain independent basket content and distinguish it from removable settings. |
| `repo:rust/apps/nxtools-desktop/src/ui/motion.rs`, lines40,68 | Shared reduced-motion policy and short transition durations exist. | Animate GPUI content only; no per-frame IPC/native movement and no idle animation. |
| `repo:csharp/NxTools.PlatformHost/Windows/WindowsPlatformAdapter.NativeMethods.cs#GetCursorLocation`, lines1252,1268 | CursorMonitorSnapshot.display_id currently contains an HMONITOR value; GetDisplayIndex enumerates session order. | Neither value is a persistent display identity. Add a native device-name fact for placement restore; do not hash monitors. |
| Same file, line1235; `repo:rust/apps/nxtools-desktop/src/ui/popup_surface.rs`, line20 | BeginWindowMove posts native system movement; GPUI has public window-bounds observation. | Acceptance is not gesture completion. Observe actual drag completion and request final native geometry before snapping/saving. |

## Actual OLE seams
### Incoming files
- `repo:vendor/gpui-pre-windows-0312/src/window.rs`, lines1215–1343: the released Windows handler already registers/receives CF_HDROP. DragEnter snapshots ExternalPaths; DragOver emits Pending; Drop emits Submit. It advertises COPY at each stage, regardless of application-level file work.
- `repo:vendor/gpui-pre-0312/src/window.rs`, lines5931–5978: Enter/Pending become ordinary drag/mouse events; Submit calls cx.activate(true) and emits MouseUp. Therefore hover can remain passive, but a deliberate external drop can activate the application. Do not promise passive drop behavior without a separate approved framework change.
- `repo:rust/apps/nxtools-desktop/src/tools/markdown_reader/mod.rs`, line902: existing production on_drop<ExternalPaths> copies path values then defers application updates. Use this public presentation seam, including on_drag_move<ExternalPaths> for drag-over expansion, rather than installing a second receiver on top of controls.
- `repo:csharp/NxTools.PlatformHost/Windows/FloatingAssistantDropTarget.cs`, lines45–94,155–182: the separate assistant receiver is also COPY-only and snapshots paths, not file contents. Its32-path cap is an assistant contract, not a new basket requirement.
- For baskets, the source OLE COPY receipt is only transport acknowledgment. A later application-owned Shell move physically collects the original. Never return/pretend a native MOVE completion before that move, and never ask the source to delete again after the application has moved it. The current upstream COPY cursor is a known presentation limitation; the target must explicitly say 移入 before release. No vendor patch is authorized by this plan.

### Outgoing files
- `repo:docs/reference-code/download.md`, lines1140–1173 records ABDM and legacy NxTools references: one native OLE loop, actual GPUI source HWND, capture release, still-pressed verification and a dedicated STA outside the command reader.
- Current chain: `repo:rust/apps/nxtools-desktop/src/downloads/task_window.rs`, line450 -> `repo:rust/apps/nxtools-desktop/src/downloads/artifact_actions.rs`, line448 -> `repo:rust/crates/nxtools-protocol/src/lib.rs`, line1167 -> `repo:csharp/NxTools.PlatformHost/Protocol/PlatformCommandSequenceDispatcher.cs`, lines84–107 -> `repo:csharp/NxTools.PlatformHost/Windows/NativeFileDragCoordinator.cs` -> `repo:csharp/NxTools.PlatformHost/Windows/NativeFileDragService.cs#TryDragFile`.
- Coordinator lines32–170 retain one active STA; lines205–238 reject directories through File.Exists and return status/drop_effect. The native error code must also survive the new basket route.
- Service lines46–188 uses File.Exists, allowed COPY and a captured-pointer handoff. Lines684–705 advertise preferred COPY. Lines721–750 can internally encode a vector of CF_HDROP paths; lines783–787 do not implement performed-effect SetData feedback. Running OLE is not currently interrupted by the original command token; Esc/release ends its DropSource loop at lines474–488.
- Basket move-out requires directory/multi-path support and a preferred MOVE policy, while preserving existing download COPY behavior. Effect/status alone is not filesystem authority; a target may copy, cancel or move partially. Rescan and actual Shell outcomes govern projection. Do not delete source paths merely because a drag returned MOVE.
- Same-basket reorder and cross-basket collection must share this native gesture. Do not first start GPUI on_drag and then hand it to a second OLE loop.

## Native file-operation ownership
No general user-file move implementation was found in the searched PlatformHost source. Existing File.Move/Directory.Move calls publish configuration, updates or generated artifacts and are not reusable file-manager behavior.

New Shell move implementation should use IFileOperation with its progress sink on one operation STA. Reuse identity/admission/cancellation patterns, not archive business commands:
- `repo:csharp/NxTools.PlatformHost/Protocol/RawNumberedJoinSession.cs`, lines19–118: install operation/session before work, precise cancellation, retain slot until the actual worker exits.
- `repo:csharp/NxTools.PlatformHost/Windows/BoundedStaOperationRunner.cs`, lines37–90,137–173: bounded workers; logical timeout is not physical completion.
- `repo:csharp/NxTools.PlatformHost/Windows/Archive/ArchiveVirtualDragSession.cs`, lines248–300: coalesced progress and separate terminal semantics.

IFileOperation results, cross-volume partial folders, conflict UI ownership, safe cancellation, outgoing effect feedback and collapse/expand continuity within one external offer are technical experiments in Phase A. They do not change the required move behavior or authorize a copy-only fallback.

## Legacy reference
Read `repo:docs/reference-code/assistant.md` before the recorded legacy source in `D:\Code\NxTools`.

Verified legacy entries:
- `Views\MainWindow.axaml.cs:419–430,2229–2274`: event hookup, saved-enabled show, one retained window, Show/reuse and actual Close on disable.
- `Views\FloatingAssistantWindow.axaml:1–31` and `.axaml.cs:55–167,1153–1196`: transparent passive Window construction, Opened/Closed timers, Get/SetWindowLongPtrW and SetWindowPos(NOACTIVATE). Avalonia inherited Show internals are not available; do not infer a pre-first-show native barrier.
- `.axaml.cs:281–315,444–538,1048–1150,1249–1256`: captured drag, click threshold, work-area snap to four sides, leave-to-hide/enter-to-reveal, device-pixel window size and an8px remainder. Screen selection is window screen with primary fallback, not a durable topology controller. Moving outside one display can expose the remainder on an adjacent display.
- `Views\FloatingHoverPanelWindow.cs:70–183,337–364` and assistant `.axaml.cs:540–686`: auxiliary favorites popup, not a self-contained edge application drawer; its file activation is not a general application launcher.
- `ViewModels\MainWindowImageViewModel.cs:715–744`: existing module routing. No independent desktop-organizer module was found in the reviewed entries/search scope.

Preserve passive hover, actual working-area/DPI geometry, drag-versus-click separation and timer cleanup. Do not copy the locked-pointer click defect or the offscreen8px hiding algorithm. New facts above must be promoted to a feature reference note before migrated production interaction changes.
