use super::Loaded;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_ENTRIES: usize = 32;
const MAX_RETAINED: usize = 32 * 1024 * 1024;
const REMOTE_TTL: Duration = Duration::from_secs(60);
static CACHE: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());

#[derive(PartialEq, Eq)]
pub(super) struct RemoteKey {
    pub url: String,
    pub route: String,
    pub generation: u64,
}

struct Entry {
    remote: Option<RemoteKey>,
    loaded: Loaded,
    inserted: Instant,
}

impl Entry {
    fn matches(&self, remote: Option<&RemoteKey>, bytes: &[u8]) -> bool {
        self.remote.as_ref() == remote
            && (remote.is_some() || self.loaded.bytes.as_slice() == bytes)
    }

    fn charge(&self) -> usize {
        let key = self
            .remote
            .as_ref()
            .map_or(0, |key| key.url.capacity() + key.route.capacity());
        key + self.loaded.bytes.capacity() + self.loaded.image.bytes.capacity()
    }
}

/// Local/data hits reuse decoding, not a stale file stamp or a second copy of a data URI.
pub(super) fn find(remote: Option<&RemoteKey>, bytes: &[u8]) -> Option<Loaded> {
    let mut entries = CACHE.lock().ok()?;
    entries.retain(|entry| entry.remote.is_none() || entry.inserted.elapsed() < REMOTE_TTL);
    let index = entries
        .iter()
        .position(|entry| entry.matches(remote, bytes))?;
    let hit = entries.remove(index)?;
    let loaded = hit.loaded.clone();
    entries.push_front(hit);
    Some(loaded)
}

pub(super) fn insert(remote: Option<RemoteKey>, loaded: &Loaded) {
    let Ok(mut entries) = CACHE.lock() else {
        return;
    };
    entries.retain(|entry| !entry.matches(remote.as_ref(), &loaded.bytes));
    entries.push_front(Entry {
        remote,
        loaded: loaded.clone(),
        inserted: Instant::now(),
    });
    trim(&mut entries, MAX_RETAINED);
}

fn trim(entries: &mut VecDeque<Entry>, budget: usize) {
    let mut retained = entries.iter().map(Entry::charge).sum::<usize>();
    while entries.len() > MAX_ENTRIES || retained > budget {
        let Some(oldest) = entries.pop_back() else {
            break;
        };
        retained -= oldest.charge();
    }
}

#[test]
fn eviction_charges_both_buffers_and_keeps_the_most_recent_entries() {
    use std::sync::Arc;

    let mut entries = VecDeque::new();
    for index in 0..=MAX_ENTRIES {
        let bytes = vec![index as u8; 100];
        let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, bytes.clone());
        entries.push_front(Entry {
            remote: None,
            loaded: Loaded {
                bytes: Arc::new(bytes),
                mime: "image/png",
                width: 1,
                height: 1,
                decoded_bytes: 4,
                image: Arc::new(image),
            },
            inserted: Instant::now(),
        });
    }
    trim(&mut entries, MAX_RETAINED);
    assert_eq!(entries.len(), MAX_ENTRIES);
    trim(&mut entries, 399);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].loaded.bytes[0], MAX_ENTRIES as u8);
}
