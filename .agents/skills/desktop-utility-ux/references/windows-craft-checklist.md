# Windows & GPUI Craft Checklist

Concrete engineering invariants for Windows desktop UI surfaces (Rust state +
GPUI rendering + C# PlatformHost native adapters). Check these before writing
and before shipping any overlay, popup, card, or control.

## 1. Material & Contrast (Solid + Acrylic, Light + Dark)
- **Never use `theme.canvas` as foreground ink**: Under frosted/Acrylic modes,
  `canvas` (`colors.background`) has `alpha == 0.0` to let the backdrop through.
  Any text or icon colored with `theme.canvas` becomes 100% invisible.
  - Use `theme.accent_foreground` (`colors.primary_foreground`, always `a == 1.0`)
    on `theme.accent` and saturated status fills (`theme.success`, etc.).
  - Never create semi-opaque fills by mutating `theme.canvas.a` — in Acrylic its
    RGB channels are `0x000000`, which turns light-mode overlays black. Fall back
    to `theme.surface_raised` (`colors.popover`) when `theme.canvas.a == 0.0`.
- **Wire every transient/floating window to the global material runtime**:
  Register auxiliary windows (`StickyNote`, `QuickPaste`, `Capsule`, `Preview`)
  with `MaterialSurface::Transient` and observe theme/material globals so
  switching Acrylic/Solid or Light/Dark updates them live.
- **Keep resting decorative accents quiet**: Zero-count heatmap buckets,
  unselected tracks, and empty states must use low-alpha neutral ink, never
  saturated green/accent fills.

## 2. Window Framing, Resize & Focus Boundaries
- **Borderless `WindowKind::PopUp` + `is_resizable` trap**: Enabling
  `is_resizable: true` on `WindowKind::PopUp` causes Windows `WM_NCHITTEST` to
  claim an ~8 DIP `HTTOP`/`HTTOPRIGHT` frame that swallows top-right header
  button clicks. Keep `is_resizable: false` and place explicit 8-direction
  `BeginWindowResize` (`SC_SIZE` `0xF001..0xF008`) hit strips strictly clear of
  interactive header buttons.
- **Non-activating auxiliary window creation sequence**:
  1. Open hidden (`show: false`).
  2. Apply `WS_EX_NOACTIVATE` via the C# Windows adapter.
  3. Apply final physical device-pixel bounds atomically (`SetWindowBounds`).
  4. Show the window (`SetWindowVisibility(true)`).
  Never assume a hidden GPUI window starts at valid native coordinates (it may
  still carry `CW_USEDEFAULT`).
- **Preserve foreground focus**: Non-activating popups (`Quick Paste`, hover
  preview, edge capsules) must never steal keyboard focus from the target app.
  When an auxiliary window must be created alongside an active search panel,
  explicitly restore primary HWND and GPUI input focus after first creation.

## 3. Pointer Transitions, Hover Stability & Entity Re-Entrancy
- **Hover-to-preview bridge timing**: Keep leave-dismiss delays generous
  (`~250–300ms`), guard dismissal with `!pointer_inside`, and reinforce
  `pointer_inside` idempotently on `on_mouse_move` inside the preview root.
  Never dismiss an active preview solely because the pointer passed across a
  scrollbar or edge gap on the way to the preview.
- **Zero synchronous GPUI entity re-entrancy**: An entity callback must never
  synchronously update another entity/app that can call back into the currently
  leased entity (including cache-hit paths). Update local view state inline and
  defer cross-entity commands via `cx.defer(...)`.
- **Dedicated STA thread for OLE drag-and-drop**: Cancel the source HWND's
  pointer capture and confirm the initiating mouse button is still pressed
  before entering `Ole32.DoDragDrop` on a dedicated STA worker so the serial
  IPC reader and UI event loop remain responsive.

## 4. Layout & Width Hygiene
- **Reserve real width for right-side action rails**: Calculate exact action pill
  width (e.g., `20px` pill height, `18px` buttons, `12px` icons, `1px` gaps) and
  constrain left titles/source labels with `min_w_0().flex_1().truncate()` plus
  explicit right padding so titles never collide with hover buttons at minimum
  window width.
- **Clamp displayed titles on small floating windows**: Truncate sticky/capsule
  titles to a short character budget (`~8–12` chars + ellipsis) and enforce
  `max_w` + `truncate()` so resizing narrower never merges left and right bars.
- **Prefer crisp unified monochrome icon sets** (e.g., Lucide via `IconName`)
  with consistent stroke weight and size (`12–14px` in compact bars) rather than
  mixing mismatched icon libraries.

## 5. Privacy & OS Integration Hygiene
- **Respect transient/sensitive clipboard markers**:
  - On capture, ignore items flagged with
    `ExcludeClipboardContentFromMonitorProcessing` or
    `CanIncludeInClipboardHistory == 0` so password managers never leak into
    history.
  - On internal synthetic writes (paste injection, delayed-render probes), set
    those same markers so third-party monitors and Windows `Win+V` stay quiet.
- **Terminal-aware paste shortcuts**: Detect terminal hosts (PuTTY, mintty,
  Xshell, SecureCRT, MobaXterm, etc.) and switch `Ctrl+V` → `Shift+Insert`
  automatically while preserving conflict checks.

## 6. Pre-Ship Six-State Verification Gate

Before declaring any desktop UI/interaction task complete, verify and record:

| Check | What to Confirm |
|---|---|
| 1. Cold / empty state | Idle surface stays unobtrusive; zero-use indicators stay neutral |
| 2. Acrylic + Solid (Light & Dark) | Frosted backdrop renders; selected text/icons have `alpha == 1.0` and ≥ 4.5:1 contrast |
| 3. Minimum window width | No overlapping header/card controls; graceful truncation or icon-only switch |
| 4. Cursor & multi-monitor edges | Popups flip quadrants cleanly near right/bottom edges; no inter-monitor seam traps |
| 5. Hitboxes & keyboard flow | Header buttons do not trigger drag/resize; `Esc` / `Enter` / wheel / shortcuts all work |
| 6. Automated boundary tests | Regression test covers hitboxes/non-overlap, state transitions, and Acrylic foreground opacity |
