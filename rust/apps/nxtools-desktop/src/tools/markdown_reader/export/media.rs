//! Freeze the same picture bytes and formula layout for both HTML and PDF.
use super::super::{
    image_loader::{self, Source},
    media::{Cache, Index, Picture},
};
use super::*;
use markdown::mdast::Node;
use nxtools_network::NetworkPolicy;

#[derive(Clone, Default)]
pub(super) struct Snapshot {
    pub cache: Arc<Cache>,
    pub network: Option<NetworkPolicy>,
}

struct Fragments<'a> {
    input: &'a Snapshot,
    index: Index,
    budget: u64,
    missing: bool,
    started: Instant,
}

impl Fragments<'_> {
    fn picture(&mut self, picture: Picture) -> io::Result<String> {
        let alt = escape(&picture.alt);
        let result = self.index.sources.get(&picture.key).and_then(|source| {
            let remote = matches!(source.as_ref(), Source::Remote(_));
            if remote && self.input.network.is_none() {
                return None;
            }
            if let Some(Ok(image)) = self.input.cache.get(source) {
                return Some(image.clone());
            }
            if remote && self.started.elapsed() > Duration::from_secs(30) {
                return None;
            }
            image_loader::load(source.as_ref(), self.input.network.as_ref()).ok()
        });
        let Some(loaded) = result else {
            self.missing = true;
            return Ok(format!(
                r#"<span class="unavailable">[{}：未嵌入]</span>"#,
                if alt.is_empty() { "图片" } else { &alt }
            ));
        };
        self.budget = self
            .budget
            .checked_sub(loaded.bytes.len() as u64)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "embedded image budget exceeded")
            })?;
        Ok(format!(
            r#"<img src="data:{};base64,{}" alt="{alt}">"#,
            loaded.mime,
            STANDARD.encode(loaded.bytes.as_slice())
        ))
    }
}

// Only substitute parser-confirmed source spans. Never enable raw HTML in the
// Markdown compiler, or parse delimiters in code, titles or link destinations.
pub(super) fn render(
    text: &str,
    root: &Node,
    index: Index,
    snapshot: &Snapshot,
) -> io::Result<(String, bool)> {
    let mut fragments = Fragments {
        input: snapshot,
        index,
        budget: MAX_EMBEDDED_BYTES,
        missing: false,
        started: Instant::now(),
    };
    let token = format!("NXMEDIA{}N", Uuid::new_v4().simple());
    let mut replacements = Vec::new();
    let mut rewritten = String::with_capacity(text.len());
    let mut offset = 0;
    let mut stack = vec![root];
    let mut budget = 64_usize * 1024 * 1024;
    while let Some(node) = stack.pop() {
        let expression = match node {
            Node::InlineMath(inline) => Some(inline.value.as_str()),
            Node::Math(block) => Some(block.value.as_str()),
            _ => None,
        };
        let picture = Picture::parse(node);
        if expression.is_none() && picture.is_none() {
            if let Some(children) = node.children() {
                stack.extend(children.iter().rev());
            }
            continue;
        }
        let Some(pos) = node.position() else { continue };
        let (start, end) = (pos.start.offset, pos.end.offset);
        let Some(raw) = text.get(start..end).filter(|_| start >= offset) else {
            continue;
        };
        let rendered = if let Some(pic) = picture {
            fragments.picture(pic)?
        } else {
            let display = raw.trim_start().starts_with("$$");
            let closed = !display || raw.trim()[2..].ends_with("$$");
            let price = !display && text.as_bytes().get(end).is_some_and(u8::is_ascii_digit);
            expression
                .filter(|_| closed && !price)
                .and_then(|tex| math::html(tex, display))
                .unwrap_or_else(|| escape(raw))
        };
        budget = budget.checked_sub(rendered.len()).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "rendered media budget exceeded")
        })?;
        rewritten.push_str(&text[offset..start]);
        rewritten.push_str(&format!("{token}{}X", replacements.len()));
        replacements.push(rendered);
        offset = end;
    }
    rewritten.push_str(&text[offset..]);
    let body = render_markdown_html(&rewritten)?;
    let mut html = String::with_capacity(body.len());
    let mut rest = body.as_str();
    while let Some((prefix, suffix)) = rest.split_once(&token) {
        let (id, tail) = suffix
            .split_once('X')
            .ok_or_else(|| io::Error::other("invalid media placeholder"))?;
        let Some(fragment) = id.parse::<usize>().ok().and_then(|id| replacements.get(id)) else {
            return Err(io::Error::other("invalid media reference"));
        };
        html.push_str(prefix);
        html.push_str(fragment);
        rest = tail;
    }
    html.push_str(rest);
    Ok((html, fragments.missing))
}
