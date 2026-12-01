# GPUI Kit 0.10.0 migration design

## Boundary
The behavior gap is upstream framework fixes absent from the product's pinned 0.8.0/pre 0.3.9 graph. This task updates that graph and adapts released APIs while preserving the product's state, layout, lifecycle and native operation owners. It is not a surface redesign or a new runtime architecture.

Implementation targets the actual primary project `D:\Code\NxTools.Next-main` on `main`, preserving product0.7.4, commit a712ce7 and all concurrent material/window work. Integrate only the tested delta against fb04558 into current live files; do not overwrite the main tree from the isolated source branch. Share one Cargo job across sessions and preserve unrelated dirty changes without staging or resetting them.

## Published sources and fork
- GitHub latest stable and crates.io Kit/Base/Component/Assets all resolve to 0.10.0 on 2026-11-20. Release: https://github.com/longbridge/gpui-kit/releases/tag/v0.10.0 (published 2026-11-16).
- Annotated tag object `4e015e9e26e137e020ebc0c4fecf9ce5e0889668` peels to release commit `f697c3133d55c64fa8a5b67926147fb3dadd276d`.
- Exact published Kit Cargo.toml pins gpui-pre/macros/platform to 0.3.12. Do not substitute 0.3.13. Fast stays disabled.
- Fork `https://github.com/Nuxoul/gpui-kit` main is `edffc53bf292487a26039a3db435c3d1482770de`: four downstream commits, 235 upstream commits to the selected tag. Merge the stable tag normally into an integration branch, resolve only actual notification conflicts, retain both histories, then normal fast-forward push to fork main after verification. No force push. Check remote state before publication.
- NxTools continues to consume published crates plus local patches, independently of the fork merge. No product Git dependency on fork main.

Published archives downloaded and compared to crates.io version checksums; all are not yanked:

| Crate | Version | Archive SHA256 |
| --- | --- | --- |
| gpui-kit | 0.10.0 | 228cc61c0a71c4908af2e903807a81d2deabc03ec0be7f22189d43cf552af098 |
| gpui-base | 0.10.0 | 4f4e5aff50636223b268a687ad5788ec54fa77c8e57ca9e53d158f19e0425d95 |
| gpui-component | 0.10.0 | 607c90f6985ac2b96e54102338994eaea143aff521375c6f9e7fc7ecb3ba3646 |
| gpui-kit-assets | 0.10.0 | 655474e0a0069db561d7d4029f84de59e41c0f1afff2301b23e00329968d3148 |
| gpui-pre | 0.3.12 | 29db89613527079737f53752eab27fb65c9a7dd94979256c65a0e590c9fd34d8 |
| gpui-pre-windows | 0.3.12 | 7201762420222d5b5ce5bdf0056996199212a3349bfb2457a3a0238c688681f3 |

The per-file provenance manifests remain executable inputs to existing source-delta gates, not unused checksum artifacts. Required published inputs are recoverable from immutable version URLs; session scratch is only a cache.

## Files and compatibility
1. Root Cargo.toml/Cargo.lock: exact Kit0.10.0 and core/Windows0.3.12, with local Component0100/Base0100/core0312/Windows0312 patches. Preserve product0.7.4 and non-framework lock edges.
2. New licensed vendors retain original published per-file provenance. Exact implementation scopes are Component notification.rs; Base text/editor_host.rs, text/editor_seam.rs, text/format/markdown.rs, text/node.rs, text/state.rs; core scene.rs/style.rs; Windows directx_renderer.rs/events.rs/shaders.hlsl/window.rs. Preserve UnderBorder, source-over alpha, actual client/frame/restored cache and live NOACTIVATE. Existing upstream source-over fixes remain upstream code.
3. The editor stays at revision31608fa74bdbeca79d9901bf2daa48ea7ecf1ecc. Exact reversible adaptations cover normal/dev Kit/pre pins, two secondary(cx) calls,28 equivalent static shortcut expressions, task_marker:None, two context-based modifier fixtures and renderer-owned table geometry. Original source hashes, model, fixtures and assertions remain. Base editable import alone opts into whitespace fidelity; ordinary TextView keeps upstream semantics. Grid/content bounds come from actual table cells, not inferred alignment shifts.
4. Product/test API call sites: published pre 0.3.12 `interactive.rs::ScrollEvent` replaces deprecated `ScrollWheelEvent`, adds `source: ScrollSource` (default `Pointer`), and emits `PlatformInput::Scroll`. Rename actual API uses required by strict lint/compilation and give the eleven complete explicit pointer constructors the required source/default; do not otherwise rewrite the other 59 Default-based constructors or redesign scrolling. `platform/keystroke.rs::Modifiers::secondary` now takes `&App`. Adapt any further compiler-proven incompatibility at its existing owner. See research/compatibility.md for exact sites and tests.
5. Active contracts and documentation: update release/editor/catalog gates and active lifecycle vendor paths, add `docs/reference-code/gpui-kit-0100.md`, route AGENTS/spec/index/table/viewer current authority to it, retain dated 0.8.0 and 0.7.1 evidence as historical. New verified entry points/call chains belong in the release note before implementation.

## Preserved invariants
- Notification duration snapshots on admission; unconfigured timeout stays 5 seconds, product setting remains 1–60/default 6; `autohide(false)` is persistent. Official NotificationList/ToastManager is the sole clock/pause/stack/exit owner.
- `header_action` remains optional, precedes original Close, stays visible while the header has keyboard focus, disappears during Ending, and retains the existing XSmall ghost controls. Preserve upstream 0.10.0 logical spacing, Close accessible name and `fully_visible_bounds` fix. No custom body action substitute or separate clipboard transport.
- WindowsWindowInner::handle_msg interprets live C#-owned WS_EX_NOACTIVATE on every WM_MOUSEACTIVATE. The approved material amendment retains normal resize styles, shared NCCALCSIZE boundaries, actual restored margins, inverse frame/client conversions and final native client dimensions; no style stripping or second placement owner.
- Rust owns state/layout and generations; C# owns native style/bounds/foreground; GPUI owns rendering. Auxiliary preview creation remains hidden -> noactivate -> final pixel bounds/readback -> frame -> reveal; reuse one HWND. Primary search stays activating and its input focus is restored after initial preview creation.
- Passive Markdown never installs interactive focus/IME/caret/grips; interactive editor still edits. Original immutable source bytes, save/cancel generations, bounded text projection/image policy and failures remain. No IO in render.
- Entity callbacks only update local state synchronously and defer cross-owner work to the next application turn, including cache-hit paths. Cancellation/stale ACK cannot reveal or focus a replacement window.
- Existing correlated operation diagnostics are retained. The dependency upgrade adds no user-facing operation and no pointer/frame/byte-tick diagnostics.

## Component selection record
Requested shape and visible variants/sizes are unchanged. Official 0.10.0 Notification/List/Toast remains the notification compound; header controls are XSmall ghost. Public Input/InputGroup/Settings/Form/ListItem/Toolbar and editor_host retain the original product owners. Recheck exact 0.10.0 Toolbar/Button parent adaptation; outlined header actions must retain visible official boundaries. Historical component inventory is not a new website/visual audit.

## Rollout and rollback
Integrate and verify the primary project in place, preserving the concurrent material task's phase and ownership. No product-origin push, Release package, installation, product launch or service operation. The maintained fork is published separately. No data migration, key or ledger change is involved.

## Acceptance limits
Source gates and synthetic compiled GPUI tests are distinct from real Windows IME, physical selection/scroll/drag, passive HWND activation, DPI, accessibility provider, installed package and user visual acceptance. Those require separately authorized native interaction and are reported as deferred, not passed.
