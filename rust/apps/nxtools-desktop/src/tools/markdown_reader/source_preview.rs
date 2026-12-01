use super::*;
use gpui_kit::component::input::{Editor, EditorState, Position, RopeExt as _};
use gpui_kit::{AnyElement, canvas};

pub(super) struct SourcePreview {
    pub editor: Entity<EditorState>,
    pending: Option<(usize, Uuid)>,
}

impl SourcePreview {
    fn new(
        document: &Document,
        line: usize,
        correlation: Uuid,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let language = document
            .path
            .extension()
            .and_then(|part| part.to_str())
            .unwrap_or("text")
            .to_ascii_lowercase();
        let language = gpui_kit::component::highlighter::Language::from_str(&language);
        let large = document.text.len() >= LARGE_DOCUMENT_BYTES;
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .line_number(true)
                .soft_wrap(!large)
                .default_value(&document.text)
        });
        editor.update(cx, |state, cx| state.set_readonly(true, cx));
        Self {
            editor,
            pending: Some((line, correlation)),
        }
    }

    pub fn render(&self, tab: usize, font: f32, cx: &mut Context<Reader>) -> AnyElement {
        let owner = cx.weak_entity();
        let editor = self.editor.clone();
        let pending = self.pending;
        div().id("reader-source-preview").debug_selector(|| "reader-source-preview".into())
            .relative().flex_1().min_h_0().w_full()
            .child(Editor::new(&self.editor).readonly(true).bordered(false).rounded_none()
                .bg(presentation::paper(cx).background).text_size(px(font))
                .line_height(gpui_kit::relative(1.5)).h(gpui_kit::relative(1.))
                .aria_label("源码预览（只读）"))
            .child(canvas(move |_, window, cx| {
                let Some(request) = pending else { return };
                if editor.read(cx).line_height().is_none() { return; }
                let owner = owner.clone();
                let editor = editor.clone();
                window.defer(cx, move |window, cx| {
                    let _ = owner.update(cx, |reader, cx| {
                        let Some(current) = reader.tabs.get_mut(reader.active).filter(|current| current.id == tab) else { return };
                        let Some(preview) = current.source_preview.as_mut().filter(|preview| preview.editor == editor && preview.pending == Some(request)) else { return };
                        preview.pending = None;
                        editor.update(cx, |state, cx| {
                            let row = request.0.saturating_sub(1).min(state.text().lines_len().saturating_sub(1));
                            state.set_cursor_position(Position::new(row as u32, 0), window, cx);
                        });
                        cx.notify();
                        tracing::info!(event = "markdown.source.revealed", correlation_id = %request.1);
                    });
                });
            }, |_, _, _, _| {}).absolute().size_full())
            .into_any_element()
    }
}

impl Reader {
    pub(super) fn open_source_link(
        &mut self,
        path: PathBuf,
        line: usize,
        origin: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.load.is_some() || !enabled(cx) {
            return;
        }
        let correlation = Uuid::new_v4();
        let started = Instant::now();
        tracing::info!(event = "markdown.source.read.started", correlation_id = %correlation);
        self.problem = None;
        let worker = cx.background_spawn(async move { document::read_source(path) });
        self.load = Some(cx.spawn_in(window, async move |owner, cx| {
            let result = worker.await;
            let _ = owner.update_in(cx, |reader, window, cx| {
                reader.load = None;
                if !enabled(cx) || reader.active_tab().is_none_or(|tab| tab.id != origin) {
                    tracing::info!(event = "markdown.source.read.finished", correlation_id = %correlation, outcome = "retired", elapsed_ms = started.elapsed().as_millis());
                    reader.continue_pending_opens(window, cx);
                    cx.notify();
                    return;
                }
                match result {
                    Ok(document) => {
                        let opened = if let Some(index) = reader.tabs.iter().position(|tab| tab.document.path == document.path) {
                            let tab = &mut reader.tabs[index];
                            if let Some(preview) = &mut tab.source_preview {
                                preview.editor.update(cx, |state, cx| state.set_value(&document.text, window, cx));
                                preview.pending = Some((line, correlation));
                                tab.watch_stamp = document.stamp;
                                tab.document = document;
                                tab.problem = None;
                            }
                            reader.activate(index, cx);
                            true
                        } else {
                            let preview = SourcePreview::new(&document, line, correlation, window, cx);
                            reader.add_document_tab(document, Some(preview), cx)
                        };
                        tracing::info!(event = "markdown.source.read.finished", correlation_id = %correlation, outcome = if opened { "opened" } else { "tab_limit" }, elapsed_ms = started.elapsed().as_millis());
                    }
                    Err(error) => {
                        reader.problem = Some(error.message());
                        tracing::warn!(event = "markdown.source.read.finished", correlation_id = %correlation, outcome = error.code(), native_error = ?error.native_code(), elapsed_ms = started.elapsed().as_millis());
                    }
                }
                reader.continue_pending_opens(window, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }
}
