//! Independent top-most desktop sticky notes (pin-to-screen) and startup state restoration.
//! Completely decoupled from the single passive hover preview session.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyWindowHandle, AppContext, Bounds, Context, Entity, Task, WindowBackgroundAppearance,
    WindowBounds, WindowDecorations, WindowKind, WindowOptions, point, px, size,
};
use nxtools_clipboard::{ClipboardAction, ClipboardItem, ClipboardKind};
use nxtools_protocol::{
    ActivateWindowCommand, BeginWindowMoveCommand, BeginWindowResizeCommand, PasteTextCommand,
    PlatformCommand, SetWindowBoundsCommand, SetWindowTopmostCommand, SetWindowVisibilityCommand,
    WindowResizeEdge, window_material::MaterialSurface,
};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use super::{ClipboardApplication, SuppressedWritePayload, native_window_handle};

pub(crate) const STICKY_OPACITY_LEVELS: [f32; 5] = [1.0, 0.90, 0.80, 0.65, 0.50];
pub(crate) const STICKY_COLLAPSED_WIDTH: i32 = 168;
pub(crate) const STICKY_COLLAPSED_HEIGHT: i32 = 30;
pub(crate) const STICKY_DEFAULT_WIDTH: i32 = 340;
pub(crate) const STICKY_DEFAULT_HEIGHT: i32 = 280;
pub(crate) const STICKY_WORD_SPLIT_WIDTH: i32 = 420;
pub(crate) const STICKY_WORD_SPLIT_HEIGHT: i32 = 360;
const STICKY_CASCADE_STEP: i32 = 28;
const MAX_OPEN_STICKY_NOTES: usize = 16;
/// Moving or resizing reports every step; only the bounds it settles on are written.
const STICKY_BOUNDS_WRITE_DELAY: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StickyNoteRecord {
    pub(crate) item_id: i64,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) expanded_width: i32,
    pub(crate) expanded_height: i32,
    #[serde(default)]
    pub(crate) opacity_level: u8,
    #[serde(default)]
    pub(crate) collapsed: bool,
    #[serde(default)]
    pub(crate) word_split_mode: bool,
}

impl StickyNoteRecord {
    pub(crate) fn opacity(&self) -> f32 {
        STICKY_OPACITY_LEVELS[(self.opacity_level as usize) % STICKY_OPACITY_LEVELS.len()]
    }

    pub(crate) fn cycle_opacity(&mut self) -> f32 {
        self.opacity_level = (self.opacity_level + 1) % (STICKY_OPACITY_LEVELS.len() as u8);
        self.opacity()
    }

    pub(crate) fn toggle_collapsed(&mut self) -> bool {
        if self.collapsed {
            self.collapsed = false;
            self.width = self.expanded_width.max(240);
            self.height = self.expanded_height.max(160);
        } else {
            self.expanded_width = self.width.max(240);
            self.expanded_height = self.height.max(160);
            self.collapsed = true;
            self.width = STICKY_COLLAPSED_WIDTH;
            self.height = STICKY_COLLAPSED_HEIGHT;
        }
        self.collapsed
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedStickyState {
    #[serde(default)]
    notes: Vec<StickyNoteRecord>,
}

pub(crate) struct ActiveStickyWindow {
    pub(crate) window: AnyWindowHandle,
    pub(crate) view: Entity<crate::ui::sticky_note::StickyNoteView>,
    pub(crate) native_hwnd: i64,
    pub(crate) record: StickyNoteRecord,
}

#[derive(Default)]
pub(crate) struct StickyNoteRegistry {
    pub(crate) notes: HashMap<i64, ActiveStickyWindow>,
    pub(crate) restored_once: bool,
    /// Counts the changes to `notes` that belong on disk.
    revision: u64,
    /// Revision of the state file, locked for the duration of a write.
    written_revision: Arc<Mutex<u64>>,
    bounds_write: Option<Task<()>>,
}

/// The records of one revision, detached from the entity so that any thread can write them.
struct StickySnapshot {
    path: PathBuf,
    revision: u64,
    records: Vec<StickyNoteRecord>,
    written_revision: Arc<Mutex<u64>>,
}

impl StickySnapshot {
    /// Writes run one at a time, and a snapshot older than the file is skipped.
    fn write(&self) {
        let mut written = self
            .written_revision
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *written < self.revision {
            StickyNoteRegistry::save_records(&self.path, &self.records);
            *written = self.revision;
        }
    }
}

impl StickyNoteRegistry {
    pub(crate) fn state_path(config_path: &Path) -> PathBuf {
        config_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("clipboard-sticky-notes.json")
    }

    pub(crate) fn load_records(path: &Path) -> Vec<StickyNoteRecord> {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        serde_json::from_str::<PersistedStickyState>(&raw)
            .map(|state| state.notes)
            .unwrap_or_default()
    }

    pub(crate) fn save_records(path: &Path, records: &[StickyNoteRecord]) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let payload = PersistedStickyState {
            notes: records.to_vec(),
        };
        if let Ok(json) = serde_json::to_string_pretty(&payload) {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, &json).is_ok() {
                let _ = std::fs::rename(&tmp, path);
            }
        }
    }

    fn snapshot(&self, config_path: &Path) -> StickySnapshot {
        let mut records: Vec<StickyNoteRecord> =
            self.notes.values().map(|n| n.record.clone()).collect();
        records.sort_by_key(|r| r.item_id);
        StickySnapshot {
            path: Self::state_path(config_path),
            revision: self.revision,
            records,
            written_revision: Arc::clone(&self.written_revision),
        }
    }

    fn next_default_record(
        &self,
        item: &ClipboardItem,
        start_word_split: bool,
    ) -> StickyNoteRecord {
        let offset = (self.notes.len() as i32) * STICKY_CASCADE_STEP;
        let (width, height) = if start_word_split {
            (STICKY_WORD_SPLIT_WIDTH, STICKY_WORD_SPLIT_HEIGHT)
        } else if item.kind == ClipboardKind::Image {
            (380, 320)
        } else {
            (STICKY_DEFAULT_WIDTH, STICKY_DEFAULT_HEIGHT)
        };
        StickyNoteRecord {
            item_id: item.id,
            x: 120 + offset,
            y: 96 + offset,
            width,
            height,
            expanded_width: width,
            expanded_height: height,
            opacity_level: 0,
            collapsed: false,
            word_split_mode: start_word_split && item.kind == ClipboardKind::Text,
        }
    }
}

fn sticky_device_bounds(record: &StickyNoteRecord, scale: f32) -> (i32, i32, i32, i32) {
    let scale = scale.max(1.0);
    (
        (record.x as f32 * scale).round() as i32,
        (record.y as f32 * scale).round() as i32,
        (record.width as f32 * scale).round().max(1.0) as i32,
        (record.height as f32 * scale).round().max(1.0) as i32,
    )
}

impl ClipboardApplication {
    fn persist_sticky_notes(&mut self, cx: &mut Context<Self>) {
        self.sticky_notes.revision += 1;
        self.write_sticky_notes(cx);
    }

    fn write_sticky_notes(&mut self, cx: &mut Context<Self>) {
        self.sticky_notes.bounds_write = None;
        let snapshot = self.sticky_notes.snapshot(&self.config_path);
        cx.background_executor()
            .spawn(async move { snapshot.write() })
            .detach();
    }

    /// Writes whatever is not on disk yet before returning, for the points after which no
    /// background write can be relied on.
    pub(super) fn flush_sticky_notes(&mut self) {
        self.sticky_notes.bounds_write = None;
        self.sticky_notes.snapshot(&self.config_path).write();
    }

    pub(crate) fn open_sticky_note(
        &mut self,
        item: ClipboardItem,
        start_word_split: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.config.clipboard.enabled {
            return;
        }
        let item_id = item.id;
        // Drop any stale handle if the window was destroyed externally (e.g. Alt+F4).
        if let Some(existing_window) = self.sticky_notes.notes.get(&item_id).map(|n| n.window)
            && !cx.windows().contains(&existing_window)
        {
            self.sticky_notes.notes.remove(&item_id);
        }
        // Deduplicate: focus existing sticky note for the same item.
        if let Some(existing_window) = self.sticky_notes.notes.get(&item_id).map(|n| n.window) {
            let scale = existing_window
                .update(cx, |_, window, _| window.scale_factor())
                .unwrap_or(1.0);
            if let Some(existing) = self.sticky_notes.notes.get_mut(&item_id) {
                let native = existing.native_hwnd;
                let view = existing.view.clone();
                if existing.record.collapsed {
                    existing.record.toggle_collapsed();
                    let (x, y, width, height) = sticky_device_bounds(&existing.record, scale);
                    if native != 0 {
                        let _ = self.platform.send_command(PlatformCommand::SetWindowBounds(
                            SetWindowBoundsCommand {
                                window_handle: native,
                                x,
                                y,
                                width,
                                height,
                            },
                        ));
                    }
                }
                if start_word_split && item.kind == ClipboardKind::Text {
                    existing.record.word_split_mode = true;
                }
                let record = existing.record.clone();
                cx.defer(move |cx| {
                    view.update(cx, |view, cx| {
                        view.sync_record_and_item(item, record, cx);
                    });
                });
                if native != 0 {
                    let _ = self.platform.send_command(PlatformCommand::ActivateWindow(
                        ActivateWindowCommand {
                            window_handle: native,
                        },
                    ));
                }
                self.persist_sticky_notes(cx);
                info!(
                    event = "clipboard.sticky.focused_existing",
                    item_id, start_word_split
                );
                cx.notify();
                return;
            }
        }

        if self.sticky_notes.notes.len() >= MAX_OPEN_STICKY_NOTES {
            self.notify_error(
                "clipboard-sticky-limit",
                "桌面便签数量已达上限",
                "最多同时打开 16 个桌面便签，请先关闭不再需要的便签。",
                cx,
            );
            return;
        }

        let record = self
            .sticky_notes
            .next_default_record(&item, start_word_split);
        self.spawn_sticky_window(item, record, true, true, cx);
    }

    fn spawn_sticky_window(
        &mut self,
        item: ClipboardItem,
        record: StickyNoteRecord,
        persist_after: bool,
        activate: bool,
        cx: &mut Context<Self>,
    ) {
        let item_id = item.id;
        let bounds = Bounds::new(
            point(px(record.x as f32), px(record.y as f32)),
            size(px(record.width as f32), px(record.height as f32)),
        );
        let application = cx.entity().downgrade();
        let close_application = application.clone();
        let view_slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let hwnd_slot = std::rc::Rc::new(std::cell::RefCell::new(0_i64));
        let scale_slot = std::rc::Rc::new(std::cell::RefCell::new(1.0_f32));
        let opened_view = std::rc::Rc::clone(&view_slot);
        let opened_hwnd = std::rc::Rc::clone(&hwnd_slot);
        let opened_scale = std::rc::Rc::clone(&scale_slot);
        let record_for_view = record.clone();

        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                focus: activate,
                show: false,
                kind: WindowKind::PopUp,
                is_movable: true,
                // Keep bottom-right grip resizing via BeginWindowResize without a ~8 DIP
                // WM_NCHITTEST border stealing clicks from top-right buttons or collapsed bar.
                is_resizable: false,
                is_minimizable: false,
                display_id: None,
                window_background: WindowBackgroundAppearance::Transparent,
                app_id: Some("NxTools.ClipboardSticky".into()),
                window_min_size: Some(size(
                    px(STICKY_COLLAPSED_WIDTH as f32),
                    px(STICKY_COLLAPSED_HEIGHT as f32),
                )),
                window_decorations: Some(WindowDecorations::Client),
                app_owns_titlebar_drag: false,
                inactive_frame_interval: None,
                icon: None,
                tabbing_identifier: None,
                ..Default::default()
            },
            move |window, cx| {
                *opened_hwnd.borrow_mut() = native_window_handle(window).unwrap_or(0);
                *opened_scale.borrow_mut() = window.scale_factor();
                window.on_window_should_close(cx, move |_, cx| {
                    let app = close_application.clone();
                    cx.defer(move |cx| {
                        let _ = app.update(cx, |app, cx| {
                            app.unregister_closed_sticky_note(item_id, cx);
                        });
                    });
                    true
                });
                let view = cx.new(|cx| {
                    crate::ui::sticky_note::StickyNoteView::new(
                        item,
                        record_for_view,
                        application,
                        window,
                        cx,
                    )
                });
                *opened_view.borrow_mut() = Some(view.clone());
                cx.new(|cx| crate::ui::popup_surface::root(view, window, cx))
            },
        );

        match result {
            Ok(handle) => {
                let window_handle: AnyWindowHandle = handle.into();
                let native = *hwnd_slot.borrow();
                let scale = *scale_slot.borrow();
                let (x, y, width, height) = sticky_device_bounds(&record, scale);
                if native != 0 {
                    let _ = self
                        .platform
                        .send_command(PlatformCommand::SetWindowTopmost(SetWindowTopmostCommand {
                            window_handle: native,
                            enabled: true,
                        }));
                    let _ = self.platform.send_command(PlatformCommand::SetWindowBounds(
                        SetWindowBoundsCommand {
                            window_handle: native,
                            x,
                            y,
                            width,
                            height,
                        },
                    ));
                }
                if let Some(view) = view_slot.borrow_mut().take() {
                    self.sticky_notes.notes.insert(
                        item_id,
                        ActiveStickyWindow {
                            window: window_handle,
                            view,
                            native_hwnd: native,
                            record,
                        },
                    );
                    if persist_after {
                        self.persist_sticky_notes(cx);
                    }
                    if native != 0 {
                        let platform = self.platform.clone();
                        let owner = cx.entity().downgrade();
                        cx.defer(move |cx| {
                            crate::ui::material::runtime::when_ready(
                                window_handle,
                                platform,
                                MaterialSurface::Transient,
                                Duration::from_secs(3),
                                move |material_result, cx| {
                                    let _ = owner.update(cx, |app, cx| {
                                        app.reveal_sticky_after_material(
                                            item_id,
                                            window_handle,
                                            activate,
                                            material_result,
                                            cx,
                                        );
                                    });
                                },
                                cx,
                            );
                        });
                    }
                    info!(
                        event = "clipboard.sticky.opened",
                        item_id,
                        activate,
                        open_count = self.sticky_notes.notes.len()
                    );
                }
            }
            Err(error) => {
                warn!(event = "clipboard.sticky.open_failed", item_id, %error);
            }
        }
        cx.notify();
    }

    fn reveal_sticky_after_material(
        &mut self,
        item_id: i64,
        window_handle: AnyWindowHandle,
        activate: bool,
        material_result: Result<(), &'static str>,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self
            .sticky_notes
            .notes
            .get(&item_id)
            .filter(|note| note.window == window_handle)
        else {
            return;
        };
        if let Err(reason) = material_result {
            warn!(
                event = "clipboard.sticky.material_fallback",
                item_id,
                window_handle = active.native_hwnd,
                reason
            );
            // Keep runtime watching so a later material/theme change still reconciles this window.
            crate::ui::material::runtime::watch(
                window_handle,
                self.platform.clone(),
                active.native_hwnd,
                MaterialSurface::Transient,
                cx,
            );
        }
        if active.native_hwnd != 0 {
            let _ = self
                .platform
                .send_command(PlatformCommand::SetWindowVisibility(
                    SetWindowVisibilityCommand {
                        window_handle: active.native_hwnd,
                        visible: true,
                    },
                ));
            if activate {
                let _ = self.platform.send_command(PlatformCommand::ActivateWindow(
                    ActivateWindowCommand {
                        window_handle: active.native_hwnd,
                    },
                ));
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn register_sticky_for_test(
        &mut self,
        item_id: i64,
        window: AnyWindowHandle,
        view: Entity<crate::ui::sticky_note::StickyNoteView>,
        native_hwnd: i64,
        record: StickyNoteRecord,
    ) {
        self.sticky_notes.notes.insert(
            item_id,
            ActiveStickyWindow {
                window,
                view,
                native_hwnd,
                record,
            },
        );
    }

    #[cfg(test)]
    pub(crate) fn has_sticky_for_test(&self, item_id: i64) -> bool {
        self.sticky_notes.notes.contains_key(&item_id)
    }

    pub(crate) fn unregister_closed_sticky_note(&mut self, item_id: i64, cx: &mut Context<Self>) {
        if self.sticky_notes.notes.remove(&item_id).is_some() {
            self.persist_sticky_notes(cx);
            info!(
                event = "clipboard.sticky.closed_externally",
                item_id,
                remaining = self.sticky_notes.notes.len()
            );
            cx.notify();
        }
    }

    pub(crate) fn close_sticky_note(
        &mut self,
        item_id: i64,
        persist_removal: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.sticky_notes.notes.remove(&item_id) else {
            return;
        };
        let _ = active.window.update(cx, |_, window, _| {
            window.remove_window();
        });
        if persist_removal {
            self.persist_sticky_notes(cx);
        }
        info!(
            event = "clipboard.sticky.closed",
            item_id,
            persist_removal,
            remaining = self.sticky_notes.notes.len()
        );
        cx.notify();
    }

    pub(crate) fn close_all_sticky_notes(&mut self, reason: &'static str, cx: &mut Context<Self>) {
        // The file keeps the open notes for the next start, so it must be current before the drain.
        self.flush_sticky_notes();
        let drained: Vec<(i64, ActiveStickyWindow)> = self.sticky_notes.notes.drain().collect();
        if drained.is_empty() {
            return;
        }
        for (_, active) in drained {
            let _ = active.window.update(cx, |_, window, _| {
                window.remove_window();
            });
        }
        info!(event = "clipboard.sticky.closed_all", reason);
        cx.notify();
    }

    pub(crate) fn prune_deleted_sticky_note(&mut self, item_id: i64, cx: &mut Context<Self>) {
        self.close_sticky_note(item_id, true, cx);
    }

    pub(crate) fn toggle_sticky_collapse(&mut self, item_id: i64, cx: &mut Context<Self>) {
        let Some(window_handle) = self.sticky_notes.notes.get(&item_id).map(|n| n.window) else {
            return;
        };
        let scale = window_handle
            .update(cx, |_, window, _| window.scale_factor())
            .unwrap_or(1.0);
        let Some(active) = self.sticky_notes.notes.get_mut(&item_id) else {
            return;
        };
        let collapsed = active.record.toggle_collapsed();
        let record = active.record.clone();
        let (x, y, width, height) = sticky_device_bounds(&record, scale);
        let native = active.native_hwnd;
        let view = active.view.clone();
        if native != 0 {
            let _ = self.platform.send_command(PlatformCommand::SetWindowBounds(
                SetWindowBoundsCommand {
                    window_handle: native,
                    x,
                    y,
                    width,
                    height,
                },
            ));
        }
        cx.defer(move |cx| {
            view.update(cx, |view, cx| view.sync_record(record, cx));
        });
        self.persist_sticky_notes(cx);
        info!(
            event = "clipboard.sticky.collapsed_toggled",
            item_id, collapsed
        );
        cx.notify();
    }

    pub(crate) fn cycle_sticky_opacity(&mut self, item_id: i64, cx: &mut Context<Self>) {
        let Some(active) = self.sticky_notes.notes.get_mut(&item_id) else {
            return;
        };
        let opacity = active.record.cycle_opacity();
        let record = active.record.clone();
        let view = active.view.clone();
        cx.defer(move |cx| {
            view.update(cx, |view, cx| view.sync_record(record, cx));
        });
        self.persist_sticky_notes(cx);
        info!(event = "clipboard.sticky.opacity_changed", item_id, opacity);
        cx.notify();
    }

    pub(crate) fn set_sticky_word_split_mode(
        &mut self,
        item_id: i64,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.sticky_notes.notes.get_mut(&item_id) else {
            return;
        };
        active.record.word_split_mode = enabled;
        let record = active.record.clone();
        let view = active.view.clone();
        cx.defer(move |cx| {
            view.update(cx, |view, cx| view.sync_record(record, cx));
        });
        self.persist_sticky_notes(cx);
        cx.notify();
    }

    pub(crate) fn update_sticky_bounds(
        &mut self,
        item_id: i64,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.sticky_notes.notes.get_mut(&item_id) else {
            return;
        };
        active.record.x = x;
        active.record.y = y;
        active.record.width = width;
        active.record.height = height;
        if !active.record.collapsed {
            active.record.expanded_width = width;
            active.record.expanded_height = height;
        }
        self.sticky_notes.revision += 1;
        self.sticky_notes.bounds_write = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(STICKY_BOUNDS_WRITE_DELAY)
                .await;
            let _ = this.update(cx, |app, cx| app.write_sticky_notes(cx));
        }));
    }

    pub(crate) fn begin_sticky_window_move(&self, item_id: i64) {
        if let Some(active) = self.sticky_notes.notes.get(&item_id)
            && active.native_hwnd != 0
        {
            let _ = self.platform.send_command(PlatformCommand::BeginWindowMove(
                BeginWindowMoveCommand {
                    window_handle: active.native_hwnd,
                },
            ));
        }
    }

    pub(crate) fn begin_sticky_window_resize(&self, item_id: i64, edge: WindowResizeEdge) {
        if let Some(active) = self.sticky_notes.notes.get(&item_id)
            && active.native_hwnd != 0
        {
            let _ = self
                .platform
                .send_command(PlatformCommand::BeginWindowResize(
                    BeginWindowResizeCommand {
                        window_handle: active.native_hwnd,
                        edge: Some(edge),
                    },
                ));
        }
    }

    pub(crate) fn save_sticky_text(
        &mut self,
        item_id: i64,
        new_text: String,
        cx: &mut Context<Self>,
    ) {
        let worker = self.history_worker.clone();
        let app = cx.entity().downgrade();
        let started = Instant::now();
        cx.spawn(async move |_, cx| {
            let updated = worker.set_edited_text_async(item_id, &new_text).await;
            let _ = app.update(cx, |app, cx| match updated {
                Ok(updated_item) => {
                    if let Some(active) = app.sticky_notes.notes.get(&item_id) {
                        let view = active.view.clone();
                        let record = active.record.clone();
                        let item_clone = updated_item.clone();
                        cx.defer(move |cx| {
                            view.update(cx, |view, cx| {
                                view.sync_record_and_item(item_clone, record, cx);
                                view.mark_text_saved(cx);
                            });
                        });
                    }
                    info!(
                        event = "clipboard.sticky.text_saved",
                        item_id,
                        elapsed_ms = started.elapsed().as_millis()
                    );
                    cx.notify();
                }
                Err(error) => {
                    warn!(event = "clipboard.sticky.text_save_failed", item_id, %error);
                }
            });
        })
        .detach();
    }

    pub(crate) fn send_sticky_text_action(
        &mut self,
        text: String,
        paste_after_write: bool,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() || !self.config.clipboard.enabled {
            return;
        }
        let target = if paste_after_write {
            let Some(fg) = self.last_external_foreground.clone() else {
                return;
            };
            fg
        } else {
            nxtools_protocol::ForegroundContext {
                window_handle: 0,
                focus_window_handle: 0,
                process_id: 0,
                process_name: String::new(),
                window_title: String::new(),
            }
        };
        let command_id = uuid::Uuid::new_v4();
        let action = if paste_after_write {
            ClipboardAction::OriginalPaste
        } else {
            ClipboardAction::CopyOnly
        };
        self.arm_action_capture_suppression(
            command_id,
            action,
            SuppressedWritePayload::Text(text.clone()),
        );
        let cmd = PlatformCommand::PasteText(PasteTextCommand {
            text,
            paste_after_write,
            target_window_handle: target.window_handle,
            target_focus_window_handle: target.focus_window_handle,
        });
        if let Err(error) = self.platform.send_command_with_id(cmd, command_id) {
            warn!(event = "clipboard.sticky.text_action_failed", %error);
        }
        cx.notify();
    }

    pub(crate) fn restore_sticky_notes_on_startup(&mut self, cx: &mut Context<Self>) {
        if self.sticky_notes.restored_once || !self.config.clipboard.enabled {
            return;
        }
        self.sticky_notes.restored_once = true;
        let state_path = StickyNoteRegistry::state_path(&self.config_path);
        let records = StickyNoteRegistry::load_records(&state_path);
        if records.is_empty() {
            return;
        }
        let worker = self.history_worker.clone();
        let app = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let mut hydrated = Vec::new();
            for record in records.into_iter().take(MAX_OPEN_STICKY_NOTES) {
                if let Ok(item) = worker.active_item_async(record.item_id).await {
                    hydrated.push((item, record));
                }
            }
            let _ = app.update(cx, |app, cx| {
                if !app.config.clipboard.enabled {
                    return;
                }
                let mut restored_count = 0usize;
                for (item, record) in hydrated {
                    if app.sticky_notes.notes.contains_key(&record.item_id)
                        || app.sticky_notes.notes.len() >= MAX_OPEN_STICKY_NOTES
                    {
                        continue;
                    }
                    app.spawn_sticky_window(item, record, false, false, cx);
                    restored_count += 1;
                }
                app.persist_sticky_notes(cx);
                info!(event = "clipboard.sticky.restored", restored_count);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticky_record_opacity_collapse_and_persistence_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("sticky.json");

        let mut rec = StickyNoteRecord {
            item_id: 42,
            x: 100,
            y: 120,
            width: 340,
            height: 280,
            expanded_width: 340,
            expanded_height: 280,
            opacity_level: 0,
            collapsed: false,
            word_split_mode: false,
        };
        assert_eq!(rec.opacity(), 1.0);
        assert_eq!(rec.cycle_opacity(), 0.90);
        assert_eq!(rec.cycle_opacity(), 0.80);

        assert!(rec.toggle_collapsed());
        assert_eq!(rec.width, STICKY_COLLAPSED_WIDTH);
        assert_eq!(rec.height, STICKY_COLLAPSED_HEIGHT);
        assert!(!rec.toggle_collapsed());
        assert_eq!(rec.width, 340);
        assert_eq!(rec.height, 280);

        StickyNoteRegistry::save_records(&path, std::slice::from_ref(&rec));
        let loaded = StickyNoteRegistry::load_records(&path);
        assert_eq!(loaded, vec![rec]);
    }
}
