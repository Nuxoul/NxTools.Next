# GPUI Kit 0.12.0 release and compatibility index

## Current authority
The user-approved 2026-12-03 upgrade selects exact Kit 0.12.0 with coherent Base/Component/macros/Assets 0.12.0 and default `gpui-pre` 0.3.15 (`GPUI Fast` remains disabled). NxTools consumes published crates.io archives plus five narrow local path patches: Component (1 file), Base (2 files), core `gpui-pre` (5 files), `gpui-pre-macros` (1 file), and Windows `gpui-pre-windows` (7 files). The maintained https://github.com/Nuxoul/gpui-kit fork is synced to `v0.12.0` (`536a75ab307fbfefff02cd29c91f945a7268f19f`) and preserves the same `notification.rs` extensions separately from workspace resolution. Earlier [0.10.0](gpui-kit-0100.md), [0.8.0](gpui-kit-080.md), [0.7.1](gpui-kit-071.md) and the 79-page component catalog remain historical evidence, not current version pins or a new visual audit.

## Verified release
GitHub stable `v0.12.0` was published 2026-11-30; the annotated tag peels to `7fa360ad951364126c9d76b4842e2765b054c19f`. The published Kit 0.12.0 manifest binds `gpui-pre` / `gpui-pre-macros` / `gpui-pre-platform` / `gpui-pre-windows` 0.3.15 and aligns `windows` 0.62, `resvg` 0.49, `itertools` 0.14, `notify` 9.0, `AccessKit` 0.25.2, and `jiff` 1.x. All five patched crates.io archives were verified against crates.io API checksums (none yanked) and recorded in `NXTOOLS-UPSTREAM.json`. Rust software retains Apache-2.0 licenses. No registry source is edited.

## Released API and product compatibility
| Boundary | Verified 0.12.0 / 0.3.15 source/API | Required preservation |
| --- | --- | --- |
| `IntoElement` blanket | `gpui-pre` 0.3.14+ provides `impl<E: Element> IntoElement for E` | Drop duplicate manual `impl IntoElement` on custom `Element` types (`VirtualizedTableBody`); non-`Element` `Plot` adapters retain `PlotElement` conversion. |
| Centered windows | `gpui-pre` `WindowBounds::centered(Option<DisplayId>, Size<Pixels>, &App)` | Pass `None` display id at existing centered window sites without changing placement or focus policy. |
| Time / Calendar | `gpui-base` `TimeFieldState` / `CalendarState` use `jiff::civil::Time` / `Date` | Convert minute-of-day settings cleanly via `jiff::civil::Time` in Download schedule and Blue Light Filter settings; preserve validation and UX. |
| Markdown CJK & cache | `gpui-base` 0.12.0 `#4123` CJK soft-break join, `#4013` panic-to-plain-text fallback, `#4000` retained-layout sweep fix | Ordinary `TextView` retains upstream 0.12.0 behavior; `src/text/inline.rs` requires no local patch. |
| Markdown editor host | `gpui-base` `text::editor_host` and `gpui-kit-markdown-editor` 0.5.1 (`ccaa837a3d`) | Editor 0.5.1 natively matches 0.12.0 whitespace folding and aligned table geometry; Base `editor_host.rs`, `editor_seam.rs`, and `state.rs` return to pristine upstream. |
| Notification | `gpui-component` 0.12.0 `src/notification.rs` + upstream `#3577` modal ordering & `.detach()` system dismissal | Retain `Notification::duration` and `Notification::header_action` before original Close with existing hover/focus visibility and exit omission. |
| Windows activation & materials | `gpui-pre-windows` 0.3.15 `src/events.rs` (`WM_MOUSEACTIVATE`, `WM_WINDOWPOSCHANGING` cloak, `handle_presentability_changed`), `directx_devices.rs` (`IDXGIDevice3::Trim`), `directx_renderer.rs`, `platform.rs` (VSync `if presentable` redraw gate & all-hidden DXGI trim), `shaders.hlsl`, `window.rs` | Preserve live `WS_EX_NOACTIVATE`, `UnderBorder = 2`, source-over `INV_SRC_ALPHA`, DComp corner clip, restored-margin frame consistency, VSync idle redraw suppression, and all-hidden DXGI memory trim. |
| Rust 1.96.0 pin | `gpui-pre-macros` 0.3.15 `trim_prefix`, `gpui-pre` 0.3.15 `std::mem::DropGuard` | Keep repository pinned to Rust 1.96.0 (matching archive SFX standard-library notices) using equivalent `strip_prefix(' ').unwrap_or(&line)` and private `LocalDropGuard`. |

## Carried framework patches (1 / 2 / 5 / 1 / 7 files)
- `repo:vendor/gpui-component-0120/NXTOOLS-PATCH.md`: only `src/notification.rs` (`duration` + `header_action`, matching `Nuxoul/gpui-kit` `536a75ab`).
- `repo:vendor/gpui-base-0120/NXTOOLS-PATCH.md`: only `src/text/format/markdown.rs` (chunked row batching for `>= 128`-row top-level GFM tables) and `src/text/node.rs` (candidate-screened column sizing and `VirtualizedTableBody` for `> 64`-row read-only non-editor tables). `editor_host.rs`, `editor_seam.rs`, `inline.rs`, and `state.rs` are unmodified upstream 0.12.0.
- `repo:vendor/gpui-pre-0315/NXTOOLS-PATCH.md`: `Cargo.toml` (pruned `image` decoders to `bmp`/`gif`/`ico`/`jpeg`/`png`/`rayon`/`webp`), `src/app.rs` (`LocalDropGuard` Rust 1.96 compat), `src/elements/list.rs` (`set_estimated_item_height`), `src/scene.rs` (`UnderBorder = 2`), and `src/style.rs` (`BorderStyle::UnderBorder` coverage compensation).
- `repo:vendor/gpui-pre-macros-0315/NXTOOLS-PATCH.md`: only `src/derive_inspector_reflection.rs` (one-line Rust 1.96 `strip_prefix` replacement).
- `repo:vendor/gpui-pre-windows-0315/NXTOOLS-PATCH.md`: `Cargo.toml` (pruned `image` decoders + `Win32_Graphics_Dxgi`), `src/directx_devices.rs` (`DirectXDevices::trim`), `src/directx_renderer.rs`, `src/events.rs`, `src/platform.rs` (VSync `if presentable` `RedrawWindow` gate + `WM_GPUI_TRIM_DXGI_DEVICE`), `src/shaders.hlsl`, and `src/window.rs`.

## Editor and verification gates
The unified Markdown document/editor backend is upgraded to `gpui-kit-markdown-editor` 0.5.1 (`ccaa837a3d4e0ef7a0818a2fd8212e439d72133f`) at `vendor/gpui-kit-markdown-editor-051` with `default-features = false, features = ["gpui-pre"]` and only 3 patched files (`src/element.rs` passive mode, `src/cull.rs` 3 stable lowbits, `src/serialize.rs` 1 clippy boolean); see [editor provenance](markdown-editor.md).

Run `python tests/architecture/gpui-release-contracts.py`, `python tests/architecture/markdown-editor-contracts.py`, `python tests/architecture/gpui-component-catalog.py`, and `python tests/architecture/spec-contracts.py`. These source/lock/provenance gates do not replace compiled regressions, native Windows verification, or visual acceptance.
