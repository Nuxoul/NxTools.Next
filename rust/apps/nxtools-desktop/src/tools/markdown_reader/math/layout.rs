//! Baseline-relative geometry in body ems. The target supplies glyph advances
//! and retains its own shaped run or SVG text for each placement.

use super::parse::Expr;

pub(super) struct Layout<T> {
    pub width: f32,
    pub above: f32,
    pub below: f32,
    pub marks: Vec<(f32, f32, Ink<T>)>,
}

pub(super) enum Ink<T> {
    Run(T),
    Stroke(f32, Vec<(f32, f32)>),
}

impl<T> Layout<T> {
    fn empty(width: f32) -> Self {
        Self {
            width,
            above: 0.0,
            below: 0.0,
            marks: Vec::new(),
        }
    }

    fn place(&mut self, x: f32, y: f32, child: Self) {
        self.width = self.width.max(x + child.width);
        self.above = self.above.max(child.above - y);
        self.below = self.below.max(child.below + y);
        self.marks.extend(
            child
                .marks
                .into_iter()
                .map(|(dx, dy, ink)| (x + dx, y + dy, ink)),
        );
    }

    fn center(&mut self, y: f32, child: Self) {
        self.place((self.width - child.width) / 2.0, y, child);
    }

    fn stroke(&mut self, em: f32, points: Vec<(f32, f32)>) {
        self.marks.push((0.0, 0.0, Ink::Stroke(0.055 * em, points)));
    }

    pub fn height(&self) -> f32 {
        self.above + self.below
    }
}

pub(super) fn typeset<T>(
    expr: &Expr,
    display: bool,
    shape: impl Fn(&str, f32) -> (f32, T),
) -> Layout<T> {
    let mut body = layout(expr, 1.0, display, &shape);
    body.above = body.above.max(0.8) + 0.07;
    body.below = body.below.max(0.24) + 0.07;
    body
}

fn layout<T>(
    expr: &Expr,
    em: f32,
    display: bool,
    shape: &impl Fn(&str, f32) -> (f32, T),
) -> Layout<T> {
    let axis = -0.26 * em;
    let script = (em * 0.72).max(0.5);
    match expr {
        Expr::Space(space) => Layout::empty(space * em),
        Expr::Text(text) => {
            let large = matches!(
                text.as_str(),
                "∑" | "∏" | "∐" | "⋃" | "⋂" | "∫" | "∬" | "∭" | "∮"
            );
            let size = if large && display { em * 1.48 } else { em };
            let pad = match text.as_str() {
                "=" | "≤" | "≥" | "≠" | "<" | ">" | "≈" | "→" | "∈" | "⇒" | "≡" => {
                    0.18
                }
                "+" | "−" | "±" | "×" | "÷" | "⋅" | "∪" | "∩" | "∼" => 0.12,
                _ if large || text.len() > 1 && text.is_ascii() => 0.09,
                _ => 0.0,
            } * em;
            let (width, run) = shape(text, size);
            let y = (size - em) * 0.26;
            Layout {
                width: width + 2.0 * pad,
                above: size * 0.8 - y,
                below: size * 0.24 + y,
                marks: vec![(pad, y, Ink::Run(run))],
            }
        }
        Expr::Row(items) => {
            let mut row = Layout::empty(0.0);
            for item in items {
                row.place(row.width, 0.0, layout(item, em, display, shape));
            }
            row
        }
        Expr::Fraction(top, bottom) => {
            let size = if display { em } else { (em * 0.84).max(0.5) };
            let top = layout(top, size, false, shape);
            let bottom = layout(bottom, size, false, shape);
            let mut fraction = Layout::empty(top.width.max(bottom.width) + 0.34 * em);
            fraction.center(axis - 0.13 * em - top.below, top);
            fraction.center(axis + 0.13 * em + bottom.above, bottom);
            fraction.stroke(
                em,
                vec![(0.05 * em, axis), (fraction.width - 0.05 * em, axis)],
            );
            fraction
        }
        Expr::Radical(index, body) => {
            let body = layout(body, em, display, shape);
            let index = index.as_ref().map(|i| layout(i, 0.55, false, shape));
            let x = index
                .as_ref()
                .map_or(0.0, |i| (i.width - 0.28 * em).max(0.0));
            let top = -body.above - 0.1 * em;
            let foot = body.below;
            let mut root = Layout::empty(x + 0.88 * em + body.width);
            root.above = -top + 0.05 * em;
            root.place(x + 0.8 * em, 0.0, body);
            if let Some(index) = index {
                root.place(0.0, foot - 0.67 * em - index.below, index);
            }
            root.stroke(
                em,
                vec![
                    (x, foot - 0.45 * em),
                    (x + 0.16 * em, foot - 0.55 * em),
                    (x + 0.38 * em, foot),
                    (x + 0.7 * em, top),
                    (root.width, top),
                ],
            );
            root
        }
        Expr::Scripts {
            base,
            sub,
            sup,
            limits,
        } => {
            let stacked = limits.unwrap_or(display && matches!(base.as_ref(), Expr::Text(t)
                if matches!(t.as_str(), "∑" | "∏" | "∐" | "⋃" | "⋂" | "lim" | "max" | "min" | "inf" | "sup")));
            let base = layout(base, em, display, shape);
            let sub = sub.as_ref().map(|item| layout(item, script, false, shape));
            let sup = sup.as_ref().map(|item| layout(item, script, false, shape));
            scripts(base, sub, sup, stacked, em)
        }
        Expr::Matrix(rows) => {
            let rows = rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|cell| layout(cell, em, false, shape))
                        .collect()
                })
                .collect();
            matrix(rows, em, axis)
        }
        Expr::Fenced(left, inner, right) => {
            let inner = layout(inner, em, display, shape);
            let mut row = Layout::empty(0.0);
            let top = -inner.above.max(0.8 * em);
            let bottom = inner.below.max(0.24 * em);
            row.above = -top;
            row.below = bottom;
            delimiter(&mut row, *left, top, bottom, em);
            row.place(row.width, 0.0, inner);
            delimiter(&mut row, *right, top, bottom, em);
            row
        }
    }
}

fn scripts<T>(
    mut base: Layout<T>,
    sub: Option<Layout<T>>,
    sup: Option<Layout<T>>,
    stacked: bool,
    em: f32,
) -> Layout<T> {
    if stacked {
        let width = sub
            .iter()
            .chain(&sup)
            .fold(base.width, |w, item| w.max(item.width));
        let mut column = Layout::empty(width);
        column.center(0.0, base);
        if let Some(above) = sup {
            column.center(-column.above - above.below - 0.05 * em, above);
        }
        if let Some(below) = sub {
            column.center(column.below + below.above + 0.05 * em, below);
        }
        return column;
    }
    let x = base.width + 0.04 * em;
    if let Some(above) = sup {
        let lift = (base.above - 0.3 * em).max(above.below + 0.33 * em);
        base.place(x, -lift, above);
    }
    if let Some(below) = sub {
        let drop = (base.below + 0.11 * em).max(below.above - 0.2 * em);
        base.place(x, drop, below);
    }
    base
}

fn matrix<T>(rows: Vec<Vec<Layout<T>>>, em: f32, axis: f32) -> Layout<T> {
    let mut widths = vec![0.0_f32; rows.iter().map(Vec::len).max().unwrap_or(0)];
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = width.max(cell.width);
        }
    }
    let mut table = Layout::empty(0.0);
    for row in rows {
        let mut line = Layout::empty(0.0);
        let mut x = 0.0;
        for (cell, width) in row.into_iter().zip(&widths) {
            line.place(x + (width - cell.width) / 2.0, 0.0, cell);
            x += width + 0.7 * em;
        }
        let y = table.below + line.above + 0.13 * em;
        table.place(0.0, y, line);
        table.below += 0.13 * em;
    }
    let mut centered = Layout::empty(table.width);
    centered.place(0.0, axis - table.height() / 2.0, table);
    centered
}

// Stretch the strokes, not the font size, even for tall matrices.
fn delimiter<T>(row: &mut Layout<T>, c: char, top: f32, bottom: f32, em: f32) {
    if c == '.' {
        return;
    }
    let x = row.width;
    row.width += 0.45 * em;
    let mid = (top + bottom) * 0.5;
    let inset = ((bottom - top) * 0.2).min(0.45 * em);
    let (a, b) = if matches!(c, ')' | ']' | '}' | '⟩') {
        (x + 0.35 * em, x + 0.08 * em)
    } else {
        (x + 0.08 * em, x + 0.35 * em)
    };
    let m = (a + b) * 0.5;
    let points = match c {
        '[' | ']' => vec![(b, top), (a, top), (a, bottom), (b, bottom)],
        '{' | '}' => vec![
            (b, top),
            (m, top + inset * 0.5),
            (m, mid - inset * 0.5),
            (a, mid),
            (m, mid + inset * 0.5),
            (m, bottom - inset * 0.5),
            (b, bottom),
        ],
        '⟨' | '⟩' => vec![(b, top), (a, mid), (b, bottom)],
        '|' => vec![(m, top), (m, bottom)],
        '‖' => {
            row.stroke(em, vec![(a, top), (a, bottom)]);
            vec![(b, top), (b, bottom)]
        }
        _ => vec![
            (b, top),
            (m, top + inset * 0.38),
            (a, top + inset),
            (a, bottom - inset),
            (m, bottom - inset * 0.38),
            (b, bottom),
        ],
    };
    row.stroke(em, points);
}
