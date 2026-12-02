# NxTools Base 0.12.0 large-table performance patch

Source: published `gpui-base` 0.12.0 (Apache-2.0). Archive SHA256: `0296d93e971b951da67b429d718f38aee2779e14d0dd400fe40ee52e69475d90`. `NXTOOLS-UPSTREAM.json` records the original archive and per-file identities.

Because `gpui-kit-markdown-editor` 0.5.1 natively matches `gpui-base` 0.12.0 whitespace folding and table layout, and `gpui-base` 0.12.0 includes upstream `#4000` (skipping retained-layout sweeps while all states stay alive) and `#4123` (CJK soft-break joining), `editor_host.rs`, `editor_seam.rs`, `inline.rs`, and `state.rs` require no local patches.

Only two implementation files differ from published `gpui-base` 0.12.0:
- `src/text/format/markdown.rs`: adds `parse_mdast` / `parse_mdast_chunked` row batching for large top-level GFM tables (`>= 128` rows) to avoid `markdown-rs` v1.0 `EditMap::add_impl` O(cells^2) blowup while preserving exact AST positions and upstream panic-to-plain-text fallback.
- `src/text/node.rs`: adds candidate-screened column width measurement (`measure_table_text_columns`) and viewport-virtualized row rendering (`VirtualizedTableBody`) for large read-only tables (`> 64` rows, non-editor tables); ordinary tables (`<= 64` rows) and editor tables retain upstream rendering.
