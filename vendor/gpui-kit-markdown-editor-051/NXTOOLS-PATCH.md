# NxTools patches on gpui-kit-markdown-editor 0.5.1

Source: `https://github.com/wabzqem/gpui-kit-markdown-editor` at revision `ccaa837a3d4e0ef7a0818a2fd8212e439d72133f` (version `0.5.1`, Apache-2.0). `NXTOOLS-UPSTREAM.json` inventories all 67 original files before patching.

Approved delta is confined to three files:
- `src/element.rs`: adds `BlockEditor::passive(bool)` (default `false`) to omit interactive focus tracking, IME input handling, action listeners, caret reveal, and table/block grips in passive Clipboard and Quick Launch document surfaces, sets `Role::Document`, propagates link clicks in passive mode, and adds `nxtools_passive_tests`.
- `src/cull.rs`: replaces three unstable `usize::isolate_lowest_one()` calls with stable equivalent `i & i.wrapping_neg()` for Rust 1.96 compatibility.
- `src/serialize.rs`: simplifies one clippy `nonminimal_bool` expression in `list_item` (`spread || bare_nested || !is_list || prev_is_list`).

Workspace `Cargo.toml` keeps `default-features = false, features = ["gpui-pre"]` so `syntect` stays disabled while existing Tree-sitter language features and the `gpui-pre` backend remain active.
