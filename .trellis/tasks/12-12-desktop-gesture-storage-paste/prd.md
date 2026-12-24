# Desktop reliability, storage management and smart paste

## Goal

Keep the Windows desktop responsive after prolonged gesture use, protect existing data during exports and restores, and make bulk downloads, space management and paste transformations predictable. The eight requirements below are in priority order.

## Background

The reported symptom is sustained DWM GPU saturation on Windows 10 after mouse gestures have been enabled for a long time. The available workstation is Windows 11 build 22631. A short idle sample there did not reproduce the symptom. Resource lifetime is an observable intervention, not proof of GPU causation. The checkout contains ongoing edits including gesture lifecycle, clipboard storage and download intake changes; preserve their contracts.

## Requirements and acceptance

Paths below use `desktop` for `rust/apps/nxtools-desktop/src`, `clipboard` for `rust/crates/nxtools-clipboard/src` and `native` for `csharp/NxTools.PlatformHost/Windows`.

### R1 — Win10 gesture GPU load (highest)

`desktop/tools/mouse_gestures/hud.rs:295,362,409` retains a transparent monitor-sized surface; `application.rs:456,513,849` controls presentation and dismissal. GPUI already distinguishes presentable windows from hidden ones (`vendor/gpui-pre-windows-0315/src/platform.rs:477`).

- AC1: Hide immediately on release/cancel and release an idle overlay after a short grace period. A new gesture during grace reuses the surface and cannot be closed by the old timeout. Disable, pause, disconnect, or disabling both visuals retires it. Neither visual enabled means no HUD creation; hint-only mode uses a compact surface. Preserve click-through, no activation, physical monitor placement, custom strokes and exactly-once actions. Coalesce pending draws and stop them on retirement.
- AC1-native: On the affected Win10 system compare baseline, idle enabled before first gesture, repeated gestures, post-release idle, paused, disabled and visuals-off. After long use, no persistent overlay or sustained DWM saturation attributable to gestures. Require measured recovery against baseline, not a Windows 11 proxy.

### R2 — Gesture recreation and native failure (high)

`desktop/tools/mouse_gestures/hud.rs:349,393,416` resets generation per window and ignores dispatch failure. `native/MouseGestures/MouseGestureSession.cs:153,322` compares generations per pipe session. `native/WindowsPlatformAdapter.MouseGestures.cs:129` owns native visibility.

- AC2: With the same connected host, show/hide repeatedly, disable, re-enable and verify the first new show is accepted. A failed or missing current hide acknowledgement retires its own HWND; a stale acknowledgement cannot retire a newer presentation. No stuck visible flag after rejected show. Preserve native end-of-gesture fallback.

### R3 — Recoverable archives and safe exports (high)

`clipboard/archive.rs:17,137,154,233,462,485` accepts different sizes on export and import, skips missing assets and removes an existing destination before replacement. `desktop/downloads/batch_export.rs:47` can leave partial output or delete a previous export.

- AC3: Successful portable exports are consumable by the same importer. Enforce the shared 100,000-item, 32 MiB uncompressed manifest, 128 MiB per asset and 1 GiB total unique-asset limits before publication. Reject excessive content with actionable feedback. Report missing images and omitted optional resources accurately; do not count unrestorable rows as exported. Never replace a valid backup with an incomplete one silently. Failed write, sync or replacement leaves previous bytes intact and removes owned temporary files. Apply the same publication rule to download link exports.

### R4 — Preserve newer history on merge (high)

`clipboard/archive.rs:380` uses the live capture path; `clipboard/lib.rs:734,963` resets recency and then expires records by last use.

- AC4: Import an older duplicate of a recently used entry and run retention. Its newer usage time, newer source metadata, local counts and flags survive. Repeated import is not another copy. Preserve compatible portable archives and ordinary live recapture behavior. Keep distinct native payloads distinct.

### R5 — Complete intake and retry (medium-high)

`desktop/downloads/clipboard_prefill.rs:148,150,169`, `new_download_view.rs:872`, `batch_import_view.rs:226,285,1067,1179` split single/multiple detection, truncate at 500 and close on partial success.

- AC5: A bare URL plus an embedded backup URL offers both. Deduplicate in source order across supported forms. 500 is a per-batch limit, not a silent data-loss boundary: expose overflow and retain the remainder for subsequent batches. After partial acceptance show failed links and reasons, allow copying or retrying just those links, retain unsubmitted links and never resubmit successes. Preserve existing manual confirmation, queue mode, category, directory and controlled browser ownership.

### R6 — Bulk operation responsiveness (medium-high)

`desktop/downloads/batch_import_view.rs:1179` submits synchronously; `main_window/download_page.rs:882` and `downloads/batch_export.rs:17` search the task list per selection. `clipboard/archive.rs:154,170` loads all full rows and fetches formats per item.

- AC6: Bulk submission runs off the UI thread with bounded progress and cooperative stop between items. Cancellation does not cancel accepted work. Preserve deterministic ID order and selection capabilities with linear indexed lookup. Export clipboard history in bounded pages with grouped format reads, complete ordering and shared-asset reuse. Do not introduce per-item full UI refreshes.

### R7 — Storage management center

`desktop/network_settings.rs:2035`, `main_window/clipboard_page.rs:741` and `rust/crates/nxtools-core/src/paths.rs:11` already provide migration, maintenance and directory authority.

- AC7: Global settings provide an on-demand storage overview by module, largest managed items, folder navigation, occupied versus reclaimable bytes, refresh, cleanup preview and explicit confirmation. Cover clipboard history/assets, known partial downloads, index data, OCR packs, Markdown versions, logs and caches where measurable. Avoid double counting and report unavailable roots separately. Reuse existing location settings. Provide an optional clipboard capacity ceiling alongside retention policies, with protected entries and a preview of the consequences. No automatic changes to existing installations by default.
- AC7-safety: Clean only owned, eligible and unused resources. Never delete user downloads, resumable artifacts, backups, external image originals, active files, favorite/pinned entries or live shared assets. Recheck before deletion. Show actual released bytes and partial errors; cancellation performs no new deletions.

### R8 — Smart paste

`desktop/clipboard.rs:2276,2349` transforms then copies; `clipboard/quick_actions.rs:5` provides typed converters. Preserve existing copy actions and normal paste.

- AC8: An explicit Smart Paste entry on clipboard history offers applicable local transformations with preview and a user-selected paste action. Cover JSON formatting/minification, whitespace and line-break cleanup, Markdown to plain text, tabular text to CSV, file paths, merged selections and image OCR when available. Reuse timestamp and color conversions. Support keyboard selection and cancellation. Only the chosen result goes to the captured target; failed conversion, missing OCR, a stale selection or missing target never triggers a fallback paste into another window. Preserve the history item and avoid recapture. No background inspection of unrelated applications.

## Scope boundaries

No cross-module workflow automation, new workflow framework, global renderer rewrite, system-wide file cleaner, archive splitting or unrelated editor fixes. No builds, compilation, dependency installation, package generation, service restart or live-data cleanup. Runtime and native acceptance require separate authorization and disk headroom.
