// SPDX-License-Identifier: GPL-3.0-or-later

//! The cards whose new shots wait to be imported by themselves: in the
//! order they were inserted, each once. Only in memory.

use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub(super) struct Queue {
    cards: Vec<PathBuf>,
}

impl Queue {
    /// The card at `card` waits, after those that wait already.
    pub(super) fn insert(&mut self, card: PathBuf) {
        if !self.contains(&card) {
            self.cards.push(card);
        }
    }

    /// The card at `card` waits no more.
    pub(super) fn remove(&mut self, card: &Path) {
        self.cards.retain(|waiting| waiting != card);
    }

    pub(super) fn contains(&self, card: &Path) -> bool {
        self.cards.iter().any(|waiting| waiting == card)
    }

    /// The cards that wait, the one inserted first at the start.
    pub(super) fn cards(&self) -> &[PathBuf] {
        &self.cards
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(cards: &[&str]) -> Queue {
        let mut queue = Queue::default();
        for card in cards {
            queue.insert(PathBuf::from(card));
        }
        queue
    }

    fn waiting(queue: &Queue) -> Vec<&str> {
        (queue.cards().iter())
            .map(|card| card.to_str().unwrap())
            .collect()
    }

    #[test]
    fn cards_wait_in_the_order_they_were_inserted() {
        let queue = queue(&["/media/b", "/media/a", "/media/c"]);
        assert_eq!(waiting(&queue), ["/media/b", "/media/a", "/media/c"]);
        assert!(queue.contains(Path::new("/media/a")));
        assert!(!queue.contains(Path::new("/media/d")));
    }

    #[test]
    fn a_card_removed_waits_no_more_and_the_others_keep_their_order() {
        let mut queue = queue(&["/media/a", "/media/b", "/media/c"]);
        queue.remove(Path::new("/media/b"));
        assert_eq!(waiting(&queue), ["/media/a", "/media/c"]);
        assert!(!queue.contains(Path::new("/media/b")));
        // One that does not wait.
        queue.remove(Path::new("/media/d"));
        assert_eq!(waiting(&queue), ["/media/a", "/media/c"]);
    }

    #[test]
    fn a_card_removed_and_inserted_again_waits_once_at_the_end() {
        let mut queue = queue(&["/media/a", "/media/b"]);
        queue.remove(Path::new("/media/a"));
        queue.insert(PathBuf::from("/media/a"));
        assert_eq!(waiting(&queue), ["/media/b", "/media/a"]);
        // Told of again while it waits.
        queue.insert(PathBuf::from("/media/a"));
        queue.insert(PathBuf::from("/media/b"));
        assert_eq!(waiting(&queue), ["/media/b", "/media/a"]);
    }
}
