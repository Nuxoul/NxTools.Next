# Desktop management edge baskets

## Goal
Add 桌面管理 under 其他工具 so users can clear the desktop by physically collecting shortcuts, ordinary files and complete folders into named, movable screen-edge drawers called 收纳筐.

## Background
The user explicitly selected actual movement of desktop originals, not duplicate launcher references, and direct dragging of the name tab rather than fixed placement. Ordinary files and folders are required alongside software shortcuts. Existing Other Tools, auxiliary windows, Shell open/icons and native drag infrastructure provide reusable foundations; the source-backed findings and current gaps are in research/reference-and-boundaries.md.

## Requirements
- **R1 — Entry and baskets:** Provide one Other Tools tile with separate enable and management actions. Create, rename and manage multiple named baskets; directory access stays available when the feature is disabled.
- **R2 — Four-edge presentation:** A collapsed basket shows only its name tab at the left/right/top/bottom work-area edge. Expand toward the screen interior. The collapsed input region covers only the visible tab, not a transparent panel.
- **R3 — Expand/retract:** Hover or click expands; leaving the combined tab/panel retracts after a short delay. Returning cancels retract. Dragging, a menu, active file work or an explicit pin keeps the relevant drawer open. Hover/drag-over alone must not steal foreground focus.
- **R4 — Movable labels:** Drag a tab along an edge, to another edge or onto another display, then snap and save its final placement. A completed/cancelled drag must not also fire a click. Support negative desktop coordinates and mixed DPI/work areas. A missing preferred display uses a temporary primary-display fallback without replacing its saved binding; reconnect restores that binding unless the user explicitly repositions the tab.
- **R5 — True collection:** Drop a desktop/Explorer item into a basket to physically move it into the basket directory. Source items disappear only as the actual move completes; merely receiving a drag offer is not success.
- **R6 — Supported content:** Support ordinary shortcuts, files, multi-item selections and folders with their complete contents. Moving a shortcut moves the shortcut file, never its resolved installation target.
- **R7 — Open, order and transfer:** Open shortcuts/files/folders through normal Windows actions. Reorder tiles within a basket, transfer items between baskets, and move them back to the actual Desktop or another filesystem folder. Native drag-out prefers Move; an explicit Shell Copy operation preserves the source.
- **R8 — Durable ownership:** Keep content when a drawer closes, the feature is disabled, NxTools exits, settings are reset or the software is uninstalled. Expose the real content directory. Removing a nonempty basket requires an explicit move-back or keep-directory choice; it cannot silently delete its contents.
- **R9 — Normal file-operation results:** Handle cross-volume movement, name conflicts, permission/in-use/storage failures, progress and cancellation. Replacement requires user choice. Preserve successful members at destination and untouched members at source; report partial folders/batches honestly instead of claiming rollback or deleting successful results.
- **R10 — Persistence:** Restore basket names, directories, placements and ordered content after restart. Reconcile listing/order with actual direct directory children rather than a detached icon database; expose read failures distinctly from empty state.
- **R11 — Integration:** Preserve existing tools and download drag behavior. File operations and gestures must not block ordinary platform commands or reenter a leased GPUI owner. Show empty/busy/error/partial states and provide normal management keyboard actions and focus return.

## Selected first-version behavior
- Default content root: the resolved Windows Documents directory's `NxTools\Baskets` subdirectory, independent of installation, software data and cache. Use an owned destination picker if Documents is unavailable. Content remains accessible as ordinary files without a running NxTools process.
- New tabs start on the cursor display's right edge at a free position; users can immediately drag them elsewhere. Use readable horizontal name tabs on all four edges. Names may be ellipsized with the full name available on hover.
- Initial interaction defaults:250ms hover, immediate click,400ms leave; one transient unpinned drawer at a time, with optional pinned drawers. Respect the system's reduced-motion preference.
- Refresh directory contents on expansion, completed file work/drag and explicit Refresh. Live external filesystem watching is deferred.
- Current GPUI external drop reports a Copy cursor/transport receipt and activates the application on deliberate release. Display 移入 at the target and execute a real application-owned move afterward. Hover/drag-over remains passive. This does not authorize keeping a desktop copy as a fallback.
- Filesystem paths change when ordinary files/folders move; external references are not rewritten. A standalone executable's dependencies do not automatically follow it.

## Acceptance criteria
| Criterion | Requirement mapping | Observable outcome |
| --- | --- | --- |
| **AC1** | R1, R10 | Create two named baskets, add content, change order and restart. Names, directories, distinct tab placements and actual surviving content are restored; other settings remain unchanged. |
| **AC2** | R2, R3 | On all four edges, show only the name tab when collapsed, expand on hover/click toward the interior and leave the rest of the desktop clickable. A shared monitor edge does not expose the hidden panel on the adjacent display. |
| **AC3** | R4 | Drag a tab along its edge, to each other edge and to displays left/above/right/below the primary with different DPI. Release saves position without a click; cancel restores it. Unplugging the preferred display leaves a reachable primary fallback; reconnect restores the preferred anchor. |
| **AC4** | R5, R6 | Collect a shortcut, a plain file, multiple selected files and a nonempty folder. Verify actual source/destination entries and folder contents; no application-installation target is moved. |
| **AC5** | R7, R10 | Open each supported kind, reorder without filesystem movement, move back out and transfer to another basket. Default native move-out removes source items; explicit Copy retains them. No stale or duplicate projected item remains after refresh. |
| **AC6** | R3, R9 | Hold files over a collapsed tab, expand within the same offer and drop once. Menu/drag/file work inhibits retract. Repeated completion and old timers cannot submit a second move or reveal a removed basket. |
| **AC7** | R8 | Close/disable/restart and preserve contents. Open the directory while disabled. Remove an empty basket; cancel nonempty removal; restore nonempty content with a collision or retain its directory. None silently deletes content. |
| **AC8** | R9 | Exercise same-volume and actual cross-volume moves, a conflict, an occupied source, permission/storage failure and cancellation after one commit. Per-item results match real files, partial folders remain accessible at both locations, and Cancel does not release a still-running native slot. |
| **AC9** | R2, R4, R11 | Verify mixed DPI/work-area changes, bottom-taskbar avoidance, passive hover foreground HWND, normal management keyboard/focus return, bounded operation progress and responsiveness of later platform commands during a native drag/move. |
| **AC10** | R8, R10, R11 | External directory changes appear on Refresh/reopen; unreadable storage is not shown as empty. Software-data relocation and default uninstall cleanup do not enroll/delete the independent basket content. Existing download drag remains Copy. |

## Out of scope
- Replacing Explorer, globally hiding/rearranging desktop icons, or providing a full file-manager/editor/search feature set.
- Moving virtual Shell icons such as 此电脑/回收站 or virtual-file offers without actual filesystem paths.
- Relocating installed application dependencies, repairing external references, cloud synchronization or continuous external directory watching.
- Framework/editor upgrades or new vendor patches, unrelated feature changes, Release packaging, installation or real service/registry operations.

## Technical notes and planning status
The user approved implementation of the final plan and explicitly emphasized multi-display users. design.md records architecture, native ownership and selected defaults; implement.md fixes phase names/order, regression entry and verification. Both context manifests contain real spec/research documents.

No blocking product-scope question remains. Phase A experiments cover IFileOperation partial/cancel results, outgoing Move feedback, an external offer across tab expansion and native tab-move completion. These retain the requirements above; a capability failure requires a specific design amendment rather than silent behavior reduction. Compiled/native/visual acceptance is recorded as execution progresses.

## Creation and paged-layout requirements
- Successful explicit creation also enables desktop presentation and publishes the new named edge tab. A failed save preserves the prior enabled state and content; a management row alone is not creation success at the presentation boundary.
- Each basket exposes editable panel width/height in logical pixels and a columns-by-rows item layout. New and existing baskets use the same durable draft/Save/Cancel path. Monitor work areas still clamp actual native geometry without rewriting saved intent.
- One page holds the configured rows × columns. Full pages continue horizontally; the mouse wheel and explicit page controls select previous/next pages with a short horizontal content transition, like a phone home screen. Reduced motion changes page immediately.
- Page changes retain selection/path identity and the original Shell/OLE/drop owners. Keyboard navigation can reveal another page. Empty/error/busy feedback and the page controls stay reachable in the panel; page rendering/icon requests are bounded to the current transition.
- Acceptance: create from default disabled state and observe the real named tab/show lifecycle; edit/reload width/height/rows/columns; wheel across full/partial pages and bounds; move/reorder/drop on a later page without duplicate operations; disable/topology changes cannot revive old transitions.
