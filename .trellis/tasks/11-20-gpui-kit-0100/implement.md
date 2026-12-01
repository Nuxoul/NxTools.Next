# GPUI Kit 0.10.0 main integration

## Delivery boundary

The deliverable is `D:\Code\NxTools.Next-main` on `main`, retaining product0.7.4 and the current material/window work. The source upgrade at29cca08/feac9b6 supplies a bounded delta against fb04558; it does not replace newer main files. Fork publication is independent and already recorded at d5e37b9cc43d34c7b94ba95f36ef8686abc5493a.

## 1. Establish integration boundaries

- [x] Compare current main, the original upgrade baseline and task delta.
- [x] Read current material/editor/reference contracts and coordinate shared Cargo ownership.
- [x] Require the source release gate to reject the old0.8 graph.
- Preserve all unrelated dirty files, current native preparation, deferred owner callbacks and material task phase order. No reset, stash, broad overwrite or unrelated commit.

## 2. Integrate framework and released APIs

- Import licensed Base/Component0.10 and core/Windows0.3.12 with original published inventories.
- Retain Component notification.rs only; Base exact ordered editor_host.rs/editor_seam.rs/format/markdown.rs/node.rs/state.rs; core scene.rs/style.rs; Windows directx_renderer.rs/events.rs/shaders.hlsl/window.rs.
- Carry UnderBorder, source-over alpha, actual client/frame/cache consistency and live NOACTIVATE. Do not duplicate source-over corrections already present upstream.
- Preserve pinned editor revision31608fa74bdbeca79d9901bf2daa48ea7ecf1ecc, original model/fixtures/assertions and exact reversible compatibility fragments. Only editable import opts into whitespace fidelity; ordinary TextView stays upstream.
- Merge ScrollEvent/source, on_scroll, WindowOptions defaults and static test keys at their existing call sites. Keep material callbacks, hidden creation, placement/focus and generation/cancellation invariants.
- Retain component frame geometry through public identity lookup, one bounded source Textarea viewport and virtual-clock settlement of official Sheet/Dialog motion.
- Update the primary manifest and resolve the existing0.7.4 lock graph without unrelated dependency upgrades. Keep Fast disabled.
- Route current documentation and executable source contracts to0.10/pre0.3.12; preserve historical catalog evidence.

## 3. Verify the primary project

Every Cargo/rustfmt process uses CARGO_BUILD_JOBS=1, CARGO_INCREMENTAL=0, RUSTFLAGS=-C codegen-units=256 and the shared primary target directory. One Cargo process across sessions; no duplicate build after a timeout.

| Check | Concrete failure | Action |
| --- | --- | --- |
| Release gate with independent published source and active Windows tree | Mixed pins, wrong path selection, Fast, lost API or expanded vendor scope | Correct the exact manifest, provenance or approved patch |
| Pinned editor provenance | Changed original source/model or incompatible adaptation | Restore the original boundary or exact reversible compatibility |
| Catalog/spec contracts | Stale current authority or broken reference | Repair task-owned navigation, retaining historical facts |
| Desktop/workspace tests compilation | Released API mismatch in actual main | Adapt the existing owner, preserving behavior |
| Editor, notification, Markdown/preview, input and material regressions | Lost geometry, timeout, passive lifecycle, source or deferred state | Diagnose the concrete failure and fix in scope |
| Windows source-over/UnderBorder/frame fixtures | Wrong live shader, blend descriptors or shared native frame functions | Correct the port or active fixture binding |
| Focused lint and formatting | Task-owned diagnostics or formatting drift | Fix owned fragments only; report existing failures separately |
| Final diff and preservation inspection | Newer/dirty work removed or unrelated graph changed | Restore the preserved work before delivery |

Compiled fixtures do not establish physical IME, mixed-DPI focus, compositor pixels, installed package or human visual acceptance. Record actual primary-project results in outcomes.md; isolated-branch results remain historical evidence.

## 4. Record delivery

- Name the actual primary dependency graph and checks, with remaining failures or deferred native acceptance explicitly separated.
- Preserve the concurrent material task's ownership and current phase.
- No product-origin push, package/install, service operation or product launch.
