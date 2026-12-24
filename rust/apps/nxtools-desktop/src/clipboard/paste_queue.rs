use std::collections::HashMap;

use nxtools_clipboard::{ClipboardItem, ClipboardKind};

pub(crate) const MAX_QUEUE_ITEMS: usize = 100;
pub(crate) const MAX_QUEUE_BYTES: usize = 128 * 1024 * 1024;
pub(crate) const DEFAULT_COMPLETED_RETAIN_SECS: u64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueueStepDirection {
    Next,
    Previous,
    Repeat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PasteQueueOptions {
    pub(crate) reverse: bool,
    pub(crate) loop_paste: bool,
    pub(crate) keep_completed: bool,
    pub(crate) allow_duplicates: bool,
}

impl Default for PasteQueueOptions {
    fn default() -> Self {
        Self {
            reverse: false,
            loop_paste: false,
            keep_completed: false,
            allow_duplicates: true,
        }
    }
}

impl PasteQueueOptions {
    pub(crate) const fn retains_completed(self) -> bool {
        self.keep_completed || self.loop_paste
    }
}

#[derive(Debug, Clone)]
pub(crate) struct QueueEntry {
    pub(crate) uid: u64,
    pub(crate) source_item_id: Option<i64>,
    pub(crate) item: ClipboardItem,
    pub(crate) edited_plain_text: Option<String>,
    pub(crate) byte_len: usize,
}

impl QueueEntry {
    pub(crate) fn effective_item(&self) -> ClipboardItem {
        if let Some(edited) = &self.edited_plain_text {
            let mut copy = self.item.clone();
            copy.kind = ClipboardKind::Text;
            copy.text = edited.clone();
            copy.image_path.clear();
            copy.file_paths.clear();
            copy
        } else {
            self.item.clone()
        }
    }

    pub(crate) fn preview(&self) -> String {
        if let Some(edited) = &self.edited_plain_text {
            return preview_text_line(edited);
        }
        queue_item_preview(&self.item)
    }

    pub(crate) fn editable_text(&self) -> Option<String> {
        if let Some(edited) = &self.edited_plain_text {
            return Some(edited.clone());
        }
        (self.item.kind == ClipboardKind::Text).then(|| self.item.text.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PasteQueueEntrySnapshot {
    pub(crate) uid: u64,
    pub(crate) source_item_id: Option<i64>,
    pub(crate) preview: String,
    pub(crate) kind: ClipboardKind,
    pub(crate) pasted: bool,
    pub(crate) is_next: bool,
    pub(crate) editable_text: Option<String>,
    pub(crate) saved_in_history: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PasteQueueSnapshot {
    pub(crate) positions: HashMap<i64, usize>,
    pub(crate) len: usize,
    pub(crate) cursor: usize,
    pub(crate) pending_len: usize,
    pub(crate) reverse: bool,
    pub(crate) loop_paste: bool,
    pub(crate) keep_completed: bool,
    pub(crate) is_completed: bool,
    pub(crate) next_uid: Option<u64>,
    pub(crate) next_item_id: Option<i64>,
    pub(crate) next_preview: Option<String>,
    pub(crate) entries: Vec<PasteQueueEntrySnapshot>,
}

#[derive(Debug)]
pub(crate) struct SequentialPasteQueue {
    items: Vec<QueueEntry>,
    cursor: usize,
    next_uid: u64,
    options: PasteQueueOptions,
}

impl Default for SequentialPasteQueue {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            cursor: 0,
            next_uid: 1,
            options: PasteQueueOptions::default(),
        }
    }
}

impl SequentialPasteQueue {
    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn cursor(&self) -> usize {
        self.cursor
    }

    pub(crate) fn options(&self) -> PasteQueueOptions {
        self.options
    }

    pub(crate) fn set_options(&mut self, options: PasteQueueOptions) {
        self.options = options;
    }

    pub(crate) fn is_completed(&self) -> bool {
        !self.items.is_empty() && self.cursor >= self.items.len() && !self.options.loop_paste
    }

    /// Toggles history-item membership: removes if present, otherwise appends to tail.
    /// Returns `true` if the item is now queued.
    pub(crate) fn toggle(&mut self, item: ClipboardItem) -> bool {
        if let Some(pos) = self
            .items
            .iter()
            .position(|queued| queued.source_item_id == Some(item.id) || queued.item.id == item.id)
        {
            self.remove_index(pos);
            false
        } else {
            let source_id = (item.id > 0).then_some(item.id);
            let _ = self.enqueue_snapshot(item, source_id);
            true
        }
    }

    #[cfg(test)]
    pub(crate) fn contains(&self, item_id: i64) -> bool {
        self.items
            .iter()
            .any(|entry| entry.source_item_id == Some(item_id) || entry.item.id == item_id)
    }

    #[cfg(test)]
    pub(crate) fn enqueue(&mut self, item: ClipboardItem) -> bool {
        if self.contains(item.id) {
            return false;
        }
        let source_id = (item.id > 0).then_some(item.id);
        self.enqueue_snapshot(item, source_id).is_ok()
    }

    /// Enqueue one snapshot respecting FIFO/LIFO, duplicate policy, and 100-item / 128 MiB caps.
    pub(crate) fn enqueue_snapshot(
        &mut self,
        item: ClipboardItem,
        source_item_id: Option<i64>,
    ) -> Result<u64, String> {
        let start_new_round = self.cursor >= self.items.len()
            && !self.items.is_empty()
            && !self.options.retains_completed();
        let active_slice = if start_new_round {
            &[][..]
        } else {
            self.items.as_slice()
        };

        let incoming_bytes = estimate_item_bytes(&item);
        if !self.options.allow_duplicates
            && active_slice
                .iter()
                .any(|existing| items_match_content(&existing.effective_item(), &item))
        {
            return Err("粘贴队列已包含相同内容".into());
        }
        let current_bytes: usize = active_slice.iter().map(|e| e.byte_len).sum();
        if active_slice.len() >= MAX_QUEUE_ITEMS
            || current_bytes.saturating_add(incoming_bytes) > MAX_QUEUE_BYTES
        {
            return Err("粘贴队列已达 100 条或 128 MiB 上限".into());
        }

        if start_new_round {
            self.items.clear();
            self.cursor = 0;
        }

        let uid = self.alloc_uid();
        let entry = QueueEntry {
            uid,
            source_item_id,
            item,
            edited_plain_text: None,
            byte_len: incoming_bytes,
        };
        let insert_at = if self.options.reverse {
            self.cursor.min(self.items.len())
        } else {
            self.items.len()
        };
        self.items.insert(insert_at, entry);
        Ok(uid)
    }

    /// Atomically enqueue a batch of items; fails without partial mutation if caps/duplicates reject.
    pub(crate) fn enqueue_batch(&mut self, batch: Vec<ClipboardItem>) -> Result<usize, String> {
        if batch.is_empty() {
            return Ok(0);
        }
        let start_new_round = self.cursor >= self.items.len()
            && !self.items.is_empty()
            && !self.options.retains_completed();
        let active_slice = if start_new_round {
            &[][..]
        } else {
            self.items.as_slice()
        };

        let incoming_bytes: usize = batch.iter().map(estimate_item_bytes).sum();
        let current_bytes: usize = active_slice.iter().map(|e| e.byte_len).sum();
        if active_slice.len().saturating_add(batch.len()) > MAX_QUEUE_ITEMS
            || current_bytes.saturating_add(incoming_bytes) > MAX_QUEUE_BYTES
        {
            return Err("批量入队将超出 100 条或 128 MiB 上限".into());
        }
        if !self.options.allow_duplicates {
            for (idx, candidate) in batch.iter().enumerate() {
                if active_slice
                    .iter()
                    .any(|e| items_match_content(&e.effective_item(), candidate))
                    || batch[..idx]
                        .iter()
                        .any(|prev| items_match_content(prev, candidate))
                {
                    return Err("所选内容与队列已有重复项".into());
                }
            }
        }

        if start_new_round {
            self.items.clear();
            self.cursor = 0;
        }
        let count = batch.len();
        for item in batch {
            let source_id = (item.id > 0).then_some(item.id);
            let byte_len = estimate_item_bytes(&item);
            let uid = self.alloc_uid();
            let entry = QueueEntry {
                uid,
                source_item_id: source_id,
                item,
                edited_plain_text: None,
                byte_len,
            };
            let insert_at = if self.options.reverse {
                self.cursor.min(self.items.len())
            } else {
                self.items.len()
            };
            self.items.insert(insert_at, entry);
        }
        Ok(count)
    }

    #[cfg(test)]
    pub(crate) fn peek_next(&self) -> Option<&ClipboardItem> {
        self.target_entry(QueueStepDirection::Next)
            .map(|(_, entry)| &entry.item)
    }

    #[cfg(test)]
    pub(crate) fn entry_by_uid(&self, uid: u64) -> Option<&QueueEntry> {
        self.items.iter().find(|entry| entry.uid == uid)
    }

    pub(crate) fn target_entry(&self, dir: QueueStepDirection) -> Option<(usize, &QueueEntry)> {
        let len = self.items.len();
        if len == 0 {
            return None;
        }
        let index = match dir {
            QueueStepDirection::Next => {
                if self.cursor < len {
                    Some(self.cursor)
                } else if self.options.loop_paste {
                    Some(0)
                } else {
                    None
                }
            }
            QueueStepDirection::Previous => {
                if self.cursor >= 2 {
                    Some(self.cursor - 2)
                } else if self.options.loop_paste {
                    Some(len - 1)
                } else {
                    None
                }
            }
            QueueStepDirection::Repeat => {
                if self.cursor > 0 && self.cursor <= len {
                    Some(self.cursor - 1)
                } else if self.options.loop_paste {
                    Some(len - 1)
                } else {
                    None
                }
            }
        }?;
        self.items.get(index).map(|entry| (index, entry))
    }

    /// Commit cursor progression ONLY after Windows confirms paste success.
    /// Repeat keeps cursor unchanged; Next/Previous moves cursor to `index + 1`.
    pub(crate) fn commit_step_success(&mut self, uid: u64, dir: QueueStepDirection) -> bool {
        let Some(index) = self.items.iter().position(|entry| entry.uid == uid) else {
            return false;
        };
        if dir != QueueStepDirection::Repeat {
            self.cursor = (index + 1).min(self.items.len());
        }
        true
    }

    pub(crate) fn set_next_entry(&mut self, uid: u64) -> bool {
        let Some(index) = self.items.iter().position(|entry| entry.uid == uid) else {
            return false;
        };
        self.cursor = index;
        true
    }

    pub(crate) fn move_entry(&mut self, from: usize, to: usize) -> bool {
        if from >= self.items.len() || to >= self.items.len() || from == to {
            return false;
        }
        let entry = self.items.remove(from);
        let was_pasted = from < self.cursor;
        let now_pasted = to < self.cursor;
        self.cursor = self.cursor - usize::from(was_pasted) + usize::from(now_pasted);
        self.items.insert(to, entry);
        true
    }

    pub(crate) fn reverse_pending(&mut self) -> bool {
        self.options.reverse = !self.options.reverse;
        if self.items.is_empty() {
            return false;
        }
        if self.options.loop_paste && self.cursor >= self.items.len() {
            self.cursor = 0;
        }
        if self.cursor < self.items.len() {
            self.items[self.cursor..].reverse();
            true
        } else {
            false
        }
    }

    pub(crate) fn swap_next_two(&mut self) -> bool {
        if self.options.loop_paste && self.cursor >= self.items.len() && self.items.len() >= 2 {
            self.cursor = 0;
        }
        if self.cursor + 1 < self.items.len() {
            self.items.swap(self.cursor, self.cursor + 1);
            true
        } else {
            false
        }
    }

    pub(crate) fn reset_cursor(&mut self) {
        self.cursor = 0;
    }

    pub(crate) fn toggle_loop_paste(&mut self) -> bool {
        self.options.loop_paste = !self.options.loop_paste;
        self.options.loop_paste
    }

    pub(crate) fn edit_entry_plain_text(&mut self, uid: u64, text: String) -> bool {
        let Some(entry) = self.items.iter_mut().find(|entry| entry.uid == uid) else {
            return false;
        };
        entry.byte_len = text.len();
        entry.edited_plain_text = Some(text);
        true
    }

    pub(crate) fn remove_uid(&mut self, uid: u64) -> bool {
        let Some(pos) = self.items.iter().position(|entry| entry.uid == uid) else {
            return false;
        };
        self.remove_index(pos);
        true
    }

    /// Legacy compatibility helper: removes the active front item matching `item_id`.
    pub(crate) fn advance_if_front(&mut self, item_id: i64) -> Option<ClipboardItem> {
        let index = self.cursor.min(self.items.len());
        if self
            .items
            .get(index)
            .is_some_and(|front| front.source_item_id == Some(item_id) || front.item.id == item_id)
        {
            Some(self.items.remove(index).effective_item())
        } else {
            None
        }
    }

    /// Legacy compatibility helper: skips the current next pending item.
    pub(crate) fn skip_next(&mut self) -> Option<ClipboardItem> {
        let index = self.cursor.min(self.items.len());
        if index < self.items.len() {
            Some(self.items.remove(index).effective_item())
        } else {
            None
        }
    }

    pub(crate) fn remove_item(&mut self, item_id: i64) -> bool {
        let mut removed = false;
        let mut idx = 0;
        while idx < self.items.len() {
            if self.items[idx].source_item_id == Some(item_id) || self.items[idx].item.id == item_id
            {
                self.remove_index(idx);
                removed = true;
            } else {
                idx += 1;
            }
        }
        removed
    }

    pub(crate) fn clear(&mut self) -> usize {
        let count = self.items.len();
        self.items.clear();
        self.cursor = 0;
        count
    }

    pub(crate) fn snapshot(&self) -> PasteQueueSnapshot {
        let mut positions = HashMap::new();
        let next_idx = self.target_entry(QueueStepDirection::Next).map(|(i, _)| i);
        let mut pending_ordinal = 0usize;
        let mut entries = Vec::with_capacity(self.items.len());

        for (index, entry) in self.items.iter().enumerate() {
            let pasted = index < self.cursor;
            if !pasted {
                pending_ordinal += 1;
                if let Some(id) = entry.source_item_id {
                    positions.entry(id).or_insert(pending_ordinal);
                } else if entry.item.id > 0 {
                    positions.entry(entry.item.id).or_insert(pending_ordinal);
                }
            }
            entries.push(PasteQueueEntrySnapshot {
                uid: entry.uid,
                source_item_id: entry.source_item_id,
                preview: entry.preview(),
                kind: if entry.edited_plain_text.is_some() {
                    ClipboardKind::Text
                } else {
                    entry.item.kind
                },
                pasted,
                is_next: next_idx == Some(index),
                editable_text: entry.editable_text(),
                saved_in_history: entry.source_item_id.is_some(),
            });
        }

        let next = next_idx.and_then(|idx| self.items.get(idx));
        PasteQueueSnapshot {
            positions,
            len: self.items.len(),
            cursor: self.cursor.min(self.items.len()),
            pending_len: self.items.len().saturating_sub(self.cursor),
            reverse: self.options.reverse,
            loop_paste: self.options.loop_paste,
            keep_completed: self.options.keep_completed,
            is_completed: self.is_completed(),
            next_uid: next.map(|e| e.uid),
            next_item_id: next.map(|e| e.source_item_id.unwrap_or(e.item.id)),
            next_preview: next.map(QueueEntry::preview),
            entries,
        }
    }

    fn alloc_uid(&mut self) -> u64 {
        let uid = self.next_uid;
        self.next_uid = self.next_uid.wrapping_add(1).max(1);
        uid
    }

    fn remove_index(&mut self, index: usize) {
        self.items.remove(index);
        if index < self.cursor {
            self.cursor = self.cursor.saturating_sub(1);
        }
        self.cursor = self.cursor.min(self.items.len());
    }
}

fn estimate_item_bytes(item: &ClipboardItem) -> usize {
    match item.kind {
        ClipboardKind::Text => item.text.len(),
        ClipboardKind::Image => item.image_path.len().max(1024),
        ClipboardKind::Files => item
            .file_paths
            .iter()
            .map(String::len)
            .sum::<usize>()
            .max(64),
    }
}

fn items_match_content(a: &ClipboardItem, b: &ClipboardItem) -> bool {
    a.kind == b.kind
        && a.text == b.text
        && a.image_path == b.image_path
        && a.file_paths == b.file_paths
}

fn preview_text_line(text: &str) -> String {
    let trimmed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = trimmed.chars();
    let head: String = chars.by_ref().take(28).collect();
    if head.is_empty() {
        "文本条目".into()
    } else if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

pub(crate) fn queue_item_preview(item: &ClipboardItem) -> String {
    match item.kind {
        ClipboardKind::Text => preview_text_line(&item.text),
        ClipboardKind::Image => {
            if item.image_width > 0 && item.image_height > 0 {
                format!("图片 {}×{}", item.image_width, item.image_height)
            } else {
                "图片".into()
            }
        }
        ClipboardKind::Files => {
            if item.file_paths.len() == 1 {
                std::path::Path::new(&item.file_paths[0])
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("文件")
                    .to_owned()
            } else {
                format!("{} 个文件", item.file_paths.len())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_item(id: i64, text: &str) -> ClipboardItem {
        ClipboardItem {
            id,
            kind: ClipboardKind::Text,
            text: text.into(),
            image_path: String::new(),
            image_width: 0,
            image_height: 0,
            file_paths: Vec::new(),
            source: nxtools_clipboard::CaptureSource {
                window_handle: 0,
                process_id: 0,
                process_name: "App".into(),
                process_icon_path: String::new(),
                window_title: String::new(),
            },
            captured_at_unix_ms: id * 1000,
            last_used_at_unix_ms: id * 1000,
            copy_count: 1,
            is_favorite: false,
            is_pinned: false,
            deleted_at_unix_ms: None,
        }
    }

    #[test]
    fn sequential_paste_queue_enqueues_advances_skips_and_clears_in_fifo_order() {
        let mut queue = SequentialPasteQueue::default();
        assert!(queue.is_empty());

        let first = text_item(1, "alpha");
        let second = text_item(2, "beta");
        let third = text_item(3, "gamma");

        assert!(queue.enqueue(first.clone()));
        assert!(!queue.enqueue(first.clone())); // deduplicates by id
        assert!(queue.enqueue(second.clone()));
        assert!(queue.enqueue(third.clone()));
        assert_eq!(queue.len(), 3);

        let snap = queue.snapshot();
        assert_eq!(snap.next_item_id, Some(1));
        assert_eq!(snap.positions.get(&1), Some(&1));
        assert_eq!(snap.positions.get(&2), Some(&2));
        assert_eq!(snap.positions.get(&3), Some(&3));

        // Failure to paste keeps item 1 at front; wrong item id never advances front.
        assert!(queue.advance_if_front(99).is_none());
        assert_eq!(queue.peek_next().map(|i| i.id), Some(1));

        // Confirmed paste advances front.
        assert_eq!(queue.advance_if_front(1).map(|i| i.id), Some(1));
        assert_eq!(queue.peek_next().map(|i| i.id), Some(2));

        // Skip advances past item 2.
        assert_eq!(queue.skip_next().map(|i| i.id), Some(2));
        assert_eq!(queue.peek_next().map(|i| i.id), Some(3));

        // Toggle removes queued item 3.
        assert!(!queue.toggle(third.clone()));
        assert!(queue.is_empty());

        assert!(queue.toggle(first));
        assert!(queue.toggle(second));
        assert_eq!(queue.clear(), 2);
        assert!(queue.is_empty());
    }

    #[test]
    fn sequential_paste_queue_prunes_deleted_items_from_head_and_middle() {
        let mut queue = SequentialPasteQueue::default();
        assert!(queue.enqueue(text_item(1, "first")));
        assert!(queue.enqueue(text_item(2, "second")));
        assert!(queue.enqueue(text_item(3, "third")));

        assert!(queue.remove_item(2));
        assert!(!queue.remove_item(2));
        assert_eq!(queue.len(), 2);
        assert_eq!(queue.peek_next().map(|i| i.id), Some(1));

        assert!(queue.remove_item(1));
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.peek_next().map(|i| i.id), Some(3));
        assert_eq!(queue.snapshot().positions.get(&3), Some(&1));
    }

    #[test]
    fn queue_supports_lifo_previous_repeat_loop_swap_reverse_reorder_and_edit() {
        let mut queue = SequentialPasteQueue::default();
        queue.set_options(PasteQueueOptions {
            reverse: false,
            loop_paste: false,
            keep_completed: false,
            allow_duplicates: true,
        });
        let u1 = queue
            .enqueue_snapshot(text_item(1, "A"), Some(1))
            .expect("A");
        let u2 = queue
            .enqueue_snapshot(text_item(2, "B"), Some(2))
            .expect("B");
        let u3 = queue
            .enqueue_snapshot(text_item(3, "C"), Some(3))
            .expect("C");

        // Paste A -> cursor 1, paste B -> cursor 2, paste C -> cursor 3 (completed).
        assert_eq!(
            queue
                .target_entry(QueueStepDirection::Next)
                .map(|(_, e)| e.uid),
            Some(u1)
        );
        assert!(queue.commit_step_success(u1, QueueStepDirection::Next));
        assert!(queue.commit_step_success(u2, QueueStepDirection::Next));
        assert!(queue.commit_step_success(u3, QueueStepDirection::Next));
        assert!(queue.is_completed());
        assert!(queue.target_entry(QueueStepDirection::Next).is_none());

        // Step backward -> targets B, committing moves cursor to 2 so next is C again.
        let prev = queue
            .target_entry(QueueStepDirection::Previous)
            .expect("previous B");
        assert_eq!(prev.1.uid, u2);
        assert!(queue.commit_step_success(u2, QueueStepDirection::Previous));
        assert_eq!(queue.cursor(), 2);
        assert_eq!(
            queue
                .target_entry(QueueStepDirection::Next)
                .map(|(_, e)| e.uid),
            Some(u3)
        );

        // Repeat targets B and keeps cursor at 2.
        let rep = queue
            .target_entry(QueueStepDirection::Repeat)
            .expect("repeat B");
        assert_eq!(rep.1.uid, u2);
        assert!(queue.commit_step_success(u2, QueueStepDirection::Repeat));
        assert_eq!(queue.cursor(), 2);

        // Enable loop paste and paste C -> Next wraps to A.
        assert!(queue.toggle_loop_paste());
        assert!(queue.commit_step_success(u3, QueueStepDirection::Next));
        assert_eq!(
            queue
                .target_entry(QueueStepDirection::Next)
                .map(|(_, e)| e.uid),
            Some(u1)
        );

        // Swap next two at loop boundary wraps cursor to 0 and swaps A/B.
        assert!(queue.swap_next_two());
        assert_eq!(queue.cursor(), 0);
        assert_eq!(
            queue
                .target_entry(QueueStepDirection::Next)
                .map(|(_, e)| e.uid),
            Some(u2)
        );

        // Reverse pending reverses [B, A, C] -> [C, A, B] and switches to LIFO.
        assert!(queue.reverse_pending());
        assert!(queue.options().reverse);
        assert_eq!(
            queue
                .target_entry(QueueStepDirection::Next)
                .map(|(_, e)| e.uid),
            Some(u3)
        );

        // Drag reorder moves index 2 (B) to index 0 -> B becomes next.
        assert!(queue.move_entry(2, 0));
        assert_eq!(
            queue
                .target_entry(QueueStepDirection::Next)
                .map(|(_, e)| e.uid),
            Some(u2)
        );

        // Inline plain text edit modifies queue copy only.
        assert!(queue.edit_entry_plain_text(u2, "B-edited".into()));
        assert_eq!(
            queue.entry_by_uid(u2).expect("u2").effective_item().text,
            "B-edited"
        );
    }

    #[test]
    fn enqueue_batch_enforces_limit_and_duplicate_atomicity() {
        let mut queue = SequentialPasteQueue::default();
        queue.set_options(PasteQueueOptions {
            allow_duplicates: false,
            ..Default::default()
        });
        assert!(queue.enqueue_snapshot(text_item(1, "dup"), Some(1)).is_ok());
        // Batch containing a duplicate fails atomically without adding the non-duplicate item.
        let err = queue.enqueue_batch(vec![text_item(2, "fresh"), text_item(3, "dup")]);
        assert!(err.is_err());
        assert_eq!(queue.len(), 1);
    }
}
