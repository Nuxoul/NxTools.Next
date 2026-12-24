use super::export::standalone;

#[test]
fn markdown_reader_html_export_is_offline_and_does_not_write_source() {
    let dir = tempfile::tempdir().expect("create HTML export fixture directory");
    let path = dir.path().join("reference.md");
    let src = "# 中文标题\n\n| A | B |\n| --- | --- |\n| a | b |\n\n![local](local.png)\n\n![remote](https://example.invalid/remote.png)\n\n<script>throw new Error()</script>\n";
    std::fs::write(&path, src).expect("write HTML export source fixture");
    image::RgbImage::new(1, 1)
        .save(dir.path().join("local.png"))
        .expect("save local PNG export fixture");
    let html = standalone(&path, src).expect("export standalone offline HTML");
    assert!(html.contains("<h1 id=\"中文标题\">中文标题</h1>"));
    assert!(html.contains("href=\"#中文标题\""));
    assert!(html.contains("<table>"));
    assert!(html.contains("<img src=\"data:image/png;base64,"));
    assert!(!html.contains("<img src=\"https://"));
    assert!(!html.contains("<script>"));
    assert_eq!(
        std::fs::read_to_string(&path).expect("read unchanged export source"),
        src
    );
}

#[test]
fn markdown_reader_large_gfm_table_exports_linearly_with_alignments_and_xss_safety() {
    let dir = tempfile::tempdir().expect("create large table export dir");
    let path = dir.path().join("large-table.md");
    let mut src = String::from(
        "# 大表格导出\n\n```markdown\n| Not | Table |\n| --- | --- |\n| raw | code |\n```\n\n| Key | Value | Notes |\n| :--- | :---: | ---: |\n",
    );
    for row in 0..800 {
        src.push_str(&format!("| row-{row} | **val-{row}** | note \\| {row} |\n"));
    }
    src.push_str("| xss | <script>alert(1)</script> | safe |\n\n## 尾节\n");
    std::fs::write(&path, &src).expect("write large table fixture");

    let started = std::time::Instant::now();
    let html = standalone(&path, &src).expect("export large GFM table HTML");
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(3),
        "800-row table HTML export must run in linear time (took {elapsed:?})"
    );
    assert!(html.contains("<table><thead><tr><th align=\"left\">Key</th><th align=\"center\">Value</th><th align=\"right\">Notes</th></tr></thead><tbody>"));
    assert!(html.contains("row-0"));
    assert!(html.contains("<strong>val-799</strong>"));
    assert!(html.contains("note | 799"));
    assert!(html.contains("<h2 id=\"尾节\">尾节</h2>"));
    assert!(!html.contains("<script>"));
    assert!(
        html.contains("| Not | Table |"),
        "fenced table code stays inside code block"
    );
}

#[test]
fn offline_export_preserves_code_while_embedding_references_html_and_math() {
    let dir = tempfile::tempdir().expect("media root");
    let path = dir.path().join("demo.md");
    image::RgbImage::new(6, 3)
        .save(dir.path().join("示意 图.png"))
        .expect("image");
    let src = r#"![ref][r]

[r]: <示意 图.png>

<img src="示意%20图.png" alt="图" onerror="alert(1)">

$x^2$ and $\frac{a}{b}$

$$
\sqrt{x}
$$

`$x^2$`

```text
![no](示意%20图.png)
$$a$$
```
"#;
    let html = standalone(&path, src).expect("offline media");
    assert_eq!(html.matches("<img src=\"data:image/png;base64,").count(), 2);
    assert!(!html.contains("onerror="));
    assert!(html.contains("<code>$x^2$</code>"));
    assert!(html.contains("$$a$$"));
    assert!(!html.contains("\\frac{a}{b}"));
    assert!(!html.contains("\\sqrt{x}"));
}

#[test]
fn prices_and_unsupported_math_remain_literal_in_the_export() {
    let src = r"Price: $5 $10.

$$
\unknown{x}
$$";
    let output = standalone(std::path::Path::new("example.md"), src).expect("export");
    assert!(output.contains("$5 $10"));
    assert!(output.contains(r"\unknown{x}"));
    assert!(!output.contains("<svg"));
}
