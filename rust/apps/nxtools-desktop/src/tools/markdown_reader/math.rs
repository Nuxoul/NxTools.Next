//! Reader-only offline math. TextView owns the source ranges and line breaking;
//! export consumes the same expressions and baseline-relative layout.

mod layout;
mod parse;
mod svg;
mod symbols;
#[cfg(test)]
mod tests;

use gpui_kit::base::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin, markdown_ast::Node,
};
use gpui_kit::{
    AnyElement, App, PathBuilder, Pixels, SharedString, TextAlign, TextStyle, Window, canvas, div,
    point, prelude::*, px,
};

use layout::Ink;

pub(super) fn extensions(base: MarkdownExtensions) -> MarkdownExtensions {
    base.plugin(Math { block: false })
        .plugin(Math { block: true })
}

/// `None` means the caller should escape the original span, including dollars.
pub(super) fn html(latex: &str, display: bool) -> Option<String> {
    let latex = latex.trim();
    let expr = parse::parse(latex, display)?;
    svg::render(&expr, display)
}

struct Formula {
    expr: parse::Expr,
    display: bool,
}

struct Math {
    block: bool,
}

impl MarkdownPlugin for Math {
    fn name(&self) -> &str {
        if self.block {
            "reader-math-block"
        } else {
            "reader-math-inline"
        }
    }

    fn is_block(&self) -> bool {
        self.block
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let source = cx.node_source(node)?;
        let display = source.trim_start().starts_with("$$");
        let tex = match (self.block, node) {
            (false, Node::InlineMath(math)) => math.value.trim(),
            // markdown-rs represents a standalone $$x$$ as a paragraph with
            // one InlineMath child, unlike a multi-line Math fence.
            (true, Node::Paragraph(paragraph)) if display => {
                let [Node::InlineMath(math)] = paragraph.children.as_slice() else {
                    return None;
                };
                math.value.trim()
            }
            (true, Node::Math(math)) => math.value.trim(),
            _ => return None,
        };
        if !display
            && cx
                .source()
                .as_bytes()
                .get(node.position()?.end.offset)
                .is_some_and(u8::is_ascii_digit)
        {
            // A second price can follow immediately, e.g. "$5 $10".
            return None;
        }
        let closed = !display || source.trim().strip_prefix("$$")?.ends_with("$$");
        let expr = if closed {
            parse::parse(tex, display)
        } else {
            None
        };
        if expr.is_none() && !display && parse::prose(tex) {
            // Allow Base's prose pass to preserve formatting between prices.
            return None;
        }
        let raw = SharedString::from(source.to_owned());
        let name = self.name().to_owned();
        let custom = if let Some(expr) = expr {
            let label = expr.to_string();
            MarkdownNode::new(name, Formula { expr, display }).accessibility_label(label)
        } else {
            // In particular, the default unclaimed Math block drops its fences.
            MarkdownNode::new(name, ())
        };
        Some(custom.text(raw.clone()).markdown(raw))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        window: &mut Window,
        _cx: &mut App,
    ) -> Option<InlineElement> {
        let Some(formula) = node.data::<Formula>() else {
            return Some(InlineElement::new(node.as_text().to_owned()));
        };
        let (element, baseline, _) =
            native(formula, context.text_style(), context.font_size(), window);
        Some(InlineElement::new(element).with_baseline(baseline))
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let Some(formula) = node.data::<Formula>() else {
            return div().child(node.as_text().to_owned()).into_any_element();
        };
        let style = window.text_style();
        let em = style.font_size.to_pixels(window.rem_size());
        let (element, _, width) = native(formula, &style, em, window);
        let start = node.source_range().map_or(0, |range| range.start);
        div()
            .id(("reader-math", start))
            .w_full()
            .overflow_x_scroll()
            .py(em * 0.4)
            .child(
                div()
                    .w_full()
                    .min_w(width)
                    .flex()
                    .justify_center()
                    .child(element),
            )
            .into_any_element()
    }
}

fn native(
    formula: &Formula,
    style: &TextStyle,
    em: Pixels,
    window: &Window,
) -> (AnyElement, Pixels, Pixels) {
    let color = style.color;
    let body = layout::typeset(&formula.expr, formula.display, |text, scale| {
        let mut run = style.to_run(text.len());
        run.font.family = "Cambria Math".into();
        let line =
            window
                .text_system()
                .shape_line(text.to_owned().into(), em * scale, &[run], None);
        (line.width() / em, line)
    });
    let baseline = em * body.above;
    let width = em * body.width;
    let height = em * body.height();
    let element = canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            for (x, y, ink) in body.marks {
                let left = bounds.origin.x + em * x;
                let base = bounds.origin.y + baseline + em * y;
                match ink {
                    Ink::Run(line) => {
                        let origin = point(left, base - line.ascent);
                        let height = line.ascent + line.descent;
                        let _ = line.paint(origin, height, TextAlign::Left, None, window, cx);
                    }
                    Ink::Stroke(weight, points) => {
                        let mut stroke = PathBuilder::stroke((em * weight).max(px(0.75)));
                        for (i, (dx, dy)) in points.into_iter().enumerate() {
                            let at = point(left + em * dx, base + em * dy);
                            if i == 0 {
                                stroke.move_to(at);
                            } else {
                                stroke.line_to(at);
                            }
                        }
                        if let Ok(path) = stroke.build() {
                            window.paint_path(path, color);
                        }
                    }
                }
            }
        },
    )
    .w(width)
    .h(height)
    .flex_none()
    .into_any_element();
    (element, baseline, width)
}
