# QcClip clipboard reference index

Inspected: 2026-12-23. Scope: source and UI screenshot inspection for NxTools.Next clipboard enhancement planning. This note supplements, and does not replace, [the legacy/current clipboard contract](clipboard.md), [ClipKeep/TieZ reference index](clipboard-clipkeep-tiez.md), [UI authority](../../.trellis/spec/shared/ui-design.md), or [component-first selection rules](../../.trellis/spec/shared/ui-component-selection.md).

## Provenance and evidence boundary

| Field | Verified value |
| --- | --- |
| Project | QcClip (`com.mosheng1.qcclip`, Rust/GPUI rewrite of QuickClipboard by `mosheng1`) |
| Local checkout | `D:\Code\QcClip-main` (extracted release/source archive, no `.git` directory) |
| Manifest version | `1.0.0-beta.10` (`D:\Code\QcClip-main\Cargo.toml:1-4`, Rust edition 2024) |
| License | Apache-2.0 (`D:\Code\QcClip-main\LICENSE:1-60`) |
| UI stack | `gpui-kit = "=1.0.0"`, `gpui-component = "=1.0.0"`, local vendor patches for `gpui`, `gpui-windows`, `gpui-renderer-d3d11`, `gpui-component`, `image`, `raw-input` (`Cargo.toml:26-27,115-125`) |
| Visual assets inspected | Directly inspected PNGs in `D:\Code\QcClip-main\readme-assets\display\`: `剪贴板.png`, `标签.png`, `Eomji.png`, `符号.png`, `图库.png` |

No QcClip build, binary, script, dependency install, or live clipboard operation was executed. All behavioral notes below come from source code, checked-in design/release docs, and direct inspection of the five static UI screenshots above. Apache-2.0 permits referencing algorithms and designs; NxTools.Next implements selected capabilities independently within its own Rust/GPUI Kit 0.12.0/C# `PlatformHost` architecture rather than importing QcClip's single-process Win32 or vendor GPUI patches.

## Verified QcClip entry map

Paths and line ranges are relative to `D:\Code\QcClip-main`.

| Source | Verified responsibility |
| --- | --- |
| `docs/project-structure.md:1-135` | Module boundaries, domain/database/storage/capture/paste/sync separation, startup sequence. |
| `docs/paste-queue.md:1-49`, `src/services/paste_queue.rs:1-160` | Memory-only paste queue (`<= 100` items, `<= 128 MiB`), FIFO/LIFO, loop paste, previous/repeat/swap/reverse/reset, completion retain timer, optional history isolation. |
| `src/windows/capsule.rs:1-220`, `src/windows/paste_queue.rs:1-160` | Top-edge centered three-form capsule (`Minimal` / `Compact` / `Expanded`), spring width/height transitions preserving velocity on reversal, idle render pause after settle, drag reorder and inline plain-text edit. |
| `src/emoji.rs:1-279`, `src/symbols.rs:1-258`, `src/assets.rs:1-114`, `src/windows/main/state/emoji.rs:1-131`, `src/windows/main/components/emoji_picker.rs:1-378`, `src/windows/main/components/symbol_picker.rs:1-263` | Unicode Emoji 17.0 + CLDR zh annotations + embedded Twemoji 17.0.3 SVG bundle (`twemoji.json.zst`, CC BY 4.0) with lazy background unpack, visible-row+1 SVG rasterization (`cx.svg_renderer().render_single_frame`), texture eviction on tab leave/hide; plus categorized Unicode symbol picker (`UnicodeData.txt`). |
| `src/services/image_library.rs:1-903`, `src/windows/main/components/gallery_picker.rs:1-300` | Grouped image/meme library (`groups.json` + per-group folder + `.usage.json` with 14-day half-life usage score decay), local image import/rename/delete/paste. |
| `src/windows/main/view.rs:42-400`, `src/windows/main/components/title_bar.rs:1-250`, `src/windows/main/state/split.rs:1-322` | Compact 4-action titlebar, responsive layout adaptation (narrow icon-only top strip -> wide left sidebar -> top/bottom screen-edge horizontal card strip), and Single / SideBySide / Stacked dual-pane split (`History \| Favorites`) with center-snapping draggable divider. |
| `src/windows/main/components/tab_bar.rs:34-650` | Dual-layer segmented bar (`View \| Type/Status Filters \| Tags`) with `horizontal_labels_fit` icon-only fallback and spring active indicator. |
| `src/windows/main/components/clipboard_list.rs:1350-1500,2090-2550`, `src/windows/main/components/clipboard_list/info_row.rs:1-208` | Card top-right permanent identity (`source icon + shortcut digit`) with left-adjacent hover inline action capsule (`edit/pin-to-screen/plain-paste/favorite/pin/delete`), 4 display presets (`Standard/Pure/Compact/Full`), per-region visibility (`Always/Hover/Hidden`), 160 ms ease-in-out info-row height transition, bottom tag row, and lightweight pinned/pasted edge borders. |
| `src/windows/main/state/heatmap.rs:1-418`, `src/windows/main/components/clipboard_list/heat_scrollbar.rs:1-400` | 7-level usage-frequency heat scrollbar (`<= 256` buckets preserving isolated peaks), auto-hidden at rest, expands on hover/scroll, click/hover peak jump and smooth thumb scrubbing. |
| `src/windows/main/components/clipboard_list/reorder.rs:1-173` | Intra-list drag reorder preview respecting pinned/unpinned partition boundaries, smooth sibling displacement, automatic preview cancellation when dragged outside viewport. |
| `src/windows/main/components/floating_toolbar.rs:1-278` | Bottom-right floating toolbar (`scroll-to-top` when scrolled + `new-favorite` on favorites) with vertical drag handle (`cursor_ns_resize`) to avoid obstructing bottom-right item controls. |
| `src/ui/html.rs:430-575`, `src/ui/theme/background_image.rs:126-140` | Read-only HTML rendering with WCAG 4.5:1 adaptive foreground contrast (alpha-composited against opaque surface + 8-step HSL lightness binary search preserving chromatic hue) without mutating captured HTML. |
| `src/ui/smooth_scroll.rs:1-294` | Exponential wheel smoothing (`0.11 s` decay, `0.5 px` settle, page-step clamp) that tracks `TouchPhase` (`Started`/`Ended`/`Cancelled`) so precision touchpad gestures bypass smoothing 1:1. |
| `src/windows/main/components/multi_selection_bar.rs:1-137`, `src/services/paste.rs:51-160` | Multi-select bottom action bar (merge paste, merge copy, batch tags, batch delete, clear) and mixed text/HTML/image/file merge synthesis. |
| `src/windows/main/components/tags_panel.rs:1-150`, `src/windows/main/tags_window.rs:1-180` | Color tag panel supporting in-window sidebar/overlay or external companion window with gap `bridge` hit region and drag-reorder offset animation. |
| `src/windows/sticky/mod.rs:1-250`, `src/windows/sticky/view.rs:1-260` | Independent pin-to-screen sticky windows (text inline edit, HTML, zoomable/pannable image, file list), opacity levels, collapse-to-capsule (`168x30`), persisted window restoration, focus handback on textarea blur. |
| `src/services/word_split.rs:1-250` | BigBang-style text tokenization: regex preservation for URL/email/Windows path/compound numbers followed by `icu_segmenter` dictionary word segmentation (capped at `MAX_TOKENS = 50_000`) and smart CJK/Latin join separator. |
| `src/domain/color.rs:1-200` | Read-only CSS/RGB color literal recognizer (`#hex`, `rgb/rgba`, `hsl/hsla` including unitless `%`, `hwb/hsv/lab/lch/oklab/oklch`, CSS named colors, bare `R,G,B` / `R G B` triplets) rejecting `NaN`/infinity/mixed prose. |
| `src/services/paste_key.rs:1-182` | Auto paste shortcut selector (`Auto` / `CtrlV` / `ShiftInsert`): detects conflicting hotkeys (`Ctrl+V` vs `Shift+Insert`) and terminal processes (`putty`, `kitty`, `mintty`, `xshell`, `securecrt`, `mobaxterm`). |
| `src/config/cleanup.rs:1-230`, `src/services/database/history_repository/cleanup.rs:1-262`, `src/services/data_management.rs:468-496`, `src/services/database/history_repository.rs:171-245` | Declarative multi-condition cleanup rule model (`Kind`, `Time`, `Text`, `Note`, `Source`, `Pastes`, `Tag` + operators + `keep_pinned`/`keep_favorites`/`keep_tagged`/`keep_noted` protection flags + menu pinning), transactional re-verification of previewed IDs before delete, and invalid file-list history detection/cleanup. |
| `src/services/custom_text.rs:1-512` | Non-destructive text edit overlay (`qcclip/custom-text` primary format kept alongside original captured formats so `can_restore_original` and `remove_custom_text` restore the original text and native formats losslessly). |
| `src/hotkey/double_tap.rs:1-60`, `src/hotkey/middle_mouse.rs:1-350`, `src/hotkey.rs:120-585` | Single-side modifier double-tap recognizer (`Ctrl`/`Shift`/`Alt` left/right/any, clean second KeyUp with zero intervening keys), middle-mouse hold summon with optional modifier and `10..=1000 ms` hold threshold, number-key scope (`Global` / `VisibleOnly` / `PointerInsideOnly`), and hold-to-scroll quick-paste repeat/release state machine. |
| `src/services/application_filter.rs:1-175` | Per-foreground-application rule evaluation separating `disable_clipboard_monitor`, `disable_hotkeys`, and `disable_edge_hide`. |
| `src/config/item_display.rs:1-194`, `src/config/mod.rs:752-1450,1735-2082` | Card display presets (`Standard` / `Pure` / `Compact` / `Full`), region visibility (`Always` / `Hover` / `Hidden`), `PreviewTrigger` (`Off` / `Hover` / `Space`), `ListTimeFormat` (`Absolute` / `Relative`), status borders (`pinned_item_border` / `pasted_item_border`), `ApplicationFilterConfig` granular toggles, `QuickPasteConfig`, `DoubleTapShortcutConfig`, `MiddleMouseShortcutConfig`, `QuickPasteShortcutScope`, `AnimationConfig`. |
| `src/windows/preview.rs:1-260`, `src/ui/html.rs:1-200` | Multi-mode passive preview (virtualized text lines, HTML with adaptive foreground contrast, image, file list with shell icons and existence metadata). |
| `src/windows/quick_paste.rs:1-260` | Hold-to-scroll quick-paste borderless overlay positioned near cursor with history/favorites source toggle. |
| `src/ui/smooth_scroll.rs:1-200` | Exponential wheel smoothing that checks `TouchPhase` to leave precision touchpad gestures untouched. |
| `src/services/quick_favorite.rs:1-160` | Selection capture into a lightweight favorite + tag editor with data-source session guard. |
| `src/services/database/schema.sql:1-160`, `src/services/database/capture_indexes.sql:1-8`, `src/services/capture/text_merge.rs:1-525`, `src/services/capture/persistence.rs:95-275`, `src/services/capture/merge_tests.rs:102-400`, `docs/storage-dedup.md:1-146`, `docs/capture-performance.md:1-90`, `docs/list-performance.md:1-92` | Normalized content/format/blob schema, `CF_DIB`/`CF_DIBV5` shared-pixel dedup, 128-char Unicode prefix expression index (`substr(preview_text, 1, 128)`) with full-text verification, same-text cross-app format merge (preserving rich formats on subsequent plain copy, Excel 1x1 cell `\r\n` normalization, embedded-media & custom-text-overlay exclusion, order-stable no-op detection), search context snippet extraction (12-char lead, 300-char cap, UTF-8 byte highlight spans), sparse missing-ID paging. |
| `src/services/system/win_v_hotkey.rs:1-116` | Registry `DisabledHotkeys` write + `taskkill /F /IM explorer.exe` Win+V takeover (recorded as an explicit **do-not-copy** boundary). |
| `src/ui/theme/background_image.rs:1-140`, `docs/gpui-kit-migration.md:1-83` | Background-image dominant-color palette synthesis and vendor D3D11 backdrop-blur patch record (recorded as non-goal/patch boundaries for NxTools.Next). |

## Verified call chains and transferable designs

1. **Search context snippet + highlight (`docs/storage-dedup.md:48-50`):**
   `search query -> locate first match in note/body -> keep <= 12 same-line leading chars -> clamp snippet to 300 chars with ellipsis -> compute UTF-8 byte ranges -> render StyledText`.
   Directly improves NxTools.Next's `nxt_clip_summary` (which currently always takes the first 400 chars even when a search hit occurs deep inside long text) without replacing cursor pagination or full-by-ID hydration.
2. **Read-only color literal swatch (`src/domain/color.rs:5-91`):**
   `trimmed text -> strict ASCII/color-only parser -> Option<[f32; 4]> -> inline swatch + checkerboard alpha backing`.
   Extends NxTools.Next's existing `quick_actions.rs` HEX/RGB conversions with broader color format recognition and visual swatch feedback without mutating stored payloads.
3. **Terminal-aware paste key selection (`src/services/paste_key.rs:58-92`):**
   `configured PasteKeyMode + active hotkey conflict check + captured foreground process -> CtrlV | ShiftInsert`.
   Maps cleanly onto NxTools.Next's existing `WindowsPasteCoordinator` (`SendPasteShortcut`) while preserving elevated-helper routing, foreground recheck, modifier release, and `SendInput` count verification.
4. **Top-edge three-form paste queue capsule (`docs/paste-queue.md:28-36`, `src/windows/capsule.rs:10-218`):**
   `queue update / hover / click -> Minimal (progress) <-> Compact (next preview) <-> Expanded (reorderable/editable list)` anchored top-center on the cursor monitor's `work_area`, never activating on non-input actions, releasing/pausing draw loops when settled.
   Elevates NxTools.Next's existing `SequentialPasteQueue` (`rust/apps/nxtools-desktop/src/clipboard/paste_queue.rs`) into an observable desktop workflow while retaining NxTools.Next's stricter rule that failed native paste never advances queue progress.
5. **Multi-select merge bar (`src/windows/main/components/multi_selection_bar.rs:18-137`, `src/services/paste.rs:51-160`):**
   `Ctrl/Shift item selection -> bottom batch toolbar -> merge paste / merge copy / enqueue / batch tag / batch soft-delete / clear`.
   In NxTools.Next, merge synthesis runs in Rust on full hydrated items by stable ID, then dispatches a single correlated `PasteText` / `PasteFiles` / `PasteNativeFormats` command through `PlatformHost` with echo suppression.
6. **Per-item tags and notes independent of source categories (`src/windows/main/tags_window.rs`, `src/windows/main/components/tags_panel.rs`):**
   Keep `clipboard_categories` / `clipboard_category_sources` strictly as source-process categories; add separate `clipboard_tags`, `clipboard_item_tags`, and `clipboard_items.note` with an anchored `Popover` (and optional companion window) so narrow `300x440` popups stay uncluttered.
7. **Sticky notes + ICU word split (`src/windows/sticky/mod.rs`, `src/services/word_split.rs`):**
   Separate interactive top-most windows distinct from the single passive hover/Space preview window; support collapse-to-capsule, opacity control, inline edit saving back through `clipboard_worker`, and regex-entity + `icu_segmenter` token selection with smart CJK/Latin joining.
8. **Usage heat scrollbar & previewable cleanup rules (`heat_scrollbar.rs`, `config/cleanup.rs`, `history_repository/cleanup.rs`, `data_management.rs:468-496`):**
   Reuse existing `clipboard_items.use_count` / `copy_count` metadata for an opt-in right-edge heat navigation strip and declarative multi-condition cleanup rules with mandatory dry-run match count preview, transactional candidate re-validation on apply (so items edited/pinned after preview are never deleted), protection flags, menu pinning, and one-click invalid file-item cleanup.
9. **Non-destructive edit overlay with original format restoration (`src/services/custom_text.rs:157-511`):**
   Keep original captured `text` and `clipboard_item_formats` intact when a user edits text (storing `original_text` + `has_edited_overlay = 1` on `clipboard_items`); while overlaid, default paste writes the edited plain text rather than stale native formats, and `restore_original_text` restores the original text and re-enables untouched native formats losslessly.
10. **Preview trigger, granular summon, per-app filters & hold-to-scroll quick paste (`double_tap.rs`, `middle_mouse.rs`, `application_filter.rs`, `hotkey.rs:441-493`, `windows/quick_paste.rs`):**
    - `PreviewTrigger`: `Hover` (default) / `Space` (toggle on hovered or selected item without auto-hover popup) / `Off`.
    - Granular summon & foreground rules owned by C# `PlatformHost` (`LowLevelKeyboardMonitor` + timer/hook): single-side modifier double-tap fires only on clean second KeyUp with zero intervening keys and never collides with QuickLaunch; middle-mouse hold fires once per press after `hold_threshold_ms` with matching modifiers; per-app rules independently control `disable_capture`, `disable_hotkeys`, and `disable_edge_hide`; number-key scope (`Global` / `VisibleOnly` / `PointerInsideOnly`) governs `Ctrl+1..9/0`.
    - Hold-to-scroll Quick Paste: C# hook opens a lightweight non-activating top-most overlay near the cursor on configured modifier+key press, steps on repeat/arrow keys, switches History/Favorites on Left/Right/Tab, cancels on Esc, and commits paste (with terminal-adapted `PasteKey`) when the held modifier releases; releasing it with Shift down pastes the image file path instead. The mouse wheel also steps, the panel dims while the pointer is outside it, and a row dragged out starts a native clipboard drag.

## Limits and anti-patterns that must NOT migrate

1. **Direct Rust Win32 ownership and vendor GPUI/D3D11 forks:** QcClip carries local patches in `vendor/gpui`, `vendor/gpui-windows`, and `vendor/gpui-renderer-d3d11` (custom D3D11 real-time backdrop blur, synchronous window creation, custom browser image drop). NxTools.Next keeps C# `PlatformHost` as the Windows API owner and keeps locked GPUI Kit 0.12.0 / `gpui-pre` 0.3.15 within its authorized patch set (`docs/reference-code/gpui-kit-0120.md`).
2. **Win+V takeover via `taskkill /F /IM explorer.exe` (`src/services/system/win_v_hotkey.rs:102-116`):** Terminating Explorer disrupts user desktop sessions and conflicts with NxTools.Next's non-intrusive `RegisterHotKey` contract. Do not adopt.
3. **Whole-app skinning, background-image theming, and 18 animation toggles:** NxTools.Next uses the approved GPUI Kit Default Light/Dark theme and system `SPI_GETCLIENTAREAANIMATION` reduced-motion flag (`.trellis/spec/shared/ui-design.md`). Do not add custom background image palettes, theme JSON loaders, or 4-side rotatable titlebars.
4. **LAN/WebDAV Sync in this scope:** Network sync remains out of scope without dedicated product authorization. Emoji/Twemoji (CC BY 4.0, lazy-unpacked & evicted on leave), Symbols, and local Grouped Image/Meme Library are user-authorized in Group 3 and toggleable via `materials_tab_enabled`.
5. **Weakening paste/queue completion guarantees:** QcClip's `docs/paste-queue.md:36` advances on key injection without NxTools.Next's correlated failure-retry contract. NxTools.Next must preserve one pending command ID, failure unlock/retry, and advancing queue position / marking item used only after confirmed platform success.
6. **Remote HTML resource loading or unapproved HTML engine:** Any future rich-text presentation must stay local-only with zero network fetches.

## NxTools.Next adaptation boundary

The phased requirements, architecture, GPUI Kit 0.12.0 component selections, and verification roadmap derived from this reference live in `.trellis/tasks/12-23-clipboard-qcclip-enhancements/` (`prd.md`, `design.md`, `implement.md`). Every phase must preserve:

- One reusable primary clipboard popup and one independent passive preview HWND (never turn passive preview into an interactive editor or sticky note).
- C# `PlatformHost` ownership of Windows clipboard, hotkeys, focus restoration, `SendInput`, and native window bounds/styles (`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | HWND_TOPMOST`).
- Serialized `clipboard_worker` ownership of SQLite and content-addressed managed assets, with reference-safe cleanup and recoverable soft-delete semantics.
- Deferred cross-entity GPUI updates (zero synchronous re-entry into leased `ClipboardApplication` or `ClipboardPanel` entities).
- Correlated, payload-safe diagnostics across Rust, IPC, and C# (never log clipboard text, search queries, tags, notes, URLs, or file paths).
