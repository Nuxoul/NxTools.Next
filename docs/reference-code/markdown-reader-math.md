# Offline formulas in Markdown Reader

[Reader ownership and export](markdown-reader.md) remain unchanged. The reader adds `$…$` and `$$…$$` to Preview, Split and the frozen HTML used for HTML/PDF. Source, code spans, fenced code and escaped dollars remain Markdown. There is no legacy standalone NxTools reader.

## Reference and composition

- `D:\Code\Winc-dev\crates\winc-preview\src\markdown.rs:934–939` separates inline and display events, retaining source; `markdown/math.rs:11–17` bounds recursive parsing. `winc-typeset/src/math.rs:110–146` lays out relative to a math axis, `inline.rs:186,378` includes the formula above and below the line baseline, and `block.rs:114–143` centers the display and retains TeX for copy/find. The reader uses its own bounded common-TeX subset. Winc's fenced-code reinterpretation and editor gestures do not apply.
- Kit Base 0.12.0 `TextView::markdown_extensions` → `text/markdown_ext.rs:385–413,475–479`: two `MarkdownExtensions::plugin` registrations, one inline, one `is_block`. `format/markdown.rs:563–592,1460–1465,1846–1847` checks inline claims before prose reparsing and assigns original byte spans, including fragment offsets. `editor_host::parse_markdown` must use the same plugins for the viewport projection. `InlineMath` with a double-dollar source is display style; a paragraph containing only that node becomes a centered block, as does a closed `Math` fence. Other inline formulas use `InlineElement::with_baseline` with the inherited size/color. Display uses the body size, centered with local horizontal overflow. Native GPUI text shaping and canvas strokes are content inside these slots, not new controls.
- Both outputs use the same grammar, relative sizes, boxes and strokes. Native glyph advances come from `WindowTextSystem::shape_line`; standalone HTML uses inline SVG with escaped text, explicit advances and local math-font fallbacks. No runtime, remote resource, new window, focus owner, entity callback or asynchronous work. The existing document revision, selection, cancellation and export diagnostics own the operation; there are no per-formula logs.

## Limits

Ambiguous prices and prose stay literal. Unsupported commands, malformed expressions and oversized formulas retain source rather than partially rendering. Export replaces only recognized mdast ranges and escapes rejected source with delimiters. This is not macro expansion or a complete TeX engine; native and browser font metrics can differ.
