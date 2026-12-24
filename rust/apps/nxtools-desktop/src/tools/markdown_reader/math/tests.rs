use std::sync::Arc;

use gpui_kit::base::text::editor_host::{BlockNode, parse_markdown};

use super::*;

fn blocks(source: &str) -> Vec<BlockNode> {
    parse_markdown(source, Arc::new(extensions(MarkdownExtensions::default())))
        .expect("parse reader markdown")
}

#[test]
fn text_view_retains_utf8_spans_and_leaves_code_escapes_and_prices_alone() {
    let source = r"中文 **$x_i^2$** `$x$` \$x\$ and $5 and $10";
    let parsed = blocks(source);
    let BlockNode::Paragraph(paragraph) = &parsed[0] else {
        panic!("expected an ordinary paragraph");
    };
    let mut objects = paragraph
        .children()
        .iter()
        .filter_map(|run| run.as_custom());
    let formula = objects.next().expect("inline math object");
    assert_eq!(
        &source[formula.source_range().expect("formula source span")],
        "$x_i^2$"
    );
    assert_eq!(formula.as_markdown(), "$x_i^2$");
    assert!(formula.data::<Formula>().is_some());
    assert!(objects.next().is_none());
    let text: String = paragraph.children().iter().map(|run| run.text()).collect();
    assert!(text.contains("$5 and $10"));
}

#[test]
fn single_line_and_fenced_display_are_blocks_without_stealing_code_fences() {
    for source in ["$$x^2$$", "$$\n\\sum_{i=1}^n i\n$$"] {
        let parsed = blocks(source);
        let BlockNode::Custom { node, .. } = &parsed[0] else {
            panic!("not a display: {source}");
        };
        assert!(node.data::<Formula>().expect("display formula").display);
        assert_eq!(node.source_range(), Some(0..source.len()));
        assert_eq!(node.as_markdown(), source);
    }
    assert!(matches!(
        blocks("```math\n$x$\n```")[0],
        BlockNode::CodeBlock(_)
    ));
}

#[test]
fn display_and_inline_exports_use_offline_layout_and_escape_text() {
    let inline = html(r"\frac{\alpha_i^2}{\sqrt[3]{1+x}}", false).expect("render inline fraction");
    assert!(inline.contains("<svg") && inline.contains('α'));
    assert!(inline.matches("<polyline").count() >= 2);
    assert!(inline.contains("vertical-align"));
    assert!(inline.contains("aria-label=\"(α_(i)^(2))/(√[3](1+x))\""));
    assert!(!inline.contains(r"\frac") && !inline.contains(r"\sqrt"));
    let display = html(
        r"\lim_{n\to\infty}\sum_{k=1}^n\int_0^1\left(\begin{matrix}a&b\\c&d\end{matrix}\right)dx",
        true,
    )
    .expect("render display equation");
    for token in ["lim", "∞", "∑", "∫", "display:block"] {
        assert!(display.contains(token), "missing {token}");
    }
    let escaped = html(r#"\text{<script>"&}"#, true).expect("render escaped text");
    assert!(escaped.contains("&lt;script&gt;") && escaped.contains("&amp;"));
    assert!(!escaped.contains("<script>") && !escaped.contains("href="));
}

#[test]
fn unsupported_or_malformed_tex_never_yields_a_partial_formula() {
    for tex in [
        "5 and",
        "19.95 to",
        "5到",
        "20–",
        "PATH and",
        "x^^2",
        "x^",
        "x}",
        r"\frac{x}",
        r"\left(x",
        r"\begin{pmatrix}1&2\end{matrix}",
        r"\input{file}",
    ] {
        assert!(html(tex, false).is_none(), "{tex}");
    }
    assert!(html(&format!("{}x", r"\sqrt".repeat(100)), true).is_none());
    assert!(html(&"x+".repeat(5000), true).is_none());
    let source = "$$\n\\unknown{x}\n$$";
    let parsed = blocks(source);
    let BlockNode::Custom { node, .. } = &parsed[0] else {
        panic!("lost the original delimiters");
    };
    assert_eq!(node.as_text(), source);
    assert!(node.data::<Formula>().is_none());
}

#[test]
fn fraction_scripts_and_limits_have_distinct_baselines() {
    let expr =
        parse::parse(r"\frac{x^2}{y_i}+\sum_{a}^{b}", true).expect("parse scripted expression");
    let body = layout::typeset(&expr, true, |text, em| (em, text.to_owned()));
    let at = |symbol: &str| {
        body.marks
            .iter()
            .find_map(|(x, y, ink)| match ink {
                Ink::Run(run) if run == symbol => Some((*x, *y)),
                _ => None,
            })
            .expect("formula stroke")
    };
    assert!(at("2").1 < at("x").1 && at("x").1 < at("y").1 && at("y").1 < at("i").1);
    assert!(at("b").1 < at("∑").1 && at("∑").1 < at("a").1);
    assert!((at("a").0 - at("b").0).abs() < 0.001);
}
