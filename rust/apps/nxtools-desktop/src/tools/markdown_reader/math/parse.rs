//! A forward-only grammar. Commands never expand source or invoke other parsers.

use super::symbols;

pub(super) enum Expr {
    Text(String),
    Space(f32),
    Row(Vec<Expr>),
    Fraction(Box<Expr>, Box<Expr>),
    Radical(Option<Box<Expr>>, Box<Expr>),
    Scripts {
        base: Box<Expr>,
        sub: Option<Box<Expr>>,
        sup: Option<Box<Expr>>,
        limits: Option<bool>,
    },
    Fenced(char, Box<Expr>, char),
    Matrix(Vec<Vec<Expr>>),
}

// markdown-rs also pairs the dollar signs in “$5 and $10” and “$PATH or $HOME”.
pub(super) fn prose(tex: &str) -> bool {
    if tex.contains('\\') {
        return false;
    }
    if tex.starts_with(|c: char| c.is_ascii_digit())
        && (tex.ends_with(['-', '–', '—', ',', ':', '/', '+', '，', '、'])
            || tex.contains(['到', '至', '和', '元'])
            || tex.contains("</"))
    {
        return true;
    }
    !tex.contains(['^', '_', '=', '<', '>', '+', '-', '*', '/'])
        && tex.contains(char::is_whitespace)
        && tex
            .split_whitespace()
            .any(|word| word.chars().filter(|c| c.is_alphabetic()).nth(1).is_some())
}

pub(super) fn parse(tex: &str, display: bool) -> Option<Expr> {
    if tex.is_empty() || tex.len() > 4096 || (!display && prose(tex)) {
        return None;
    }
    let mut parser = Parser {
        rest: tex,
        budget: 384,
    };
    let expr = parser.row(0, false)?;
    parser.rest.is_empty().then_some(expr)
}

struct Parser<'a> {
    rest: &'a str,
    budget: usize,
}

impl<'a> Parser<'a> {
    fn skip_space(&mut self) {
        self.rest = self.rest.trim_start();
    }

    fn eat(&mut self, token: &str) -> bool {
        if let Some(rest) = self.rest.strip_prefix(token) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn next(&mut self) -> Option<char> {
        let c = self.rest.chars().next()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    fn command(&mut self) -> Option<&'a str> {
        let input = self.rest;
        let len = input.bytes().take_while(u8::is_ascii_alphabetic).count();
        if len == 0 {
            self.next()?;
        } else {
            self.rest = &input[len..];
        }
        Some(&input[..input.len() - self.rest.len()])
    }

    fn row(&mut self, depth: usize, root_index: bool) -> Option<Expr> {
        let mut items = Vec::new();
        loop {
            self.skip_space();
            if self.rest.is_empty()
                || self.rest.starts_with(['}', '&'])
                || self.rest.starts_with(r"\\")
                || self.rest.starts_with(r"\end{")
                || (self.rest.starts_with(r"\right") && !self.rest.starts_with(r"\rightarrow"))
                || (root_index && self.rest.starts_with(']'))
            {
                break;
            }
            let base = self.atom(depth)?;
            self.skip_space();
            let limits = if self.eat(r"\limits") {
                Some(true)
            } else if self.eat(r"\nolimits") {
                Some(false)
            } else {
                None
            };
            self.skip_space();
            let (mut sub, mut sup) = (None, None);
            while self.rest.starts_with(['^', '_']) {
                let slot = if self.next()? == '^' {
                    &mut sup
                } else {
                    &mut sub
                };
                if slot.is_some() {
                    return None;
                }
                *slot = Some(Box::new(self.atom(depth + 1)?));
                self.skip_space();
            }
            items.push(if sub.is_some() || sup.is_some() {
                Expr::Scripts {
                    base: Box::new(base),
                    sub,
                    sup,
                    limits,
                }
            } else if limits.is_some() {
                return None;
            } else {
                base
            });
        }
        match items.len() {
            0 => None,
            1 => items.pop(),
            _ => Some(Expr::Row(items)),
        }
    }

    fn atom(&mut self, depth: usize) -> Option<Expr> {
        if depth >= 24 {
            return None;
        }
        self.budget = self.budget.checked_sub(1)?;
        self.skip_space();
        let nested = depth + 1;
        match self.next()? {
            '{' => {
                let inner = self.row(nested, false)?;
                self.eat("}").then_some(inner)
            }
            '\\' => match self.command()? {
                "frac" | "dfrac" | "tfrac" => Some(Expr::Fraction(
                    Box::new(self.atom(nested)?),
                    Box::new(self.atom(nested)?),
                )),
                "sqrt" => {
                    self.skip_space();
                    let index = if self.eat("[") {
                        let value = self.row(nested, true)?;
                        self.eat("]").then_some(())?;
                        Some(Box::new(value))
                    } else {
                        None
                    };
                    Some(Expr::Radical(index, Box::new(self.atom(nested)?)))
                }
                "left" => {
                    let left = self.delimiter()?;
                    let inner = self.row(nested, false)?;
                    self.eat(r"\right").then_some(())?;
                    Some(Expr::Fenced(left, Box::new(inner), self.delimiter()?))
                }
                "begin" => self.matrix(nested),
                "text" | "mathrm" | "operatorname" => Some(Expr::Text(self.literal()?.into())),
                "mathbb" => Some(Expr::Text(
                    match self.literal()? {
                        "R" => "ℝ",
                        "C" => "ℂ",
                        "Q" => "ℚ",
                        "N" => "ℕ",
                        "Z" => "ℤ",
                        _ => return None,
                    }
                    .into(),
                )),
                "," => Some(Expr::Space(0.16)),
                ":" | ";" | " " => Some(Expr::Space(0.28)),
                "quad" => Some(Expr::Space(1.0)),
                "qquad" => Some(Expr::Space(2.0)),
                name => Some(Expr::Text(symbols::lookup(name)?.into())),
            },
            '~' => Some(Expr::Space(0.32)),
            '-' => Some(Expr::Text("−".into())),
            '}' | '^' | '_' | '&' | '$' | '#' | '%' => None,
            c if c.is_control() => None,
            c => Some(Expr::Text(c.to_string())),
        }
    }

    fn literal(&mut self) -> Option<&'a str> {
        self.skip_space();
        let (value, rest) = self.rest.strip_prefix('{')?.split_once('}')?;
        if value.is_empty() || value.contains(['{', '\\']) || value.chars().any(char::is_control) {
            return None;
        }
        self.rest = rest;
        Some(value)
    }

    fn delimiter(&mut self) -> Option<char> {
        self.skip_space();
        match self.next()? {
            c @ ('(' | ')' | '[' | ']' | '|' | '.') => Some(c),
            '\\' => Some(match self.command()? {
                "{" | "lbrace" => '{',
                "}" | "rbrace" => '}',
                "langle" => '⟨',
                "rangle" => '⟩',
                "vert" | "lvert" | "rvert" => '|',
                "|" | "Vert" | "lVert" | "rVert" => '‖',
                _ => return None,
            }),
            _ => None,
        }
    }

    fn matrix(&mut self, depth: usize) -> Option<Expr> {
        let name = self.literal()?;
        let fences = match name {
            "matrix" | "aligned" => None,
            "pmatrix" => Some(('(', ')')),
            "bmatrix" => Some(('[', ']')),
            "Bmatrix" => Some(('{', '}')),
            "vmatrix" => Some(('|', '|')),
            "Vmatrix" => Some(('‖', '‖')),
            "cases" => Some(('{', '.')),
            _ => return None,
        };
        let mut rows = Vec::new();
        loop {
            let mut row = Vec::new();
            loop {
                row.push(self.row(depth, false)?);
                if !self.eat("&") {
                    break;
                }
            }
            rows.push(row);
            if !self.eat(r"\\") {
                break;
            }
            self.skip_space();
            if self.rest.starts_with(r"\end{") {
                break;
            }
        }
        if !self.eat(r"\end") || self.literal()? != name {
            return None;
        }
        let matrix = Expr::Matrix(rows);
        Some(match fences {
            Some((left, right)) => Expr::Fenced(left, Box::new(matrix), right),
            None => matrix,
        })
    }
}

// A linear reading for accessibility; clipboard and source mapping keep the
// actual Markdown, independently of the layout and its drawing order.
impl std::fmt::Display for Expr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(text) => f.write_str(text),
            Self::Space(_) => f.write_str(" "),
            Self::Row(items) => items.iter().try_for_each(|item| write!(f, "{item}")),
            Self::Fraction(a, b) => write!(f, "({a})/({b})"),
            Self::Radical(None, body) => write!(f, "√({body})"),
            Self::Radical(Some(index), body) => write!(f, "√[{index}]({body})"),
            Self::Scripts { base, sub, sup, .. } => {
                write!(f, "{base}")?;
                if let Some(lower) = sub {
                    write!(f, "_({lower})")?;
                }
                if let Some(upper) = sup {
                    write!(f, "^({upper})")?;
                }
                Ok(())
            }
            Self::Fenced(left, body, right) => {
                if *left != '.' {
                    write!(f, "{left}")?;
                }
                write!(f, "{body}")?;
                if *right != '.' {
                    write!(f, "{right}")?;
                }
                Ok(())
            }
            Self::Matrix(rows) => {
                for (i, row) in rows.iter().enumerate() {
                    if i != 0 {
                        f.write_str("; ")?;
                    }
                    for (j, cell) in row.iter().enumerate() {
                        if j != 0 {
                            f.write_str(", ")?;
                        }
                        write!(f, "{cell}")?;
                    }
                }
                Ok(())
            }
        }
    }
}
