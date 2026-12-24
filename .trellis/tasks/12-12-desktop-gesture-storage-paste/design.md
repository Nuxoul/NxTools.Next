# Ownership and behavior

## Gesture presentation

Keep one controller in `tools/mouse_gestures/application.rs`. Assign monotonic presentation generations from that controller rather than the lifetime of `HudSurface`. Preserve the existing pipe-level stale command rejection in `MouseGestureSession`. A session, generation, HWND and command ID identify the requested transition. Track requested state separately from confirmed visibility. Register before sending; match results from `PlatformNotification::CommandResult`. Reject, timeout or native hide failure closes only the still-matching window through its GPUI owner. The C# adapter verifies final visibility after its fallback; native end-of-session hiding remains off the hook thread.

On release clear pending content and invalidate scheduled redraws immediately, send Hide, then retire the hidden surface after a two-second idle grace period. Cancel that one pending retirement on reuse. Destroy immediately on pause, disable, disconnect and visuals-off. Fast commits before creation must not reveal a stale window. In hint-only mode compute compact bounds for the existing Label/Tag group, clamp using device pixels and preserve the configured fixed or pointer-relative placement. Track-only mode still uses the monitor work area. No hot-loop timers or polling to keep a hidden surface alive. Do not equate stopping GPU submissions with confirmed DWM recovery.

## Clipboard durability and merging

The serialized history worker retains SQLite and asset ownership. Export in stable full-content cursor pages; group format reads by page and keep only compact asset identities plus a byte-bounded manifest. Apply import limits to actual serialized manifest bytes and unique resource bytes, not compressed ZIP length. Treat missing required image data as an incomplete backup and provide a count before replacing anything. Distinguish optional icons from primary data. Use existing sibling temporary write, sync, close and replace conventions. A failed replacement never falls back to deleting the target. Clean up only files created by the operation.

Archive merge is not a live capture. Reuse exact payload and native-format identity checks. Keep the newer capture's source, maximum available use time, existing usage counters and positive favorite/pin flags. Preserve original capture time separately from usage when exported; read older manifests lacking usage time. Keep cleanup and partial-import resource ownership intact. No database rebuild.

## Batch downloads

One bounded intake model feeds prefill, explicit paste and UTF-8 file import. Preserve original links and existing scheme decoding, select in stable order, expose the next 500 distinct entries and the remainder. Do not replace an edited batch silently. One operation owns selected URL snapshots, per-entry submission identity, completion batch ID, settings and cancellation. The existing engine owns durable submission; keep the worker serial, publish bounded counts and a final typed result to the still-current view. A stopped batch retains unfinished links. Do not treat a lost result as proof of rejection. Index visible tasks by ID once per operation and project in requested order. Keep selection behavior and completion grouping intact.

## Storage management

Place a Settings group next to the current software data directory. Use locked GPUI Kit 0.12.0 `SettingGroup`/`SettingItem`, list rows, standard 32-DIP outlined actions, progress/Alert and a confirmation Dialog. Avoid `Toolbar.child(Button)` where boundaries must remain visible. Use the existing Settings and directory picker owners. Obtain current roots and managed file identities from owning modules; a user-selected download folder is not an application cache. Report logical file bytes, unavailable categories and known reusable bytes separately. Scan only on explicit demand, off the UI thread, with a cancellable generation. A stale scan cannot authorize cleanup. Existing storage migration remains explicit and separate.

Cleanup runs through the owning module after confirmation, using current eligibility. Limit candidates to known disposable cache items and expired logs; expose active databases, resumable downloads, installed packs and service-owned data as usage only. Clipboard capacity is opt-in: use existing retention ownership, order unprotected rows by recency, preserve soft-delete grace and only count actual physical reclamation after all references are gone. Report an unreachable ceiling instead of deleting protected content. No startup-wide disk scan.

## Smart paste

Use the existing clipboard history menu and an in-panel selectable list with a bounded preview and explicit action. Keyboard and pointer share the same selection. Reuse full row hydration, pure clipboard conversions, the local OCR service and existing GPUI Kit menu/list/dialog slots. Choose actions by content type; keep the common cases first. Preserve existing quick-action copy-only behavior. Use the original passive panel's target snapshot and the existing hide/restore/paste path, not a new hotkey, window activation mechanism or automation runtime. The captured item IDs, selection revision and target remain authoritative across asynchronous preparation. Cancel invalidates the operation. Never execute a conversion automatically on clipboard changes.

## Diagnostics and compatibility

Use existing bounded sinks. Correlate `mouse_gestures.overlay` show/hide/retire, `clipboard.archive` validate/merge/publish, `download.batch_import` admission/progress/terminal, `storage` scan/preview/cleanup and `clipboard.smart_paste` transform/dispatch/result by operation. Record counts, elapsed time, terminal reason and owner-side native errors. No frame, pointer or per-link logs; no clipboard text, URLs, cookies, headers or OCR output. Keep GPUI changes local to each callback and defer cross-entity work; guard completions by generation. Preserve existing configuration by section-owned updates and current default behavior. New actions are user-invoked. No destructive fallback or new dependency is necessary.
