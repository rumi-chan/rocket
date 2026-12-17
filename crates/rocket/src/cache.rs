//! Decoded bitmaps in RAM, bounded by bytes; least recently used goes first, pinned never.

use std::collections::{HashMap, HashSet};

use cpui::Bitmap;

use crate::images::{Decoded, Key};
use std::time::{Duration, Instant};

pub struct BitmapCache {
    budget: usize,
    used: usize,
    tick: u64,
    map: HashMap<Key, Entry>,
    repaint: Option<Duration>,
}

struct Entry {
    bitmap: Decoded,
    started: Instant,
    last_used: u64,
    profile_at: u64,
}

fn bytes(b: &Decoded) -> usize {
    let (w, h) = b.size();
    w as usize * h as usize * 4 * b.frame_count()
}

impl BitmapCache {
    pub fn new(budget: usize) -> Self {
        Self {
            budget,
            used: 0,
            tick: 0,
            map: HashMap::new(),
            repaint: None,
        }
    }

    /// The bitmap, marked as just used.
    pub fn get(&mut self, key: &Key) -> Option<Bitmap> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.map.get_mut(key)?;
        entry.last_used = tick;
        let (frame, wait) = entry
            .bitmap
            .frame(entry.started.elapsed().as_millis() as u64);
        if let Some(ms) = wait {
            let wait = Duration::from_millis(ms);
            self.repaint = Some(self.repaint.map_or(wait, |t| t.min(wait)));
        }
        Some(frame)
    }

    pub fn take_repaint(&mut self) -> Option<Duration> {
        self.repaint.take()
    }

    /// A stale bitmap is still drawable while its replacement loads.
    pub fn fresh(&self, key: &Key, profile_at: u64) -> bool {
        self.map
            .get(key)
            .is_some_and(|entry| entry.profile_at >= profile_at)
    }

    pub fn insert(&mut self, key: Key, bitmap: impl Into<Decoded>, profile_at: u64) {
        let bitmap = bitmap.into();
        self.tick += 1;
        self.used += bytes(&bitmap);
        let entry = Entry {
            bitmap,
            started: Instant::now(),
            last_used: self.tick,
            profile_at,
        };
        if let Some(old) = self.map.insert(key, entry) {
            self.used -= bytes(&old.bitmap);
        }
    }

    /// Drops least recently used entries not in `pinned` until within budget.
    pub fn trim(&mut self, pinned: &HashSet<Key>) {
        while self.used > self.budget {
            // ponytail: O(n) scan per eviction; n is a few hundred at most.
            let Some(oldest) = self
                .map
                .iter()
                .filter(|(k, _)| !pinned.contains(*k))
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone())
            else {
                return;
            };
            if let Some(entry) = self.map.remove(&oldest) {
                self.used -= bytes(&entry.bitmap);
            }
        }
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.used = 0;
    }

    #[cfg(test)]
    pub fn used(&self) -> usize {
        self.used
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bmp(side: u32) -> Bitmap {
        Bitmap::from_rgba(side, side, vec![0u8; (side * side * 4) as usize]).unwrap()
    }

    fn k(u: &str) -> Key {
        (u.to_owned(), 10)
    }

    #[test]
    fn evicts_least_recently_used_over_budget() {
        let mut c = BitmapCache::new(3 * 400); // three 10x10 bitmaps
        for u in ["a", "b", "c"] {
            c.insert(k(u), bmp(10), 0);
        }
        c.get(&k("a")); // a is now the most recent
        c.insert(k("d"), bmp(10), 0);
        c.trim(&HashSet::new());
        assert!(c.fresh(&k("a"), 0) && c.fresh(&k("c"), 0) && c.fresh(&k("d"), 0));
        assert!(!c.fresh(&k("b"), 0));
        assert_eq!(c.used(), 3 * 400);
    }

    #[test]
    fn pinned_entries_survive_even_over_budget() {
        let mut c = BitmapCache::new(400);
        c.insert(k("a"), bmp(10), 0);
        c.insert(k("b"), bmp(10), 0);
        let pinned: HashSet<Key> = [k("a"), k("b")].into();
        c.trim(&pinned);
        assert!(c.fresh(&k("a"), 0) && c.fresh(&k("b"), 0));
    }

    #[test]
    fn reinsert_does_not_double_count() {
        let mut c = BitmapCache::new(10_000);
        c.insert(k("a"), bmp(10), 10);
        assert!(c.fresh(&k("a"), 10));
        assert!(!c.fresh(&k("a"), 11));
        assert!(c.get(&k("a")).is_some());
        c.insert(k("a"), bmp(10), 11);
        assert!(c.fresh(&k("a"), 11));
        assert_eq!(c.used(), 400);
        c.clear();
        assert_eq!(c.used(), 0);
    }
}
