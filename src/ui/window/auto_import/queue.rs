// SPDX-License-Identifier: GPL-3.0-or-later

//! The cards whose new shots wait to be imported by themselves (D77): in
//! the order they were inserted, each once, one at a time. The first has
//! its turn when no import, deletion or rename is under way; after work that
//! ended with a problem while cards waited, once its summary is closed.
//! Only in memory.

use std::path::{Path, PathBuf};

/// What the window is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Doing {
    Nothing,
    /// The summary of an import is open.
    Summary,
    Importing,
    Deleting,
    /// Files are renamed, or a rename is taken back.
    Renaming,
}

/// What a card waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Wait {
    Import,
    Deletion,
    Rename,
    /// The summary that is open to be closed.
    Summary,
}

#[derive(Debug, Default)]
pub(super) struct Queue {
    cards: Vec<PathBuf>,
    /// Cards waited through the import whose summary is open, and it does
    /// not make way for them by itself.
    after_import: bool,
    /// Cards waited through the last deletion, and it ended with a problem.
    after_deletion: bool,
    /// The first card has its turn.
    turn: bool,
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
        if self.cards.first().is_some_and(|first| first == card) {
            self.turn = false;
        }
        self.cards.retain(|waiting| waiting != card);
    }

    /// No card waits any more.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn contains(&self, card: &Path) -> bool {
        self.cards.iter().any(|waiting| waiting == card)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    /// An import ended, and its summary is open: the cards that waited
    /// through it go on `at_once`, or once it is closed.
    pub(super) fn import_ended(&mut self, at_once: bool) {
        self.after_import = !at_once && !self.is_empty();
        self.after_deletion = false;
    }

    /// A deletion ended, `clean` when it deleted all it was to: after any
    /// other, the cards that waited through it go on once the summary that
    /// is open is closed.
    pub(super) fn deletion_ended(&mut self, clean: bool) {
        self.after_deletion = !clean && !self.is_empty();
    }

    /// What the cards wait for while the window is at `doing`; nothing when
    /// the first of them can have its turn.
    pub(super) fn waits_for(&self, doing: Doing) -> Option<Wait> {
        match doing {
            Doing::Importing => Some(Wait::Import),
            Doing::Deleting => Some(Wait::Deletion),
            Doing::Renaming => Some(Wait::Rename),
            Doing::Summary if self.after_import || self.after_deletion => Some(Wait::Summary),
            Doing::Summary | Doing::Nothing => None,
        }
    }

    /// What the card at `card` waits for; nothing when it does not wait, or
    /// has its turn. One behind the first waits for the import of that one.
    pub(super) fn wait_of(&self, card: &Path, doing: Doing) -> Option<Wait> {
        let place = self.cards.iter().position(|waiting| waiting == card)?;
        self.waits_for(doing)
            .or((place > 0).then_some(Wait::Import))
    }

    /// The first card, when it can have its turn while the window is at
    /// `doing`, and whether its turn starts with this.
    pub(super) fn turn(&mut self, doing: Doing) -> Option<(PathBuf, bool)> {
        if self.waits_for(doing).is_some() {
            self.turn = false;
            return None;
        }
        let first = self.cards.first()?.clone();
        let starts = !std::mem::replace(&mut self.turn, true);
        Some((first, starts))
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
        (queue.cards.iter())
            .map(|card| card.to_str().unwrap())
            .collect()
    }

    /// The card whose turn it is while the window is at `doing`.
    fn next(queue: &mut Queue, doing: Doing) -> Option<String> {
        let (card, _) = queue.turn(doing)?;
        Some(card.to_str().unwrap().to_owned())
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

    #[test]
    fn a_card_waits_while_an_import_a_deletion_or_a_rename_is_under_way() {
        let mut queue = queue(&["/media/a"]);
        assert_eq!(queue.waits_for(Doing::Importing), Some(Wait::Import));
        assert_eq!(queue.waits_for(Doing::Deleting), Some(Wait::Deletion));
        assert_eq!(next(&mut queue, Doing::Importing), None);
        assert_eq!(next(&mut queue, Doing::Deleting), None);
        assert_eq!(queue.waits_for(Doing::Renaming), Some(Wait::Rename));
        assert_eq!(next(&mut queue, Doing::Renaming), None);
        assert_eq!(waiting(&queue), ["/media/a"]);
        assert_eq!(queue.waits_for(Doing::Nothing), None);
        assert_eq!(
            next(&mut queue, Doing::Nothing).as_deref(),
            Some("/media/a")
        );
    }

    #[test]
    fn after_an_import_without_problems_the_first_card_has_its_turn_at_once() {
        let mut queue = queue(&["/media/a", "/media/b"]);
        queue.import_ended(true);
        assert_eq!(queue.waits_for(Doing::Summary), None);
        assert_eq!(
            next(&mut queue, Doing::Summary).as_deref(),
            Some("/media/a")
        );
    }

    #[test]
    fn after_an_import_with_a_problem_the_cards_wait_until_its_summary_is_closed() {
        let mut queue = queue(&["/media/a"]);
        queue.import_ended(false);
        assert_eq!(queue.waits_for(Doing::Summary), Some(Wait::Summary));
        assert_eq!(next(&mut queue, Doing::Summary), None);
        // One inserted now waits with it, behind it.
        queue.insert(PathBuf::from("/media/b"));
        assert_eq!(next(&mut queue, Doing::Summary), None);
        // Closed.
        assert_eq!(queue.waits_for(Doing::Nothing), None);
        assert_eq!(
            next(&mut queue, Doing::Nothing).as_deref(),
            Some("/media/a")
        );
    }

    #[test]
    fn a_card_inserted_at_a_summary_that_no_card_waited_for_does_not_wait() {
        let mut queue = Queue::default();
        queue.import_ended(false);
        queue.insert(PathBuf::from("/media/a"));
        assert_eq!(queue.waits_for(Doing::Summary), None);
        assert_eq!(
            next(&mut queue, Doing::Summary).as_deref(),
            Some("/media/a")
        );
    }

    #[test]
    fn after_a_deletion_the_cards_go_on_at_once_only_when_all_was_deleted() {
        let mut queue = queue(&["/media/a"]);
        queue.import_ended(true);
        queue.deletion_ended(true);
        assert_eq!(queue.waits_for(Doing::Summary), None);
        // Cancelled, or stopped by an error.
        queue.deletion_ended(false);
        assert_eq!(queue.waits_for(Doing::Summary), Some(Wait::Summary));
        // With no summary there is none to close.
        assert_eq!(queue.waits_for(Doing::Nothing), None);
        // The rest deleted after all.
        queue.deletion_ended(true);
        assert_eq!(queue.waits_for(Doing::Summary), None);
    }

    #[test]
    fn a_deletion_that_went_well_does_not_close_the_summary_of_an_import_with_a_problem() {
        let mut queue = queue(&["/media/a"]);
        queue.import_ended(false);
        queue.deletion_ended(true);
        assert_eq!(queue.waits_for(Doing::Summary), Some(Wait::Summary));
        // The next import has a summary of its own.
        queue.deletion_ended(false);
        queue.import_ended(true);
        assert_eq!(queue.waits_for(Doing::Summary), None);
    }

    #[test]
    fn each_card_says_what_it_waits_for() {
        let mut queue = queue(&["/media/a", "/media/b"]);
        let (a, b) = (Path::new("/media/a"), Path::new("/media/b"));
        for (doing, wait) in [
            (Doing::Importing, Wait::Import),
            (Doing::Deleting, Wait::Deletion),
            (Doing::Renaming, Wait::Rename),
        ] {
            assert_eq!(queue.wait_of(a, doing), Some(wait));
            assert_eq!(queue.wait_of(b, doing), Some(wait));
        }
        // The turn of the first: the second waits for its import.
        assert_eq!(queue.wait_of(a, Doing::Nothing), None);
        assert_eq!(queue.wait_of(b, Doing::Nothing), Some(Wait::Import));
        queue.import_ended(false);
        assert_eq!(queue.wait_of(a, Doing::Summary), Some(Wait::Summary));
        assert_eq!(queue.wait_of(b, Doing::Summary), Some(Wait::Summary));
        // One that does not wait says nothing.
        assert_eq!(queue.wait_of(Path::new("/media/c"), Doing::Importing), None);
    }

    #[test]
    fn a_turn_starts_once_and_again_after_the_card_had_to_wait() {
        let mut queue = queue(&["/media/a", "/media/b"]);
        let a = PathBuf::from("/media/a");
        let b = PathBuf::from("/media/b");
        assert_eq!(queue.turn(Doing::Nothing), Some((a.clone(), true)));
        assert_eq!(queue.turn(Doing::Nothing), Some((a.clone(), false)));
        // Another import started before the card was read.
        assert_eq!(queue.turn(Doing::Importing), None);
        assert_eq!(queue.turn(Doing::Nothing), Some((a.clone(), true)));
        // The card behind the first is removed: the turn is as it was.
        queue.remove(&b);
        assert_eq!(queue.turn(Doing::Nothing), Some((a.clone(), false)));
        queue.insert(b.clone());
        // Its import started: the turn of the next starts.
        queue.remove(&a);
        assert_eq!(queue.turn(Doing::Nothing), Some((b, true)));
    }

    #[test]
    fn with_no_card_nothing_has_a_turn_and_none_waits_after_a_clear() {
        let mut queue = Queue::default();
        assert_eq!(queue.turn(Doing::Nothing), None);
        assert!(queue.is_empty());
        queue.insert(PathBuf::from("/media/a"));
        queue.import_ended(false);
        assert!(!queue.is_empty());
        queue.clear();
        assert!(queue.is_empty());
        assert_eq!(queue.turn(Doing::Summary), None);
        // One inserted after it does not wait for that summary.
        queue.insert(PathBuf::from("/media/a"));
        assert_eq!(queue.waits_for(Doing::Summary), None);
    }
}
