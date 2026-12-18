//! Bounded caches. Going back and forth between conversations must not grow what is held.

use std::collections::{HashMap, VecDeque};

use crate::transcript::Entry;

/// A conversation as it was last shown: its rows, where older reads continue, and measured heights.
#[derive(Debug, Default)]
pub struct Thread {
    pub session_id: String,
    pub title: String,
    /// Oldest first.
    pub entries: Vec<Entry>,
    pub cursor: Option<String>,
    pub heights: HashMap<i64, f32>,
    /// A page has been applied. A thread that is still a placeholder for its first read is not
    /// an empty conversation, and is never kept.
    pub loaded: bool,
    /// The server dropped the older-page cursor: earlier messages are reached again by reading
    /// from the newest page, until that read succeeds.
    pub cursor_lost: bool,
}

impl Thread {
    /// Earlier messages can still be read.
    pub fn has_older(&self) -> bool {
        self.cursor.is_some() || self.cursor_lost
    }
}

impl Thread {
    pub fn bytes(&self) -> usize {
        self.entries.iter().map(Entry::bytes).sum::<usize>() + self.heights.len() * 16 + 128
    }
}

/// Recently left conversations, least recently used dropped first.
pub struct HistoryCache {
    threads: HashMap<String, Thread>,
    order: VecDeque<String>,
    bytes: usize,
    budget: usize,
    max_threads: usize,
}

impl HistoryCache {
    pub fn new(budget: usize, max_threads: usize) -> Self {
        Self {
            threads: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            budget,
            max_threads,
        }
    }

    pub fn take(&mut self, session_id: &str) -> Option<Thread> {
        let thread = self.threads.remove(session_id)?;
        self.order.retain(|id| id != session_id);
        self.bytes -= thread.bytes();
        Some(thread)
    }

    /// Keeps `thread` unless it was never loaded or alone is over the budget.
    pub fn put(&mut self, thread: Thread) {
        if let Some(old) = self.take(&thread.session_id) {
            drop(old);
        }
        let size = thread.bytes();
        if !thread.loaded || size > self.budget || self.max_threads == 0 {
            return;
        }
        self.bytes += size;
        self.order.push_back(thread.session_id.clone());
        self.threads.insert(thread.session_id.clone(), thread);
        while self.bytes > self.budget || self.threads.len() > self.max_threads {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(gone) = self.threads.remove(&oldest) {
                self.bytes -= gone.bytes();
            }
        }
    }

    pub fn clear(&mut self) {
        self.threads.clear();
        self.order.clear();
        self.bytes = 0;
    }

    pub fn len(&self) -> usize {
        self.threads.len()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

type Key = (String, i64);

/// Parsed Markdown of replies (`T`, in the front end's own form), capped by the size of their
/// source text.
pub struct MarkdownCache<T> {
    items: HashMap<Key, (T, usize, u64)>,
    bytes: usize,
    budget: usize,
    max_items: usize,
    clock: u64,
}

impl<T> MarkdownCache<T> {
    pub fn new(budget: usize, max_items: usize) -> Self {
        Self {
            items: HashMap::new(),
            bytes: 0,
            budget,
            max_items,
            clock: 0,
        }
    }

    pub fn get(&self, session: &str, key: i64) -> Option<&T> {
        // A borrowed lookup without building an owned key would need a custom map; the String is short.
        self.items
            .get(&(session.to_string(), key))
            .map(|(items, _, _)| items)
    }

    /// Marks an entry as used; `false` if it is not parsed.
    pub fn touch(&mut self, session: &str, key: i64) -> bool {
        self.clock += 1;
        match self.items.get_mut(&(session.to_string(), key)) {
            Some(slot) => {
                slot.2 = self.clock;
                true
            }
            None => false,
        }
    }

    pub fn insert(&mut self, session: &str, key: i64, items: T, source_bytes: usize) {
        self.clock += 1;
        if let Some(old) = self.items.insert(
            (session.to_string(), key),
            (items, source_bytes, self.clock),
        ) {
            self.bytes -= old.1;
        }
        self.bytes += source_bytes;
        self.evict();
    }

    fn evict(&mut self) {
        while self.bytes > self.budget || self.items.len() > self.max_items {
            let Some(oldest) = self
                .items
                .iter()
                .min_by_key(|(_, slot)| slot.2)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(gone) = self.items.remove(&oldest) {
                self.bytes -= gone.1;
            }
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.bytes = 0;
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::Role;

    fn thread(id: &str, text_bytes: usize) -> Thread {
        Thread {
            session_id: id.into(),
            entries: vec![Entry {
                key: 1,
                role: Role::User,
                text: "x".repeat(text_bytes),
                work: None,
                at: 0.0,
            }],
            loaded: true,
            ..Thread::default()
        }
    }

    #[test]
    fn a_placeholder_that_never_loaded_is_not_kept() {
        let mut cache = HistoryCache::new(10_000, 4);
        cache.put(Thread {
            session_id: "p".into(),
            ..Thread::default()
        });
        assert_eq!(cache.len(), 0);
        assert!(cache.take("p").is_none());
    }

    #[test]
    fn going_back_and_forth_does_not_grow_the_history_cache() {
        let mut cache = HistoryCache::new(10_000, 4);
        for round in 0..50 {
            let id = format!("s{}", round % 7);
            let t = cache.take(&id).unwrap_or_else(|| thread(&id, 1500));
            cache.put(t);
            assert!(cache.bytes() <= 10_000);
            assert!(cache.len() <= 4);
        }
    }

    #[test]
    fn the_least_recently_used_thread_goes_first() {
        let mut cache = HistoryCache::new(1_000_000, 2);
        cache.put(thread("a", 10));
        cache.put(thread("b", 10));
        let a = cache.take("a").unwrap();
        cache.put(a);
        cache.put(thread("c", 10));
        assert!(cache.take("b").is_none());
        assert!(cache.take("a").is_some());
        assert!(cache.take("c").is_some());
        assert_eq!(cache.bytes(), 0);
    }

    #[test]
    fn a_thread_over_the_budget_is_not_kept() {
        let mut cache = HistoryCache::new(1000, 4);
        cache.put(thread("big", 5000));
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.bytes(), 0);
    }

    #[test]
    fn markdown_cache_stays_within_its_budget_and_keeps_recent_items() {
        let mut cache = MarkdownCache::new(1000, 100);
        for key in 0..40 {
            let source = "word ".repeat(20);
            cache.insert("s", key, source.clone(), source.len());
            assert!(cache.bytes() <= 1000);
        }
        assert!(cache.get("s", 39).is_some());
        assert!(cache.get("s", 0).is_none());
        assert!(cache.touch("s", 39));
        assert!(!cache.touch("s", 0));
    }
}
