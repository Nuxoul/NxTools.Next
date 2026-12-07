use std::collections::{HashMap, VecDeque};

use nxtools_clipboard::{ClipboardItem, ClipboardKind};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PasteQueueSnapshot {
    pub(crate) positions: HashMap<i64, usize>,
    pub(crate) len: usize,
    pub(crate) next_item_id: Option<i64>,
    pub(crate) next_preview: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct SequentialPasteQueue {
    items: VecDeque<ClipboardItem>,
}

impl SequentialPasteQueue {
    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    /// Toggles membership: removes if present, otherwise appends to tail.
    /// Returns `true` if the item is now queued.
    pub(crate) fn toggle(&mut self, item: ClipboardItem) -> bool {
        if let Some(pos) = self.items.iter().position(|queued| queued.id == item.id) {
            self.items.remove(pos);
            false
        } else {
            self.items.push_back(item);
            true
        }
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn contains(&self, item_id: i64) -> bool {
        self.items.iter().any(|item| item.id == item_id)
    }

    #[cfg(test)]
    pub(crate) fn enqueue(&mut self, item: ClipboardItem) -> bool {
        if self.contains(item.id) {
            return false;
        }
        self.items.push_back(item);
        true
    }

    pub(crate) fn peek_next(&self) -> Option<&ClipboardItem> {
        self.items.front()
    }

    pub(crate) fn advance_if_front(&mut self, item_id: i64) -> Option<ClipboardItem> {
        if self.items.front().is_some_and(|front| front.id == item_id) {
            self.items.pop_front()
        } else {
            None
        }
    }

    pub(crate) fn skip_next(&mut self) -> Option<ClipboardItem> {
        self.items.pop_front()
    }

    pub(crate) fn remove_item(&mut self, item_id: i64) -> bool {
        if let Some(pos) = self.items.iter().position(|queued| queued.id == item_id) {
            self.items.remove(pos);
            true
        } else {
            false
        }
    }

    pub(crate) fn clear(&mut self) -> usize {
        let count = self.items.len();
        self.items.clear();
        count
    }

    pub(crate) fn snapshot(&self) -> PasteQueueSnapshot {
        let mut positions = HashMap::with_capacity(self.items.len());
        for (index, item) in self.items.iter().enumerate() {
            positions.insert(item.id, index + 1);
        }
        let next = self.items.front();
        PasteQueueSnapshot {
            positions,
            len: self.items.len(),
            next_item_id: next.map(|item| item.id),
            next_preview: next.map(queue_item_preview),
        }
    }
}

pub(crate) fn queue_item_preview(item: &ClipboardItem) -> String {
    match item.kind {
        ClipboardKind::Text => {
            let trimmed = item.text.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut chars = trimmed.chars();
            let head: String = chars.by_ref().take(24).collect();
            if head.is_empty() {
                "文本条目".into()
            } else if chars.next().is_some() {
                format!("{head}…")
            } else {
                head
            }
        }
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
}
