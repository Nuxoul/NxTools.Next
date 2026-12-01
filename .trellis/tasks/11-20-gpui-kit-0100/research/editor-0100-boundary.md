# Pinned editor / Kit 0.10.0 semantic boundary

## Recorded upgrade regression

The initial0.10 integration ran the original editor library suite with230 passed and4 failed. The same original suite passed234/234 at the prior product baseline. Failing assertions were retained:

- `tests::props::prop_round_trip_after_edits`: seed4 serializes a nested list containing `delta  zetaalpha`; reparsing collapsed the two spaces and changed the document signature.
- `tests::view::d20_clicks_in_aligned_cells_land_where_the_text_is`: next-cell text clicks resolved to the preceding cell.
- `tests::view::d20_grips_and_hits_match_cells_for_aligned_uneven_wrapped_tables`: adjacent reconstructed columns did not meet.
- `tests::view::d20_grips_follow_resize_and_scroll`: the geometry mismatch survived scroll/resize.

## Verified source boundary

Base0.10 `text/format/markdown.rs::{collapse_white_space,normalize_inline_boundaries,parse_paragraph}` normalizes ordinary display text. `editor_host::parse_markdown` also feeds the pinned editor's `import.rs::parse_document`, so this is an editable-document import boundary.

Base `text/node.rs` now aligns table content through flex-column `items_center/items_end`. TextLayout hit testing follows actual painted text. `LeafGeometry::bounds` describes text pieces rather than the complete table cell. The pinned `frame.rs::layout_tables` and `LeafGeom::row_shift` assumed the former content-box contract and inferred column slack from text geometry.

## Approved compatibility

The editor remains revision31608fa74bdbeca79d9901bf2daa48ea7ecf1ecc, with its original model, fixtures and assertions. Base's exact ordered scope is `text/editor_host.rs`, `text/editor_seam.rs`, `text/format/markdown.rs`, `text/node.rs`, `text/state.rs`. Original published hashes remain the source baseline; independent published-source comparison is mandatory.

Only `editor_host::parse_markdown` opts into `preserve_editor_whitespace:true`. Ordinary TextView keeps upstream0.10 semantics; state.rs adds exactly one false initializer. `LeafGeometry::table_cell_bounds()` exposes actual column slack/dividers and row frames. `table_cell_content_bounds()` resolves content boxes from final Div padding/border. Text position/index already reflect actual alignment.

Editor frame.rs consumes actual grid boxes, horizontal content bounds and vertical text bounds, without row_shift. element.rs drops only the former alignment/padding/right inference parameters. Six readable exact fragments in `tests/architecture/markdown-editor-frame-0100.json` reverse to the original frame digest; element reverses to the original approved passive baseline. No opaque replacement baseline is introduced.

## Verification evidence

The compatible source branch passed the unchanged d20 suite11/11, complete editor library234/234 and Base editor-host20/20, including `editor_import_preserves_whitespace_without_changing_text_view`. These are recorded source-branch results. Actual primary-project reruns are reported in [outcomes](../outcomes.md), separately from native IME/DPI/physical interaction acceptance.
