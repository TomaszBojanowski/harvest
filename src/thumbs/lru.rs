// SPDX-License-Identifier: GPL-3.0-or-later
// From Kadr: src/thumbs/lru.rs (e79beaa), adapted: without best_by and retain, which only other thumbnail sizes need.

//! A least-recently-used cache limited by the total size of its values.

use std::collections::HashMap;
use std::hash::Hash;

pub(crate) struct ByteLru<K, V> {
    budget: usize,
    used: usize,
    tick: u64,
    entries: HashMap<K, Entry<V>>,
}

struct Entry<V> {
    value: V,
    bytes: usize,
    last_used: u64,
}

impl<K: Eq + Hash + Clone, V: Clone> ByteLru<K, V> {
    pub(crate) fn new(budget: usize) -> Self {
        Self {
            budget,
            used: 0,
            tick: 0,
            entries: HashMap::new(),
        }
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<V> {
        self.tick += 1;
        let tick = self.tick;
        self.entries.get_mut(key).map(|e| {
            e.last_used = tick;
            e.value.clone()
        })
    }

    /// Inserts and then drops the least recently used entries until the total
    /// size fits the budget. Eviction is a linear scan: the cache holds a few
    /// hundred entries.
    pub(crate) fn insert(&mut self, key: K, value: V, bytes: usize) {
        self.tick += 1;
        let entry = Entry {
            value,
            bytes,
            last_used: self.tick,
        };
        if let Some(old) = self.entries.insert(key, entry) {
            self.used -= old.bytes;
        }
        self.used += bytes;
        while self.used > self.budget {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(e) = self.entries.remove(&oldest) {
                self.used -= e.bytes;
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.used = 0;
    }

    #[cfg(test)]
    fn used(&self) -> usize {
        self.used
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_least_recently_used_by_size() {
        let mut c = ByteLru::new(100);
        c.insert("a", 1, 40);
        c.insert("b", 2, 40);
        assert_eq!(c.get(&"a"), Some(1)); // "b" is now the oldest
        c.insert("c", 3, 40);
        assert_eq!(c.get(&"b"), None);
        assert_eq!(c.get(&"a"), Some(1));
        assert_eq!(c.get(&"c"), Some(3));
        assert_eq!(c.used(), 80);
    }

    #[test]
    fn replacing_a_key_updates_the_size() {
        let mut c = ByteLru::new(100);
        c.insert("a", 1, 60);
        c.insert("a", 2, 30);
        assert_eq!(c.used(), 30);
        assert_eq!(c.len(), 1);
        assert_eq!(c.get(&"a"), Some(2));
    }

    #[test]
    fn value_larger_than_budget_is_not_kept() {
        let mut c = ByteLru::new(10);
        c.insert("a", 1, 5);
        c.insert("big", 2, 50);
        assert_eq!(c.len(), 0);
        assert_eq!(c.used(), 0);
    }
}
