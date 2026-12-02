# NxTools Windows patch on gpui-pre-windows 0.3.15

The published `gpui-pre-windows` 0.3.15 archive has SHA256 `b0613af77cece0b3ed9086a77a4f799010ff9f0ce2be32766e5eea738a7c1858`. `LICENSE-APACHE` is retained. `NXTOOLS-UPSTREAM.json` inventories the original published files. The matching core is `gpui-pre` 0.3.15; GPUI Fast is disabled.

The approved delta is limited to these four files:
- `src/directx_renderer.rs`: includes the existing project GPU regressions under `cfg(test)`, and `DirectComposition::sync_corner_clip` applies a soft-antialiased `IDCompositionRectangleClip` when the window sets the `NxTools.DCompCornerRadiusPx` HWND property (clearing the clip when `0` or unset, e.g. Windows 11 or maximized). Released blend states retain `INV_SRC_ALPHA` for destination alpha.
- `src/events.rs`: refreshes restored margins at real `WM_WINDOWPOSCHANGED` before default move/size callbacks; custom normal/fullscreen/maximized frames and eight-edge resizing remain consistent; `WM_MOUSEACTIVATE` reads live `WS_EX_NOACTIVATE` set by the C# Windows adapter; `WM_WINDOWPOSCHANGING` carrying `SWP_SHOWWINDOW` for hidden non-opaque windows cloaks through the first frame and reveals via a 34 ms timer; upstream `handle_presentability_changed` is preserved.
- `src/shaders.hlsl`: `UnderBorder = 2` compensates background coverage for the later unchanged solid border without changing foreground, masks, child order or the SDF footprint.
- `src/window.rs`: measures restored nonclient margins with `ClientToScreen`, uses inverse client/window bounds conversions, seeds initial viewport/origin from actual created client instead of `CW_USEDEFAULT`, exposes Client decorations for custom-caption windows, and prevents maximized/minimized/fullscreen geometry from overwriting the restored margin cache. Includes owned-HWND regressions under `cfg(test)`.

Source and provenance gate: `python tests/architecture/gpui-release-contracts.py`.
