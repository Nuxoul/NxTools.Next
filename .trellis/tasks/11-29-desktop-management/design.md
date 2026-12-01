# Desktop management design

## Goal and owning module
Implement the PRD as one deep DesktopManagement module: callers submit basket, placement and file intents; the module hides directory reconciliation, gesture state and native operation ordering. Its two concrete adapters are the Windows implementation and controlled filesystem/gesture fixtures at the same seam. Keep ordinary data/layout decisions in Rust, GPUI rendering in the view, and Windows API work in PlatformHost.

Source facts and legacy provenance are recorded in research/reference-and-boundaries.md. The required interaction is a real move, not an application catalog or an Explorer desktop-icon overlay.

## Storage and metadata
- Resolve the Windows known Documents directory through the existing platform/library capability; the default content root is `Documents\NxTools\Baskets`. Show the resolved path and an Open Directory action. If Documents is unavailable, ask for an existing writable destination through the current owned directory picker; never fall back to cache or installation storage.
- Create a basket directory lazily when its creation is accepted. Give it a readable unique directory name at creation. Its independent basket ID is a UUID, not a hash. Store its actual absolute directory path; subsequent display-name edits do not implicitly relocate user files.
- Basket content is ordinary user-owned content, independent of AppPaths.data_dir/config_dir/cache_dir and extension storage. Closing, disabling, uninstalling application/settings or relocating software data must not delete, copy or move it. The current uninstaller already deletes known categories rather than the entire DataRoot; no installer feature change is required to retain this external content.
- Add a dedicated Core config section with feature enabled state and basket records: ID, display name, directory, persistent display-device name, edge, normalized along-edge position, panel extent and ordered direct-child names. Do not persist HMONITOR values, transient HWNDs, pending operations or native gestures.
- Config writes use the original locked reread/merge/sync/rename path on a blocking worker. The feature is disabled by default. Settings commit precedes applying a new enabled state; a save failure is visible and does not overwrite other sections.
- Enumerate only direct directory children on a bounded background worker, never recursively enumerate folder contents for tiles. Incremental batches feed the viewport; one read failure is an error, not an empty basket. Known order is intersected with actual entries and newly discovered entries append deterministically. No checksums or duplicate content database.
- Refresh on expansion, native operation/drag completion, and explicit Refresh. Visible listing snapshots are generation-scoped. Continuous external filesystem watching is not required for this version; external changes while open appear on Refresh/reopen. Content already changed on disk remains authoritative even if a config/order save fails.

## Public interface and proposed placement
Names below are proposed new modules, not claims that the files already exist.

| Owner | Proposed location | Small interface / responsibility |
| --- | --- | --- |
| Core | `rust/crates/nxtools-core/src/desktop_management.rs` plus existing AppConfig section hooks | Typed metadata, normalization, section-specific changed-field persistence. |
| Desktop | `rust/apps/nxtools-desktop/src/tools/desktop_management/` | `dispatch(intent)` for create/rename/remove/open/move/order/placement; owns current snapshots, operation IDs and retained drawer entities. Private files follow real model/placement/operations/view seams. |
| Other Tools | Existing tools_page plus a desktop_management settings/management view | Tile enable intent and separate Manage action; no persistence or Windows calls in the tile. |
| Protocol | `rust/crates/nxtools-protocol/src/desktop_management.rs` plus existing PlatformCommand/Event | Typed native session, move/progress/result and display/gesture facts. Reuse existing command correlation and framing. |
| PlatformHost | `csharp/NxTools.PlatformHost/Windows/DesktopManagement/` and the existing file-drag coordinator/service | Windows display facts, applied drawer geometry, one Shell move worker, cancellation/results and outgoing gesture policy. |

No new general plugin runtime, database, migration framework, global input hook or package dependency is proposed. Promote the verified legacy/native findings into the reference-code feature index before changing migrated production interactions.

## Native move transaction
1. Rust freezes the source path vector, destination directory, operation ID and current basket generations. Files/shortcuts remain paths; folders remain root paths, not expanded IPC manifests. Reject moving a folder into itself/its descendant and same-location moves; these are reachable normal file-manager operations.
2. Admit one active Shell move batch for the feature. Show busy before dispatch; reject another overlapping file move visibly rather than replaying it later. The original protocol frame budget still applies; an unaccepted oversized request performs no movement.
3. PlatformHost installs the operation identity before starting IFileOperation with a progress sink on one dedicated operation STA. The command reader, EventWindow, incoming GPUI drop owner and outgoing OLE STA remain independent. A cross-volume move uses Windows Shell semantics, not an ad hoc copy/delete loop.
4. Bind native conflict/permission dialogs to the authenticated initiating drawer or manager HWND. Use Shell's normal conflict choices; replacement requires an explicit user choice. A vanished owner prevents new prompts/work; cancellation requests stop remaining work without claiming prior commits were rolled back.
5. Return accepted/start, coalesced progress and exactly one actual terminal batch with per-item moved/skipped/cancelled/failed/partial outcomes, final destination paths and HRESULT/Win32 details. Aggregate folder progress may start with unknown totals; do not invent percentages or recursively pre-count in the UI.
6. Rust rescans affected directories after actual completion. Completed members remain at destination, untouched members remain at source. A partially moved folder can exist at both locations; preserve both and explain the partial outcome. Do not remove a source tile at admission or delete destination content to simulate rollback.
7. Cancel, disconnect, close and timeout retire UI eligibility but do not free a busy native slot until the underlying Shell call exits. Active moves are not replayed on reconnection. Next startup reads actual directory contents, without a new recovery ledger.

## One gesture for item drag, reorder and move-out
- Pointer down records a click candidate and selection. Crossing the drag threshold in a still-pressed GPUI pointer callback directly enqueues the native drag command with the real source HWND; a release before this launches no OLE work. A drag can never also open the item.
- Extend the existing native file-drag request/implementation to carry a path vector and an explicit purpose/effect policy. Mechanically update original download callers to their current single-file COPY policy. Basket sources accept directories and prefer MOVE, allowing ordinary explicit Shell copy negotiation rather than deleting data behind a Copy result. No legacy compatibility wrapper or second DoDragDrop owner.
- Reuse native capture release, still-pressed validation and the one bounded OLE STA. Carry native exit status, actual effect and native error code. Add performed-effect feedback only as required by the controlled Shell experiment; never infer that the source must now delete paths.
- On native drag completion, rescan the source directory. The external target owns actual file movement/copying; a returned effect alone never authorizes a second deletion. Default Explorer move-out must remove source entries; explicit Copy keeps them.
- While an own basket drag is active, its frozen operation/paths identify same-basket reorder and cross-basket transfer. The target's ordinary ExternalPaths offer is matched against that current gesture, not arbitrary stale cached paths. A same-basket drop only changes order; a different basket submits exactly one move. Duplicate native/UI completion only refreshes the same operation.
- Never start GPUI on_drag and then convert it into OLE. All three destinations share the original native item gesture; internal metadata ordering is its in-app outcome.

## Incoming desktop/Explorer drops
Use the existing public GPUI `ExternalPaths`, `on_drag_move<ExternalPaths>` and `on_drop<ExternalPaths>` path on the actual renderer. It already owns IDropTarget. Do not cover official controls with the assistant's elliptical receiver or install a competing native receiver.

Drag-over a collapsed tab arms expansion and holds it open. Drop snapshots paths and defers one move intent to a later application turn. The released Windows backend reports COPY to the source: this is transport admission, not copied file content. The application then physically moves the originals through the move transaction above, with no source-side delete request. Display an explicit 移入 <筐名> target during drag-over; the upstream COPY cursor is a known version limitation, not a claim of native MOVE negotiation.

A deliberate upstream FileDrop Submit activates the application. Hover/drag-over expansion must not activate it; Shell prompts and explicit editing/drop actions may activate their owner. Phase A must verify a real offer survives tab-to-panel geometry changes and can cross two basket windows. Failure stops that integration for a specific design amendment; it does not authorize vendor changes or replacing true moves with copies.

## Drawer geometry and lifecycle
- One retained GPUI Root/window per enabled basket; manager remains a normal activating window. First show: create hidden -> native passive/tool-window policy and material preparation -> final device-pixel bounds/readback -> current viewport frame -> reveal. Reuse surfaces in place. Disconnect/disable hides current surfaces without touching content.
- Collapsed client/hit area equals the visible name tab. Expanded client equals the panel and its attached tab, wholly inside the selected monitor work area. Do not slide the native window mostly offscreen; adjacent-display seams are valid docking edges without showing the rest of the panel on the neighbor.
- Persist a native display device name and normalized position along its usable edge, not process-local monitor handles or an enumeration index. C# supplies current work area/DPI/device facts; Rust calculates anchor/size/collision policy, including negative screen coordinates. A missing preferred display uses a temporary primary fallback without changing the saved binding; restore it on reconnect unless the user explicitly repositions the tab. Re-clamp for work-area/DPI changes, with each display's scale applied exactly once. This is a placement identity, not monitor hardware fingerprinting.
- Use deterministic nearest-free placement for labels on the same edge; while edge length is exhausted, preserve user placement and keep manager actions reachable rather than hiding inaccessible tabs. Long names are ellipsized with a full-name Tooltip. Creation uses the cursor display/right edge/nearest free center slot; this is an initial position, not a lock.
- The tab is a draggable official Button. A native window-move gesture handles free movement; observe actual held/released/capture facts and final native geometry, then Rust snaps to the nearest work-area edge and saves once. Command acceptance and a quiet bounds timer are not proof the drag ended. Do not persist each pointer sample or log movement. Escape/capture loss ends without a click and restores the last committed anchor on cancellation.
- Reuse public GPUI window-bounds observation for live view refresh; C# remains the native apply/readback owner. Window-move observation runs only for the active gesture; no new permanent global hook. Item OLE drag and tab reposition are distinct gestures with one owner each.

## Expand/retract state
Private state: `Collapsed -> ExpandArmed -> Expanded -> RetractArmed -> Collapsed`, with TabDragging, NativeItemDrag, MenuOpen and pinned state inhibiting retract. Hover default250ms; leave default400ms; click expands immediately. These are initial internal UX defaults, not new settings pages. Returning to tab/panel cancels the pending retract. Generation changes invalidate old timers; deferred callbacks never recreate a removed basket.

Only one transient unpinned drawer expands at a time; pinned drawers can remain visible. At rest there is no animation clock. Expand applies the final native panel rectangle once then animates GPUI content; collapse completes content transition before applying the tab rectangle once. Respect shared reduced motion; no per-frame cross-process SetWindowPos. Input/content bounds and focus are part of the native acceptance gate, not inferred from opacity.

Escape retracts an explicitly focused transient drawer; ordinary passive hover must not register a global Escape hook. The manager can explicitly open/focus a drawer for keyboard use, and closing that interaction returns focus to its origin. Renaming/creation use the manager's normal activating form rather than requiring typing into a passive hover tab.

## Official component selection
Current exact Kit/Base/Component0.10.0, default pre0.3.12. The requested shape is a catalog tile, then independent screen-edge tabs with an icon/name grid inside a drawer, not a DataTable or an in-window Sheet. No current public desktop-edge drawer compound was found in the inspected table; custom native geometry is confined to this surface, while ordinary controls remain official.

| Surface | Released public composition / source | Visible variant and size | Parent adaptation |
| --- | --- | --- | --- |
| Other Tools entry | `list::ListItem::new`, `label::Label`, Icon, existing feature enable owner | Existing180x160tile; Manage Button Small outline | Flex-wrap arranges tiles; action stops bubbling into enable. |
| Management | Existing FeatureSettingsWindow shell, Form/Field, ListItem, Input/InputState and Select where needed | Existing460x320management client with scroll body; Medium outlined create/open actions, Small row actions | Keep actions out of Toolbar.child; toolbar content slots may host actual outlined Buttons. |
| Create/rename | Official Dialog content/footer/action/close plus Form/Field/Input | Default32DIP input and Medium actions; explicit Save/Cancel | One existing Root/Dialog focus owner, deferred submit. |
| Edge name tab | `button::Button::new(...).label(...).outline().with_size(Size::Medium)` | Readable horizontal label on all four edges; released32DIP height, width clamped to available work area | No Toolbar parent; no repainting a fake Button or forced tiny8px reveal. |
| Drawer items | `list::ListItem::{new,accessibility_label,on_click,on_mouse_down}` with Shell image/Label children | Icon/name cells; official selected/disabled treatment, scroll viewport | GPUI wrap/grid only arranges cells; original native drag is sole drag owner. |
| Drawer commands/state | Button, Toggle for pin, PopupMenu, Empty, Alert, existing Notification ingress | Small outlined ordinary actions; official empty/error/busy states | No duplicate notification clock; required operation errors remain reachable. |

Verified current sources: `vendor/gpui-component-0100/src/list/list_item.rs:27–137`, `button/button.rs:250,343,382,466,591–599`, `sizing.rs:6–13,190–215`. Button's toolbar preparation still forces ghost+compact; explicit size does not undo it. Exact Dialog/Form/shell composition and gesture hit bounds are to be rechecked immediately before UI edits under the component-selection contract.

## Basket deletion and content access
Delete-empty removes its empty directory and metadata. For a nonempty basket offer two explicit choices: move contents back to the user's actual Desktop through the same Shell move transaction, then remove the basket only if empty; or remove the basket from the UI while retaining its directory and clearly showing the path. Cancel changes nothing. A partial restore keeps the basket registered and all surviving content reachable. Never recursively delete collected content as part of removing a basket, disabling, config reset or uninstall cleanup.

Open Directory is always available in management, including when collection is disabled. Reusing an existing content directory for a new basket is an explicit association, not an automatic restore/migration framework. The actual Desktop destination must use Windows known-folder resolution, including relocated/OneDrive desktops; public Desktop items may require normal Shell permission handling.

## Diagnostics
Define production events before admitting operations: `desktop_management.intent.accepted`, `move.started`, `move.progress`, `move.completed`, `move.cancelled`, `move.failed`, `drawer.prepared`, `drawer.visibility_changed`, `placement.completed`, `drag.started`, `drag.completed` and `native.disconnected`. Use one correlation ID through Rust/IPC/C# plus session/basket/operation/generation identifiers, item counts, fixed outcome/stage, elapsed time and owning native error codes.

Coalesce progress to at most one latest update per100ms plus terminal; logs use meaningful state/milestones, not those ticks. Never log file names/paths, file contents, clipboard payloads or credentials. No per-pointer, animation-frame or polling logs. Diagnostics remain bounded/non-blocking and cannot change operation results.

## Limitations and implementation-stage evidence
- Moving ordinary files changes their paths; external references are not rewritten. Moving a standalone executable does not relocate its dependent files; collect a shortcut or its complete portable-app folder as appropriate.
- Virtual Shell icons and virtual-file offers without a real filesystem path are not file/folder move inputs. Normal Shell handling of accessible real files, including their metadata, remains native-owned.
- The upstream incoming COPY cursor and explicit-drop activation described above are existing release behavior; no new framework patch is part of the plan.
- Safe fixtures can prove state, native effects and owned-window behavior. Actual Explorer gestures, mixed-DPI monitors, user visuals and installed/uninstall acceptance need their separately authorized checks. Implementation is approved; these acceptance levels remain separate.

## Named-tab creation and horizontal pages
- Explicit Create durably enables presentation with the new basket. Existing disabled baskets retain an explicit Show Tab action; merely opening management does not change enabled state. Native failure remains separate from saved configuration and stays visible/retryable.
- Keep panel_width/panel_height as logical size intent. Add one serde-default basket layout value with columns/rows(default3×2,each1–8), merged as one changed leaf. Layout edits use the original section transaction and do not change directory, order or display binding.
- Management uses the existing Root/Dialog/Form/Field and stable numeric InputState/official NumberInput controls for width,height,columns,rows. Medium32DIP numeric fields and Small outlined row actions remain outside Toolbar.child adaptation. Save publishes only the returned durable settings; Cancel/failure retains prior content and draft.
- Drawer content is a phone-style row-major icon page: configured columns across and rows down, followed by a fixed explicit page navigation/footer. The original official ListItem still owns selected/disabled/pointer behavior; layout only arranges it. Work-area constrained geometry may reduce effective rows/columns to maintain usable cells without changing saved layout intent.
- Wheel/PageUp/PageDown/page controls select a bounded page. Arrows/Home/End may reveal another page; Ctrl/Shift selection retains actual paths across pages. During a short directional content transition, render at most old+current page, with old cells passive; current page alone owns drop/open/drag. Shared reduced-motion skips spatial frames. Repeated input updates the current target without replaying a queue of transitions.
- The only native resize is the existing client-bounds owner for a size/state change. Page switching does not alter HWND geometry or display metadata. Enumeration remains direct-child/background; visible-page icon requests use the original bounded extractor.
- Appearance retains the approved theme tokens(base#18181b,raised#1f1f23,foreground#f4f4f5,secondary#a1a1aa,neutral action#bfc0c4),existing Sarasa family and official focus/selection grammar. The spatial cue is the horizontal page transition; no new palette, decorative cards or idle effects.
