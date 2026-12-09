//! Byte-budgeted LRU for decoded frames.
//!
//! M0 measured a fit frame at 9–11 MB, so the budget is counted in bytes, not in
//! entries: one 24 MP page must not quietly evict thirty small ones.

use std::collections::HashMap;
use std::sync::Arc;

use crate::Frame;

/// Identifies a decoded frame: which page, at which size bucket, at which rotation.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct Key {
    pub id: u32,
    pub bucket: u16,
    pub rot: u8,
}

/// Viewport sizes are snapped to 1.25× steps so that dragging a window edge does not
/// trigger a re-resize on every frame.
pub fn bucket_axis(v: u32) -> u8 {
    ((v.max(1) as f32).log(1.25).round() as i32).clamp(0, u8::MAX as i32) as u8
}

/// Both axes are packed, because "fit width" and "1:1" can ask for boxes that share a
/// longest side while being completely different frames.
pub fn bucket_for(w: u32, h: u32) -> u16 {
    ((bucket_axis(w) as u16) << 8) | bucket_axis(h) as u16
}

pub fn bucket_size(bucket: u16) -> (u32, u32) {
    let axis = |b: u8| 1.25f32.powi(b as i32).round() as u32;
    (axis((bucket >> 8) as u8), axis((bucket & 0xff) as u8))
}

pub struct FrameCache {
    map: HashMap<Key, Arc<Frame>>,
    /// Most recently used last.
    order: Vec<Key>,
    bytes: usize,
    budget: usize,
}

impl FrameCache {
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: Vec::new(),
            bytes: 0,
            budget: budget_bytes.max(1),
        }
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    pub fn budget(&self) -> usize {
        self.budget
    }
    pub fn contains(&self, key: &Key) -> bool {
        self.map.contains_key(key)
    }

    pub fn get(&mut self, key: &Key) -> Option<Arc<Frame>> {
        let hit = self.map.get(key)?.clone();
        self.touch(key);
        Some(hit)
    }

    /// A read without promoting the entry: for drawing what is already on screen
    /// without disturbing what the prefetcher is allowed to evict.
    pub fn peek(&self, key: &Key) -> Option<Arc<Frame>> {
        self.map.get(key).cloned()
    }

    fn touch(&mut self, key: &Key) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            let k = self.order.remove(pos);
            self.order.push(k);
        }
    }

    pub fn insert(&mut self, key: Key, frame: Arc<Frame>) {
        if let Some(old) = self.map.remove(&key) {
            self.bytes -= old.bytes();
            self.order.retain(|k| *k != key);
        }
        self.bytes += frame.bytes();
        self.map.insert(key, frame);
        self.order.push(key);
        self.evict();
    }

    /// Entries that must survive eviction no matter how old: the page on screen.
    pub fn insert_pinned(&mut self, key: Key, frame: Arc<Frame>, pin: &[Key]) {
        self.insert(key, frame);
        for k in pin {
            self.touch(k);
        }
    }

    fn evict(&mut self) {
        while self.bytes > self.budget && self.order.len() > 1 {
            let oldest = self.order.remove(0);
            if let Some(f) = self.map.remove(&oldest) {
                self.bytes -= f.bytes();
            }
        }
    }

    /// Any frame we hold for this page, whatever size or rotation: lets the viewer
    /// show a stale frame while the right one decodes, instead of going black.
    pub fn any_for_id(&self, id: u32) -> Option<(Key, Arc<Frame>)> {
        self.map
            .iter()
            .filter(|(k, _)| k.id == id)
            // Prefer the largest: it is the least bad thing to stretch.
            .max_by_key(|(_, f)| f.bytes())
            .map(|(k, f)| (*k, f.clone()))
    }

    /// Drops everything that is not for one of these page ids — used when the folder
    /// changes, so a 500 MB cache of the previous chapter is not carried along.
    pub fn retain_ids(&mut self, ids: &[u32]) {
        let doomed: Vec<Key> = self
            .map
            .keys()
            .filter(|k| !ids.contains(&k.id))
            .copied()
            .collect();
        for k in doomed {
            if let Some(f) = self.map.remove(&k) {
                self.bytes -= f.bytes();
            }
            self.order.retain(|o| *o != k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(mb: usize) -> Arc<Frame> {
        let px = mb * 1024 * 1024 / 4;
        Arc::new(Frame {
            w: px as u32,
            h: 1,
            rgba: vec![0u8; px * 4],
        })
    }
    fn key(id: u32) -> Key {
        Key {
            id,
            bucket: 40,
            rot: 0,
        }
    }

    #[test]
    fn evicts_by_bytes_not_by_count() {
        let mut c = FrameCache::new(30 * 1024 * 1024);
        for i in 0..3 {
            c.insert(key(i), frame(10));
        }
        assert_eq!(c.len(), 3);
        c.insert(key(3), frame(10));
        assert_eq!(c.len(), 3, "the oldest made room");
        assert!(!c.contains(&key(0)));
        assert!(c.contains(&key(3)));
        assert!(c.bytes() <= c.budget());
    }

    #[test]
    fn reading_a_page_protects_it_from_the_next_eviction() {
        let mut c = FrameCache::new(30 * 1024 * 1024);
        for i in 0..3 {
            c.insert(key(i), frame(10));
        }
        c.get(&key(0)).unwrap(); // now the most recent
        c.insert(key(3), frame(10));
        assert!(c.contains(&key(0)), "touched entry survived");
        assert!(!c.contains(&key(1)), "the actual oldest went instead");
    }

    #[test]
    fn one_oversized_page_still_fits_rather_than_looping_forever() {
        let mut c = FrameCache::new(4 * 1024 * 1024);
        c.insert(key(0), frame(96));
        assert_eq!(c.len(), 1, "never evicts the only entry");
        assert!(c.bytes() > c.budget());
        c.insert(key(1), frame(1));
        assert_eq!(c.len(), 1);
        assert!(c.contains(&key(1)));
    }

    #[test]
    fn a_stale_frame_is_available_while_the_right_one_decodes() {
        let mut c = FrameCache::new(100 * 1024 * 1024);
        c.insert(
            Key {
                id: 7,
                bucket: 10,
                rot: 0,
            },
            frame(2),
        );
        c.insert(
            Key {
                id: 7,
                bucket: 40,
                rot: 0,
            },
            frame(9),
        );
        c.insert(
            Key {
                id: 8,
                bucket: 40,
                rot: 0,
            },
            frame(9),
        );
        let (k, _) = c.any_for_id(7).unwrap();
        assert_eq!(k.bucket, 40, "the largest frame we hold for that page");
        assert!(c.any_for_id(99).is_none());
    }

    #[test]
    fn changing_folder_drops_the_old_chapter() {
        let mut c = FrameCache::new(100 * 1024 * 1024);
        for i in 0..4 {
            c.insert(key(i), frame(10));
        }
        c.retain_ids(&[2, 3]);
        assert_eq!(c.len(), 2);
        assert_eq!(c.bytes(), 20 * 1024 * 1024);
    }

    #[test]
    fn size_buckets_absorb_a_window_drag() {
        // A few pixels of resize must land in the same bucket...
        assert_eq!(bucket_for(1520, 2000), bucket_for(1524, 2004));
        // ...but a real size change must not.
        assert_ne!(bucket_for(800, 1000), bucket_for(1520, 2000));
        // "fit width" and "1:1" can share a longest side and must still differ.
        assert_ne!(bucket_for(1520, 8192), bucket_for(8192, 8192));
        let (w, h) = bucket_size(bucket_for(1520, 2000));
        assert!((w as f32 / 1520.0 - 1.0).abs() < 0.25);
        assert!((h as f32 / 2000.0 - 1.0).abs() < 0.25);
    }
}
