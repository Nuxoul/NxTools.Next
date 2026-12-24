---
name: desktop-utility-ux
description: >-
  Desktop utility product thinking, zero-hop interaction design, and Windows/GPUI
  craft guidelines for NxTools.Next and similar productivity tools. Make sure to
  use this skill whenever designing, reviewing, or refining desktop features,
  floating overlays, popups, screen-edge capsules, sticky notes, quick pickers,
  drag-and-drop flows, smart format fallbacks, cross-module handoffs, or
  live-preview settings across Clipboard, Quick Paste, Paste Queue, Sticky Notes,
  Downloads, Quick Launch, Selection Dot, Archive, and Tools — even if the user
  simply says "优化交互", "UI太丑", "不够顺手", "想想怎么设计更好用", or asks
  to build a new panel, popup, or shortcut workflow.
---

# Desktop Utility UX & Zero-Hop Craft

Design desktop productivity tools so users act where their attention already is,
with minimum hops, quiet resting states, safe defaults, and zero platform rough edges.

## Four Design Laws

Apply these four laws before sketching layout or writing code:

1. **Zero-Hop Delivery (零中转直达)**
   Count every click, window switch, and temporary "Save As" step between seeing
   content and landing it in the destination. Eliminate intermediate hops:
   drag directly out of lists (materializing in-memory images as temp files),
   act directly on selected text/images without opening the main window, and
   connect sibling modules so Module A's output flows directly into Module B.
2. **Invisible Until Needed, Anchored Where Attention Is (平时隐身、按需贴手边)**
   Keep resting UI nearly weightless (thin edge rail, neutral unheated track,
   hidden per-card actions, edge-docked auto-hide). Reveal controls only when
   summoned or hovered, anchored beside the pointer, selection, or host dialog—
   never dump every action permanently onto a crowded surface.
3. **Safe Defaults & Reversible Commits (安全默认值与可逆操作)**
   Fast global shortcuts and hold-to-pick overlays are easy to trigger by
   accident. Protect the user by default: slot 0 = cancel/no-op on
   hold-and-release popups, 4px drag threshold before window move, non-destructive
   editing with restore-original, and automatic privacy/transient filtering.
4. **One Contextual Primary Action Over Button Walls (单主动作优先于按钮堆砌)**
   Do not keep appending fixed icons to a narrow row or header. Keep fixed chrome
   minimal and derive **1 high-probability primary action** from the item's
   content and target context (image → pin/OCR, link → download, path → reveal,
   color → convert format, multi-line list → split to queue).

## Design Workflow (Before Implementing)

Work through these five steps whenever proposing or building a desktop feature:

### 1. Map the Physical User Path (Not a Feature Checklist)
Write down the real 3-step physical path: **Trigger → Decide → Land**.
- Where are the user's eyes and pointer when they trigger it?
- What happens if they trigger it accidentally and immediately let go?
- How many intermediate windows or copies can be removed?

If a design requires "copy → open main window → find item → save file → drag to
target app", collapse it into one direct path before designing widgets.

### 2. Pick the Right Surface Archetype

Choose the lightest surface that fits the interaction lifespan:

| Lifespan & Intent | Surface Archetype | Key Characteristics |
|---|---|---|
| Fleeting pick (0.5–3s) | **Cursor-anchored hold-to-pick popup** | Non-activating, quadrant-flips around pointer, slot 0 = cancel, mouse-away dim, layered card stack with real thumbnails |
| Ambient progress + quick act | **Tri-state screen-edge capsule** | 3–4px resting hairline → hover peek summary → click-expanded interactive drawer with direct drag-out |
| Side-by-side reference | **Topmost multi-instance desk surface** | 8-edge resize clear of actions, 4px drag threshold, double-click collapse, adaptive single-hue paper tint, inline edit/OCR/split |
| Act on current selection | **In-place micro-toolbar** | Anchored at selection (`selection_dot`), feeds clipboard/sticky/queue/download directly without stealing main focus |
| Assist an OS dialog / panel | **Edge-snapped companion strip** | Tracks host window bounds and monitor, includes gap bridge hit-zone so crossing the seam never dismisses |
| Visual / layout preferences | **WYSIWYG live-preview settings** | Renders a real interactive sample card/bar right beside the toggles instead of blind dropdown lists |

Read [references/interaction-patterns.md](./references/interaction-patterns.md)
for exact geometry, timings, state machines, and UX tradeoffs for each archetype.

### 3. Design Smart Adaptation & Deterministic Fallbacks
When target apps behave inconsistently (paste formats, terminal shortcuts,
dialog boxes), combine three layers rather than guessing blindly:
1. **Zero-latency fast path** for unambiguous targets (e.g., terminals, plain-text
   editors, native Win32 `Edit` controls).
2. **OS-level runtime observation** for unknown targets (e.g., Windows delayed
   rendering `WM_RENDERFORMAT` probe to verify whether an image format was
   actually consumed before falling back to a file path).
3. **Honest boundary handling + muscle-memory override** for hosts that eagerly
   read formats (e.g., Chromium/Electron): pair UIA focus hints with a direct
   modifier override (such as `Shift` = force path) and per-app remembered policy.

See [references/interaction-patterns.md](./references/interaction-patterns.md#three-layer-smart-format-fallback)
for the complete mechanism and edge cases.

### 4. Look for Cross-Module Synergy
In a multi-tool desktop suite (Clipboard, Quick Launch, Downloads, OCR, Archive,
Selection Dot, Tools), never design a feature in isolation. Check three handoffs:
- **Intake**: Can the user feed this feature from selection, clipboard, or drag
  without opening its main page?
- **Empty / idle surface**: Can an empty Quick Launch or resting capsule surface
  the 1–2 most relevant live items (just-copied path/URL/color, just-finished
  download) for zero-keystroke action?
- **Completion**: When an operation finishes (download complete, OCR ready,
  screenshot pinned), offer the exact next step inline (extract archive, drag
  file straight out of the completion card, jump directly to word-split copy).

### 5. Run the Six-State Boundary Audit Before Shipping
Never judge a desktop feature solely from its happy path on a wide opaque window.
Before writing tests or delivering, audit all six states against
[references/windows-craft-checklist.md](./references/windows-craft-checklist.md):
1. **Resting / Empty / Cold-Start**: Is idle chrome quiet and free of false
   visual alarms (e.g., zero-use heat bars must stay neutral, not colored)?
2. **Material & Contrast (Solid + Acrylic, Light + Dark)**: Does the surface
   follow global material live, and are all selected/accent/status foregrounds
   100% opaque high-contrast ink (never `canvas`)?
3. **Minimum / Narrow Width**: Do headers, badges, and hover pills stay clear of
   each other with clean truncation and icon-only fallback?
4. **Multi-Monitor & Edge Geometry**: Does cursor placement flip quadrants cleanly
   near screen edges, and does edge-docking ignore inter-monitor seams?
5. **Pointer & Keyboard Parity**: Are resize borders clear of header buttons,
   drag thresholds guarded, hover leave delays generous enough to cross into
   previews, and `Esc`/`Enter`/`Tab`/wheel flows complete?
6. **Visual Content Fidelity**: Do images show real thumbnails, colors show
   swatches, and long search hits show context snippets + keyword highlights?

## Reference Files

- [references/interaction-patterns.md](./references/interaction-patterns.md) —
  Load when designing a specific overlay archetype (Quick Paste, tri-state
  capsule, Sticky Note palette, OLE drag-out, smart image-to-path fallback,
  edge-docking, cross-module handoffs, or WYSIWYG settings).
- [references/windows-craft-checklist.md](./references/windows-craft-checklist.md) —
  Load before implementing or auditing Windows/GPUI/PlatformHost details
  (Acrylic contrast traps, `WM_NCHITTEST` resize framing, `WS_EX_NOACTIVATE`
  bounds sequencing, delayed rendering, privacy flags, and pre-ship checks).
