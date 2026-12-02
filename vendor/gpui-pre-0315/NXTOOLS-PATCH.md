# NxTools contour and list patch on gpui-pre 0.3.15

The published `gpui-pre` 0.3.15 archive has SHA256 `933811cd383807da1024c6804f7edc070075d2459c36b2f6981e159f11407086`. `LICENSE-APACHE` is retained. `NXTOOLS-UPSTREAM.json` inventories the original published files. The matching framework uses Kit/Base/Component/Assets 0.12.0 with GPUI Fast disabled.

The approved delta changes `src/app.rs`, `src/elements/list.rs`, `src/scene.rs`, and `src/style.rs`:
- `src/app.rs`: replaces unstable `std::mem::DropGuard` in `GpuiBorrow` with an equivalent private `LocalDropGuard` so the repository retains its pinned Rust 1.96.0 toolchain without changing `GpuiBorrow`'s public API or drop semantics.
- `src/elements/list.rs`: adds `ListState::set_estimated_item_height` so large virtualized documents (such as the Markdown reader) can opt into visible-only lazy measurement with a persistent estimated height hint that survives `reset`, `splice`, and width changes without altering default `ListState` or `measure_all` behavior for existing callers.
- `src/scene.rs` and `src/style.rs`: `UnderBorder = 2` marks the background quad for a visible solid border and carries the actual border widths and color. The companion Windows shader compensates background coverage for the unchanged foreground border without changing the SDF footprint. Dashed and absent borders, child order, masks, shadows and layout retain their existing paths.

Source and provenance gate: `python tests/architecture/gpui-release-contracts.py`.
