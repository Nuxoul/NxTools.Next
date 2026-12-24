//! Reader-local resource resolution. Document source and editor offsets stay unchanged.
use super::image_loader::{Loaded, Source};
use super::*;
use gpui_kit::base::text::{
    MarkdownExtensions, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
};
use gpui_kit::{ObjectFit, StyledImage as _, img};
use markdown::mdast::Node;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{collections::HashMap, path::Path};

#[cfg(test)]
mod tests;
mod zoom;

pub(super) struct ImageNetwork(pub nxtools_network::NetworkPolicy);
impl gpui_kit::Global for ImageNetwork {}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(super) enum Key {
    Url(String),
    Reference(String),
}

#[derive(Clone)]
pub(super) struct Picture {
    pub key: Key,
    pub alt: String,
}

impl Picture {
    pub(super) fn parse(node: &Node) -> Option<Self> {
        match node {
            Node::Image(raw) => Some(Self {
                key: Key::Url(raw.url.clone()),
                alt: raw.alt.clone(),
            }),
            Node::ImageReference(raw) => Some(Self {
                key: Key::Reference(raw.identifier.clone()),
                alt: raw.alt.clone(),
            }),
            Node::Html(raw) => html_picture(&raw.value),
            // Some editors emit a bare space instead of %20 in a standalone image.
            Node::Text(raw) => {
                let (alt, target) = raw
                    .value
                    .trim()
                    .strip_prefix("![")?
                    .strip_suffix(')')?
                    .split_once("](")?;
                if !target.contains(' ') || target.contains(['\n', '\r', '"', ']']) {
                    return None;
                }
                Some(Self {
                    key: Key::Url(target.to_owned()),
                    alt: alt.to_owned(),
                })
            }
            _ => None,
        }
    }
}

// Only a single img element is admitted. Other attributes never reach the renderer.
fn html_picture(value: &str) -> Option<Picture> {
    let tag = value.trim().strip_suffix('>')?;
    if !tag.get(..4)?.eq_ignore_ascii_case("<img") || !tag.as_bytes().get(4)?.is_ascii_whitespace()
    {
        return None;
    }
    let mut attrs = tag[4..].trim().trim_end_matches('/').trim_end();
    let mut url = None;
    let mut alt = String::new();
    while !attrs.is_empty() {
        let end = attrs
            .find(|ch: char| ch.is_whitespace() || ch == '=')
            .unwrap_or(attrs.len());
        let key = &attrs[..end];
        if key.is_empty() || key.contains(['<', '>']) {
            return None;
        }
        attrs = attrs[end..].trim_start();
        let Some(rest) = attrs.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let value;
        if let Some(q @ ('"' | '\'')) = rest.chars().next() {
            let (field, next) = rest[1..].split_once(q)?;
            value = field;
            attrs = next.trim_start();
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            value = &rest[..end];
            attrs = rest[end..].trim_start();
        }
        if key.eq_ignore_ascii_case("src") {
            url = Some(value.replace("&amp;", "&"));
        } else if key.eq_ignore_ascii_case("alt") {
            alt = value.to_owned();
        }
    }
    Some(Picture {
        key: Key::Url(url?),
        alt,
    })
}

fn source(document: &Path, target: &str) -> Option<Source> {
    let url = target.trim();
    if url
        .get(..11)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:image/"))
    {
        return Some(Source::Data(url.to_owned()));
    }
    if let Some(path) = document::link_path(document, url) {
        return Some(Source::Local(path));
    }
    let parsed = url::Url::parse(url).ok()?;
    match parsed.scheme() {
        "file" if parsed.host_str().is_none() && !parsed.path().starts_with("//") => {
            parsed.to_file_path().ok().map(Source::Local)
        }
        "http" | "https"
            if parsed.host_str().is_some()
                && parsed.username().is_empty()
                && parsed.password().is_none() =>
        {
            Some(Source::Remote(parsed.into()))
        }
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Index {
    pub sources: HashMap<Key, Arc<Source>>,
    remote: bool,
}

impl Index {
    pub(super) fn collect(path: &Path, root: &Node) -> Self {
        let mut definitions = HashMap::new();
        let mut pictures = Vec::new();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if let Node::Definition(definition) = node {
                definitions
                    .entry(definition.identifier.as_str())
                    .or_insert(definition.url.as_str());
            } else if let Some(pic) = Picture::parse(node) {
                pictures.push(pic.key);
            }
            if let Some(children) = node.children() {
                stack.extend(children.iter().rev());
            }
        }
        let mut index = Self::default();
        for key in pictures {
            if index.sources.contains_key(&key) {
                continue;
            }
            let url = match &key {
                Key::Url(url) => url.as_str(),
                Key::Reference(id) => match definitions.get(id.as_str()) {
                    Some(url) => *url,
                    None => continue,
                },
            };
            if let Some(source) = source(path, url) {
                index.remote |= matches!(&source, Source::Remote(_));
                index.sources.insert(key, Arc::new(source));
            }
        }
        index
    }
}

// The UI keeps decoded handles for visible media. Bound both resident encoded bytes
// and the aggregate decoded pixel footprint, not just the number of URLs.
pub(super) type Cache = HashMap<Arc<Source>, Result<Loaded, &'static str>>;

struct ImageRequest {
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for ImageRequest {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub(super) struct Media {
    index: Arc<Index>,
    pub cache: Arc<Cache>,
    pub allow_remote: bool,
    generation: Uuid,
    pending: Option<ImageRequest>,
}

impl Media {
    pub fn new(index: Arc<Index>) -> Self {
        Self {
            index,
            cache: Arc::default(),
            allow_remote: false,
            generation: Uuid::new_v4(),
            pending: None,
        }
    }

    pub fn replace(&mut self, index: Arc<Index>) {
        if Arc::ptr_eq(&self.index, &index) || self.index.sources == index.sources {
            return;
        }
        self.pending = None;
        self.generation = Uuid::new_v4();
        self.index = index;
        self.cache = Arc::default();
    }

    pub fn remote_available(&self) -> bool {
        self.index.remote
    }

    fn snapshot(&self, tab: usize, width: f32) -> Pictures {
        Pictures {
            tab,
            generation: self.generation,
            width,
            index: self.index.clone(),
            cache: self.cache.clone(),
            allow_remote: self.allow_remote,
            loading: self.pending.is_some(),
            block: false,
        }
    }

    pub fn extensions(&self, tab: usize, width: f32) -> MarkdownExtensions {
        let inline = self.snapshot(tab, width);
        let block = Pictures {
            block: true,
            ..inline.clone()
        };
        math::extensions(MarkdownExtensions::default().plugin(inline).plugin(block))
    }
}

impl Reader {
    pub(super) fn toggle_network_images(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        tab.media.allow_remote = !tab.media.allow_remote;
        tab.media.generation = Uuid::new_v4();
        tab.media.pending = None;
        Arc::make_mut(&mut tab.media.cache)
            .retain(|source, _| !matches!(source.as_ref(), Source::Remote(_)));
        cx.notify();
    }

    fn request_picture(
        &mut self,
        tab_id: usize,
        revision: Uuid,
        source: Arc<Source>,
        retry: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get_mut(self.active).filter(|t| t.id == tab_id) else {
            return;
        };
        let media = &mut tab.media;
        if media.generation != revision {
            return;
        }
        if retry {
            Arc::make_mut(&mut media.cache).remove(&source);
            cx.notify();
        }
        if media.pending.is_some() || media.cache.contains_key(&source) || media.cache.len() >= 256
        {
            return;
        }
        let remote = matches!(source.as_ref(), Source::Remote(_));
        if remote && !media.allow_remote {
            return;
        }
        let policy = if remote {
            cx.try_global::<ImageNetwork>().map(|p| p.0.clone())
        } else {
            None
        };
        let correlation_id = Uuid::new_v4();
        let started = Instant::now();
        tracing::debug!(event = "markdown.image.started", %correlation_id, remote);
        let input = source.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        let worker = cx.background_spawn(async move {
            image_loader::load_cancellable(input.as_ref(), policy.as_ref(), &signal)
        });
        let task = cx.spawn(async move |owner, cx| {
            let mut result = worker.await;
            let _ = owner.update(cx, |reader, cx| {
                let Some(tab) = reader
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == tab_id && t.media.generation == revision)
                else {
                    return;
                };
                let media = &mut tab.media;
                media.pending = None;
                if let Ok(next) = &result {
                    let cost = |image: &Loaded| {
                        image.decoded_bytes
                            + image.bytes.capacity() as u64
                            + image.image.bytes.capacity() as u64
                    };
                    let used: u64 = media
                        .cache
                        .values()
                        .filter_map(|r| r.as_ref().ok())
                        .map(cost)
                        .sum();
                    if used.saturating_add(cost(next)) > 128 * 1024 * 1024 {
                        result = Err("本页图片超过缓存上限");
                    }
                }
                tracing::debug!(event = "markdown.image.finished", %correlation_id, remote,
                    success = result.is_ok(), elapsed_ms = started.elapsed().as_millis() as u64);
                Arc::make_mut(&mut media.cache).insert(source, result);
                cx.notify();
            });
        });
        media.pending = Some(ImageRequest {
            cancel,
            _task: task,
        });
    }
}

#[derive(Clone)]
struct Pictures {
    tab: usize,
    generation: Uuid,
    width: f32,
    index: Arc<Index>,
    cache: Arc<Cache>,
    allow_remote: bool,
    loading: bool,
    block: bool,
}

fn schedule_picture(
    window: &mut Window,
    cx: &mut App,
    tab: usize,
    generation: Uuid,
    source: Arc<Source>,
    retry: bool,
) {
    window.defer(cx, move |window, cx| {
        let reader = window
            .root::<gpui_kit::base::Root>()
            .flatten()
            .and_then(|root| root.read(cx).view().clone().downcast::<Reader>().ok())
            .or_else(|| window.root::<Reader>().flatten());
        if let Some(reader) = reader {
            reader.update(cx, |reader, cx| {
                reader.request_picture(tab, generation, source, retry, cx)
            });
        }
    });
}

impl MarkdownPlugin for Pictures {
    fn name(&self) -> &str {
        if self.block {
            "reader-html-image"
        } else {
            "reader-image"
        }
    }

    fn is_block(&self) -> bool {
        self.block
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        if self.block && !matches!(node, Node::Html(_)) {
            return None;
        }
        let pic = Picture::parse(node)?;
        let alt = if pic.alt.is_empty() {
            "图片".to_owned()
        } else {
            pic.alt.clone()
        };
        Some(
            MarkdownNode::new(self.name().to_owned(), pic)
                .text(alt)
                .markdown(cx.node_source(node).unwrap_or_default().to_owned()),
        )
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(pic) = node.data::<Picture>() else {
            return div().into_any_element();
        };
        let offset = node.source_range().map_or(0, |range| range.start) as u64;
        let (tab, revision) = (self.tab, self.generation);
        let Some(source) = self.index.sources.get(&pic.key).cloned() else {
            return div().text_sm().child("[图片地址不可用]").into_any_element();
        };
        if matches!(source.as_ref(), Source::Remote(_)) && !self.allow_remote {
            return div()
                .text_sm()
                .child("[网络图片未启用 · 可在页脚允许]")
                .into_any_element();
        }
        match self.cache.get(&source) {
            Some(Ok(loaded)) => {
                let loaded = loaded.clone();
                let scale = (self.width / loaded.width.max(1) as f32).min(1.0);
                let w = (loaded.width as f32 * scale).max(1.0);
                let h = (loaded.height as f32 * scale).max(1.0);
                let title: String = node.as_text().chars().take(96).collect();
                div()
                    .id(("markdown-picture", offset))
                    .debug_selector(move || format!("markdown-picture-{offset}"))
                    .w(px(w))
                    .h(px(h))
                    .cursor_pointer()
                    .child(
                        img(loaded.image.clone())
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .with_fallback(|| div().child("图片解码失败").into_any_element()),
                    )
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        zoom::open(loaded.clone(), title.clone(), window, cx);
                    })
                    .into_any_element()
            }
            Some(Err(reason)) => Button::new(("markdown-image-retry", offset))
                .small()
                .outline()
                .label(format!("{reason} · 重试"))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    schedule_picture(window, cx, tab, revision, source.clone(), true);
                })
                .into_any_element(),
            None if self.cache.len() >= 256 => {
                div().child("[图片数量超过本页限制]").into_any_element()
            }
            None => {
                if !self.loading {
                    schedule_picture(window, cx, tab, revision, source, false);
                }
                div().text_sm().child("正在加载图片…").into_any_element()
            }
        }
    }
}
