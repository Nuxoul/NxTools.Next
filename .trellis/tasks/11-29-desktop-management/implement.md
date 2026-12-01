# Desktop management implementation plan

## Entry conditions
Implementation is approved, with explicit emphasis on multi-display users. The PRD defines observable behavior; design.md owns architecture and selected defaults; research/reference-and-boundaries.md contains the source review. Load applicable Core/Desktop/Protocol/PlatformHost specs through trellis-before-dev, refresh touched dirty files and exact released UI sources, and validate the curated context manifests before task.py start.

Long references are intentionally not injected whole. Before the relevant edits, read the required current component API index, download drag reference and PlatformHost native contracts using the exact topics/source anchors in research/reference-and-boundaries.md and owner indexes; do not rely on a truncated prefix as a complete review.
The following phase names and order are canonical. Stabilization stays in its current phase. Use only task-owned scratch fixtures; no real desktop files, product launch, installation, registry/service operations or Release packaging are authorized by this plan.

## Phase A — Native move and gesture proof
- [x] Promote the recorded legacy/native findings into a focused desktop-management reference note and catalog entry before migrated interaction changes. Recheck the recorded source when touched code has changed.
- [x] Define correlated diagnostics and the narrow typed move/gesture/session/result contracts, including per-item terminal outcomes and unknown progress. Add red-capable tests against the production native/controller seam before implementing it.
- [ ] Build the IFileOperation/progress-sink implementation on one bounded operation STA. Exercise scratch files, .lnk files as files, nonempty folders, same-volume moves, name conflicts, a held file and cancellation after at least one committed member. Cross-volume behavior requires two actual volumes with owned scratch roots; if unavailable, record NOT_RUN and keep that acceptance item open rather than simulating it as passed.
- [x] Verify actual per-item final paths/HRESULTs and partial folders; source/target state must match reported results. No checksum/content hashing is needed; compare fixture bytes and directory entries directly.
- [x] Extend the existing native file-drag owner for path vectors, directories and purpose-specific preferred MOVE. Keep download single-file COPY behavior and still-pressed/capture/reader responsiveness protected by regressions. Retain original native error codes and actual effect/status.
- [x] Verify the production native item data object through an owned COM receiving target: reorder receipt, deferred basket transfer, external Move/Copy, partial Move, cancel, reject and failure. No source delete follows returned effect. Direct COM callbacks do not establish system OLE HWND routing or physical gesture acceptance; the actual application route remains a Phase B regression.
- [x] Prove public GPUI ExternalPaths drag-over survives a tab-client expansion and transition between two owned GPUI windows. Record the upstream COPY cursor and deliberate-drop activation behavior. Never claim its receipt proves physical movement.
- [x] Prove a native tab-move completion can be observed and final device-pixel geometry read before snapping; no dependence on a GPUI release event swallowed by the native move loop.

Exit: executable fixtures prove the chosen interfaces and no double-delete/reentrant-owner path. Any failed native capability stops the affected hookup for a narrow design amendment; no copy-only functional fallback or unapproved vendor patch. Physical Explorer and real monitor behavior remain Phase D acceptance, not inferred from these fixtures.

## Phase B — Basket storage and collection loop
- [x] Add Core desktop-management metadata/defaults and section-specific persistence. Test reread/merge, corrupt/save-failure preservation and restart; no changes to unrelated fields.
- [x] Resolve independent Documents content root and actual Desktop via known folders; create/register directories only from explicit user actions. Show resolved paths and reuse the owned picker when necessary.
- [x] Add the DesktopManagement application module with bounded background enumeration, snapshot generations, order reconciliation and refresh after actual completion. No UI-thread filesystem calls or recursive tile enumeration.
- [x] Add the Other Tools tile and keyed management surface using the selected current official components. Enable and Manage have separate single activation owners; creation/rename/cancel preserve their draft and original Root focus ownership.
- [x] Connect real collection, opening and move-back through the new move seam and existing Shell open/icon commands. Test a shortcut, plain file and complete folder; source entries only disappear as a consequence of actual native operations.
- [x] Implement same-basket reorder, basket-to-basket transfer and external drag-out over the original native gesture. Freeze identity before sending; apply at most once on the current operation.
- [x] Implement remove-empty, move-back-then-remove and unregister-but-keep-directory. Partial/cancelled restore leaves the basket reachable. Disabled/closed state and software data migration cannot touch collected content.
- [x] Test the real data-directory relocation/cleanup seams using temporary configured roots to prove external content is not enrolled or deleted. Do not run the real installer/uninstaller.

Exit: one managed basket supports real file/folder collection, access, transfer, retention and restart, with every PRD storage/move acceptance assertion observable through the actual module interface.

## Phase C — Four-edge drawers and draggable tabs
- [x] Implement one retained GPUI Root/window per active basket and exact hidden -> native policy/material -> client bounds/readback -> frame -> reveal barriers. Add a red-capable lifecycle test at the actual application/native-result seam before wiring the view.
- [x] Add C# monitor-device-name/work-area/DPI facts. Rust computes four-edge placement, normalized along-edge position, label separation and temporary primary fallback. Preserve the preferred binding across disconnect/reconnect; cover negative coordinates and mixed DPI. Never persist HMONITOR or session index.
- [x] Implement collapsed tab-sized and expanded panel-sized native clients. Assert collapsed hit bounds do not cover desktop content; the adjacent-monitor seam must not expose a hidden panel on the neighbor.
- [x] Add direct tab dragging: threshold, native move, final geometry, nearest-edge snap, one save, Escape/capture-loss behavior and no post-drag click. Exercise edge/display changes and restart restoration.
- [x] Add hover250ms/click expansion, leave400ms retract, pin, and operation/menu/drag inhibitors. Old timers/results cannot reveal a removed/disabled basket or synchronously reenter a leased entity.
- [x] Integrate external drag-over expansion and drop admission; annotate the target as 移入. Refresh only the relevant current snapshot after file work.
- [x] Render icon/name cells and all selected/disabled/busy/empty/error states with official controls. Keep the collapsed full-name Tooltip, management directory access, long-name clipping and bounded horizontal pages.
- [x] Animate only GPUI content using the shared motion policy; apply native geometry once per state transition and stop timers at rest. Verify keyboard access from an explicitly focused management/open action, focus return, and passive hover.

Exit: all four edges, multiple movable baskets and the lifecycle/state matrix pass production GPUI/controller fixtures. Visual/physical acceptance is reported independently.

## Phase D — Integrated verification and handoff
- [x] Run relevant focused native/Core/Protocol/Desktop tests and strict scoped lint, then one integrated affected-owner verification. Preserve and report unrelated failures without broad fixes or repetitive full-suite reruns.
- [ ] With separate authorization, use disposable files and folders on the actual Desktop and Explorer to test collect, drag-over-expand, reorder, move-out and basket-to-basket transfer. Cover default Move versus explicit Copy, cancellation and partial outcomes; never use preexisting personal files as fixtures.
- [ ] With the needed devices/authorization, verify100/125/150% DPI, mixed-DPI moves, taskbar work-area changes, bottom edge, shared monitor seams, display unplug/reconnect, click-through outside collapsed tabs and current foreground HWND during hover.
- [ ] Capture and inspect actual GPUI Light/Dark/default/constrained management and drawer states. Exercise pointer, keyboard, menus, dialog Save/Cancel, focus return and reduced motion. User visual acceptance is separate from agent inspection.
- [x] Record diagnostics correlation/terminal/native codes and bounded noise; remove any DEBUG-marked probes after the real interaction is green. Keep production lifecycle events.
- [x] Update implementation outcomes and executable specs with exact run counts, skips, source findings and residual acceptance items. Do not mark a native/visual case passed from compilation or screenshots alone.

Exit: PRD acceptance criteria have explicit evidence or a genuine environment/user-acceptance blocker. This does not grant packaging/install/service/commit/push authority.

## Verification commands and failure decisions
Run a command only for the failure it can detect. Commands below are execution-stage commands unless explicitly marked planning. New test filters must be registered as reviewed fixtures and match nonzero tests before use.

| Check | Concrete failure detected | Action if it fails |
| --- | --- | --- |
| Planning: `python .trellis/scripts/task.py validate .trellis/tasks/11-29-desktop-management` | Missing/malformed/empty spec or research context entries | Correct this task's manifests and referenced document paths. |
| Planning: `python tests/architecture/spec-contracts.py` | Broken spec navigation/evidence contracts required by the docs-only policy | Fix task-owned broken links if any; report preexisting unrelated failures without editing their owners. This is not product verification. |
| `cargo test -p nxtools-core desktop_management -- --test-threads=1` | Lost metadata, stale-section overwrite, corrupt-config destructive save | Fix Core persistence before UI hookup. |
| `cargo test -p nxtools-protocol desktop_management -- --test-threads=1` | Inconsistent typed wire payloads, identities or result decoding | Correct both Rust/C# contracts before native effects. |
| `cargo test -p nxtools-desktop desktop_management -- --test-threads=1` | Double dispatch/reentry, stale timer reveal, wrong bounds/focus/order/move projection | Fix the production controller/view seam, then rerun the affected fixture. |
| `dotnet build csharp/NxTools.PlatformHost/NxTools.PlatformHost.csproj --no-restore` | COM/interop/protocol compile errors | Correct the native implementation, not a vendor or registry workaround. |
| `dotnet run --project csharp/NxTools.PlatformHost.Tests/NxTools.PlatformHost.Tests.csproj --no-restore -- "desktop management"` | Owned file-operation/gesture/read-responsiveness/cleanup failures | Diagnose actual terminal/native outcomes and filesystem state; preserve retained worker slots. The prefix is planned and must be registered before running. |
| Existing native file-drag safe fixture filter | Download COPY/capture/reader responsiveness regressed by shared changes | Restore original download behavior in the same native owner. |
| `python tests/architecture/gpui-release-contracts.py` and `python tests/architecture/markdown-editor-contracts.py` | Unauthorized framework/editor deltas or incoherent locked graph | Remove task-owned unapproved changes; do not loosen provenance assertions. |
| `cargo clippy -p <affected-owner> --tests -- -D warnings`, affected tests, `cargo check --workspace --tests` | Type/lint/integration failures across the affected Rust graph | Fix in-scope defects; isolate and report existing concurrent-owner failures. |
| `cargo fmt --all -- --check` plus scoped diff inspection | Formatting regressions or unrelated edits | Format only task-owned paths, leave unrelated changes intact. |

Every Rust command, including background commands, must inherit `CARGO_BUILD_JOBS=1`, `CARGO_INCREMENTAL=0`, `RUSTFLAGS=-C codegen-units=256`. Use one Cargo process and a full-operation timeout; after timeout inspect surviving processes rather than starting a duplicate. Full Desktop tests require existing fixture prerequisites; consult shared verification before that run.

## Risk files and rollback
- Shared `BeginFileDrag` protocol/coordinator/service: preserve every existing download Copy caller and one-STA lifecycle. Use explicit effect/purpose and regression tests; no global flip to Move.
- AppConfig: only the new section; never save an entire stale cached config or silently replace corrupt settings.
- Main/tools routing: preserve current tile sizes and all other tools; defer cross-owner callbacks.
- Drawer bounds/material: reuse current native/material preparation, never extend vendor patches to get an unreviewed input behavior.
- Shutdown/disconnect: actual Shell work can outlive UI. Keep its real worker/slot until terminal; no automatic restart/replay or deletion-based compensation.
- Rollback means disabling/removing this feature's code and registration while leaving its real content directories untouched. Do not roll back already moved user files without a new explicit move-back operation.

## Current Phase A evidence
- Protocol:10 desktop-management tests pass, including negative-coordinate/per-display-DPI facts, identity-only cancellation, native terminal outcomes, legacy Copy versus basket Move wire, unknown progress total and final tab geometry/identity.
- IPC:2 original long-human-wait/disconnect regressions pass with both desktop file movement and tab gestures added; desktop-management capability handshake passes. Protocol+IPC strict Clippy with tests passes.
- GPUI:2 released ExternalPaths probes pass: tab-to-panel resize preserves one drop, and an offer exits one owned window and enters another at simulated1.5scale. No filesystem or native OLE operation is performed by these probes.
- Windows file move:6 isolated fixtures pass;5 invoke actual IFileOperation on owned scratch files, opaque .lnk files and nonempty directories. Collision, held-member partial failure, cancellation after a commit and late collision preserve actual source/target state.
- Native drag:4 new isolated fixtures plus7 existing safe drag regressions pass (11run,0skip,0fail). Paths/directories, preferredMove versus legacyCopy, source preservation, cancellation and retained STA completion are covered without physical input or external targets.
- Native session/environment:6 fixtures pass, including the real serial reader, HWND peer ownership, exact cancellation, coalesced negotiated progress, known folders/displays and pre-admission terminal-frame budget. Oversized batches perform no movement; complete admitted replies retain the original1MiB framing.
- Native tabs:6 fixtures pass, including strict wire, delayed owned HWND handling and actual client readback, released-pointer rejection, interrupted geometry, retained STA and real serial-reader/disconnect drainage. Tab protocol and production pipe route are connected.
- Controlled COM target:1 fixture covers8routes through the production data object and native IDropTarget vtable; actual no-UI Shell movement and owned Copy state are checked. Production reorder/basket routing is covered by the application and view fixtures in Phases B/C.
- Phase A combined C# checkpoint:23selected,23passed,0skipped; build0warnings/0errors.
- Cross-volume native acceptance:NOT_RUN; no second authorized owned volume root was supplied. Real system OLE/Explorer, physical mixed-DPI/hotplug and user visual acceptance remain open in Phase D. These are not inferred from controlled callbacks or owned geometry.
- Current phase:D — Integrated verification and handoff. Native/storage/drawer interaction fixtures pass; physical and user-acceptance items remain separately open.

## Current Phase B evidence
- Core:11 focused persistence tests and strict Core Clippy pass. Stable-ID changed-leaf merge preserves unrelated current settings and rejects conflicting resurrection.
- Desktop Phase B:20 focused tests pass, including the original18 application/management/storage/offer/migration tests, the actual MainWindow enable/manage activation regression, and the original Shell open/icon adapter proof for shortcut/file/folder content.
- Official management Dialog tests retain the same name draft on save failure, keep the real Alert layout reachable in the460x320 client, close only on successful persistence, and restore origin focus after Cancel. This is headless layout/lifecycle evidence, not visual or physical acceptance.
- Other Tools real-main-window activation verifies180x160layout, distinct enable/manage, keyed window reuse and one Space activation. Original Shell open/icon commands retain the opaque shortcut bytes; validated PNG publication runs in the background.
- Desktop/Core/Protocol/IPC strict lint with tests passes without warning suppression.
- Constructors do no filesystem discovery. Startup passes pre-resolved excluded software paths; directory enumeration/config work runs on background tasks, and platform notifications/observers defer cross-entity mutations.

## Current Phase C evidence
- Pure placement:18 tests pass for four edges, negative coordinates, mixed DPI/work areas, shared seams, deterministic label collisions, missing-display primary fallback and reconnect without metadata mutation.
- Native drawer prerequisites:initial20 owned tests pass; the disconnect/drain continuation18 owned drawer/session/tab tests pass. Exact client geometry is separate from existing SetWindowBounds, with owned HWND/PID validation and final readback. Production/test .NET builds report zero warnings/errors.
- Protocol12 desktop-management tests and IPC progress/topology capability handshake1 test pass. Event-driven topology invalidation is negotiated; there is no idle polling.
- Desktop:56 focused tests pass with zero failures/ignores:20 Phase B/storage/integration,18 pure placement,10 production drawer lifecycle and8 production view tests. Exact client/material/current-frame barriers, serialized multi-window applies with retired receipts, disabled/timer invalidation, topology fallback/reconnect, current-display cancellation, one placement save, repeated explicit focus, actual keyboard scrolling, official Button KeyUp, held-pointer native enqueue and external-offer exit cleanup are covered.
- Production drawer windows are created outside the application lease and adopted by current opening token. Pending geometry uses a feature-wide retained slot and freezes its own generation; file work cannot invalidate an unrelated geometry receipt. Cancelled tab gestures recompute current monitor facts without a config write.
- Content-only120ms motion is finite, cancellation-scoped and shared-policy qualified. The actual pointer leave/return regression verifies cancellation and no per-frame platform command. Reduced motion applies the final state immediately; static surfaces retain no animation timer.
- Native combined desktop-management fixtures:29selected/29passed/0skipped/0failed. Original native file-drag compatibility:6selected/6passed/0skipped/0failed. Production/test .NET build:0warnings/0errors.
- Current-display cancellation and retained focus-origin cases have passing production-controller regressions.

## Phase D handoff
- Core11,Protocol12,Desktop56 and IPC3 focused regressions pass. Native desktop-management29 and original file-drag6 fixtures pass with no skips. Exact counts and PRD acceptance mapping are recorded in `verification.md`.
- Native file movement, tab gestures and exact client-bounds receipts remain pending until actual return/disconnect. The IPC delayed/once-only/disconnect regressions include all three native operations; query/cancel deadlines and queue capacities are unchanged.
- Four affected Rust packages pass strict Clippy with tests. `cargo check --workspace --tests` passes; the locked Markdown editor's existing story example reports2 on_scroll_wheel deprecation warnings. No vendor changes are made for these warnings.
- Source navigation/provenance gates and scoped formatting/diff checks pass. Physical Explorer/OLE, actual cross-volume, monitor/DPI/hotplug and user visual acceptance remain NOT_RUN under the separately authorized Phase D bullets above. Packaging, installation and release artifacts remain unchanged.

## Creation and paged-layout follow-up
The named-tab creation and horizontal-page requirements in prd.md reopen the original owning slices without renumbering phases. Earlier counts above remain the prior checkpoint, not acceptance of this follow-up.
- [x] Reproduce default-disabled successful Create with no desktop surface at the production commit/presentation seam.
- [x] Phase B — Basket storage and collection loop: atomically enable on explicit Create; keep failed-create content/state; add explicit Show Tab recovery and durable width/height/rows/columns settings with legacy defaults/changed-leaf merge.
- [x] Phase C — Four-edge drawers and draggable tabs: replace vertical item overflow with bounded row-major horizontal pages, current-page icons, wheel/page controls, cross-page keyboard/selection/drop and finite/reduced-motion content transitions.
- [x] Phase D — Integrated verification and handoff: run coherent Core/Desktop regressions and strict lint/source gates; report current protected runtime versus source and retain separately authorized physical/package acceptance boundaries.

Current creation/layout/page, hidden-frame and drawer visual evidence: Desktop73/73 and Core13/13 pass. Desktop/Core strict Clippy with tests and workspace type checking pass; the locked editor example retains its2 existing deprecation warnings. Task manifests, spec navigation, GPUI/editor/version provenance, scoped formatting and diff checks pass. Left/Right collapsed tabs use slim32 DIP vertical handles (Top/Bottom32 DIP horizontal handles); expanded drawers fill the entire configured panel client with a single40 DIP header row, compact icon actions, full-viewport dashed Empty dropzone, conditional multi-page Pagination footer and `popup_surface::root` contour over frosted material. Formal signed Release126 (`c8bfc30d-473a-4a8d-bdda-ea024da58162`) was packaged and installed over the running sequence125 instance (`20261130142433-is-YSGIMDIL4P-tmp`, 109 installed members and8 protected Service binaries verified); user visual acceptance on the interactive Windows desktop and the remaining Phase D acceptance items remain open.
