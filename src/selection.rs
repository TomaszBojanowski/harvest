// SPDX-License-Identifier: GPL-3.0-or-later

//! Which shots of a source are selected for import (PLAN.md 4.2): all of
//! them at first (D22) but those imported already (D46). A click toggles a
//! shot (D23); a drag across shots gives every shot from the first to the
//! one under the pointer the state the first one got, in the order of the
//! shots, across rows and sessions, and the shots outside that range keep
//! the state they had before the drag (D30). The state lives here, not in
//! the tiles: the rows off screen have no widgets.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

/// The state of some shots together, as a check box shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mixed {
    All,
    Some,
    None,
}

#[derive(Clone, Debug)]
pub(crate) struct Selection {
    selected: Vec<bool>,
    drag: Option<Drag>,
    /// The shot toggled last, where a range with Shift starts.
    anchor: Option<usize>,
    /// Changed since the shots were shown, by a click, a key, a drag or a
    /// button: recognizing the shots again leaves it as it is (D46).
    changed: bool,
}

#[derive(Clone, Debug)]
struct Drag {
    /// The shot pressed first.
    start: usize,
    /// The state it got, which the range gets.
    state: bool,
    /// The shots as they were before the drag.
    before: Vec<bool>,
    /// Whether the selection was changed before the drag.
    changed_before: bool,
    /// The shot the range reaches.
    end: usize,
}

impl Selection {
    /// Shots selected as `selected` says.
    pub(crate) fn new(selected: Vec<bool>) -> Self {
        Self {
            selected,
            drag: None,
            anchor: None,
            changed: false,
        }
    }

    /// `n` shots, all selected.
    #[cfg(test)]
    pub(crate) fn all(n: usize) -> Self {
        Self::new(vec![true; n])
    }

    /// The shots of `shots`, each a path and whether it is selected at
    /// first, after a refresh: as they were in `old`, of `old_paths`; a new
    /// shot as it is at first.
    pub(crate) fn carried<'a>(
        shots: impl Iterator<Item = (&'a Path, bool)>,
        old_paths: impl Iterator<Item = &'a Path>,
        old: &Self,
    ) -> Self {
        let before: HashMap<&Path, bool> = old_paths.zip(old.selected.iter().copied()).collect();
        Self {
            changed: old.changed,
            ..Self::new(
                shots
                    .map(|(path, at_first)| before.get(path).copied().unwrap_or(at_first))
                    .collect(),
            )
        }
    }

    /// The shots of `shots`, each a path and whether it is selected at
    /// first, recognized again after the photos on disk were looked
    /// through (D46): as they are at first while nothing was changed in
    /// `old`, of `old_paths`; otherwise as they were.
    pub(crate) fn again<'a>(
        shots: impl Iterator<Item = (&'a Path, bool)>,
        old_paths: impl Iterator<Item = &'a Path>,
        old: &Self,
    ) -> Self {
        if old.changed {
            Self::carried(shots, old_paths, old)
        } else {
            Self::new(shots.map(|(_, at_first)| at_first).collect())
        }
    }

    /// The same of the shots `kept` alone, in their order: one left out is
    /// not selected any more (D85).
    pub(crate) fn of_kept(&self, kept: &[usize]) -> Self {
        Self {
            changed: self.changed,
            ..Self::new(kept.iter().map(|shot| self.is_selected(*shot)).collect())
        }
    }

    /// Changed since the shots were shown.
    #[cfg(test)]
    pub(crate) fn changed(&self) -> bool {
        self.changed
    }

    pub(crate) fn len(&self) -> usize {
        self.selected.len()
    }

    pub(crate) fn is_selected(&self, shot: usize) -> bool {
        self.selected.get(shot).copied().unwrap_or(false)
    }

    /// How many shots are selected.
    #[cfg(test)]
    pub(crate) fn count(&self) -> usize {
        self.selected.iter().filter(|s| **s).count()
    }

    /// Toggles `shot`, where a range with Shift starts then.
    pub(crate) fn toggle(&mut self, shot: usize) {
        if let Some(s) = self.selected.get_mut(shot) {
            *s = !*s;
            self.anchor = Some(shot);
            self.changed = true;
        }
    }

    /// Shift with a click or Space: the shots from the anchor to `shot`
    /// get the state of the anchor. Without an anchor, `shot` toggles.
    pub(crate) fn extend_to(&mut self, shot: usize) {
        if shot >= self.len() {
            return;
        }
        let Some(anchor) = self.anchor.filter(|a| *a < self.len()) else {
            self.toggle(shot);
            return;
        };
        let state = self.selected[anchor];
        self.selected[anchor.min(shot)..=anchor.max(shot)].fill(state);
        self.changed = true;
    }

    /// Gives `shot` the state `state`, without the user: it does not count
    /// as a change.
    pub(crate) fn set(&mut self, shot: usize, state: bool) {
        if let Some(s) = self.selected.get_mut(shot) {
            *s = state;
        }
    }

    /// Gives each shot its state of `states`.
    pub(crate) fn set_each(&mut self, states: impl Iterator<Item = bool>) {
        for (selected, state) in self.selected.iter_mut().zip(states) {
            *selected = state;
        }
        self.changed = true;
    }

    pub(crate) fn set_all(&mut self, state: bool) {
        self.selected.fill(state);
        self.changed = true;
    }

    /// The state of the shots of `range` together.
    pub(crate) fn state_of(&self, range: Range<usize>) -> Mixed {
        let shots = &self.selected[range.start.min(self.len())..range.end.min(self.len())];
        match (shots.iter().any(|s| *s), shots.iter().all(|s| *s)) {
            (true, true) => Mixed::All,
            (true, false) => Mixed::Some,
            (false, _) => Mixed::None,
        }
    }

    /// The check box of a session: when all its shots are selected, none
    /// are then; otherwise all are.
    pub(crate) fn toggle_range(&mut self, range: Range<usize>) {
        let state = self.state_of(range.clone()) != Mixed::All;
        let end = range.end.min(self.len());
        self.selected[range.start.min(end)..end].fill(state);
        self.changed = true;
    }

    /// A press on `shot`: it toggles, and a drag may follow.
    pub(crate) fn begin_drag(&mut self, shot: usize) {
        if shot >= self.len() {
            return;
        }
        let before = self.selected.clone();
        let state = !before[shot];
        self.selected[shot] = state;
        self.anchor = Some(shot);
        self.drag = Some(Drag {
            start: shot,
            state,
            before,
            changed_before: self.changed,
            end: shot,
        });
        self.changed = true;
    }

    /// The pointer is over `shot`: the range from the first shot to it
    /// gets the state of the first, the other shots their state from
    /// before the drag. False when nothing changed.
    pub(crate) fn drag_to(&mut self, shot: usize) -> bool {
        let Some(drag) = self.drag.as_mut() else {
            return false;
        };
        if shot >= self.selected.len() || shot == drag.end {
            return false;
        }
        drag.end = shot;
        let range = drag.start.min(shot)..=drag.start.max(shot);
        for (i, s) in self.selected.iter_mut().enumerate() {
            *s = if range.contains(&i) {
                drag.state
            } else {
                drag.before[i]
            };
        }
        true
    }

    /// The pointer is between the shots `before - 1` and `before`, over a
    /// gap, a header or an empty place: the range reaches the last shot
    /// before it on the way from the first shot. False when nothing
    /// changed.
    pub(crate) fn drag_between(&mut self, before: usize) -> bool {
        let Some(start) = self.drag.as_ref().map(|d| d.start) else {
            return false;
        };
        self.drag_to(if before > start { before - 1 } else { before })
    }

    pub(crate) fn end_drag(&mut self) {
        self.drag = None;
    }

    /// Esc during a drag: the shots go back to their state from before it,
    /// the first one too.
    pub(crate) fn cancel_drag(&mut self) {
        if let Some(drag) = self.drag.take() {
            self.selected = drag.before;
            self.changed = drag.changed_before;
        }
    }

    #[cfg(test)]
    pub(crate) fn dragging(&self) -> bool {
        self.drag.is_some()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// The shots as `x` (selected) and `.`.
    fn shown(s: &Selection) -> String {
        (0..s.len())
            .map(|i| if s.is_selected(i) { 'x' } else { '.' })
            .collect()
    }

    fn with(pattern: &str) -> Selection {
        let mut s = Selection::all(pattern.len());
        for (i, c) in pattern.chars().enumerate() {
            if c == '.' {
                s.toggle(i);
            }
        }
        s
    }

    #[test]
    fn all_shots_are_selected_at_first_and_a_click_toggles_one() {
        let mut s = Selection::all(4);
        assert_eq!(shown(&s), "xxxx");
        s.begin_drag(2);
        s.end_drag();
        assert_eq!(shown(&s), "xx.x");
        s.begin_drag(2);
        s.end_drag();
        assert_eq!(shown(&s), "xxxx");
    }

    #[test]
    fn a_drag_gives_the_range_the_state_of_its_first_shot() {
        // Forwards, from a selected shot: the range is cleared.
        let mut s = with("xxxxxxxx");
        s.begin_drag(2);
        s.drag_to(5);
        s.end_drag();
        assert_eq!(shown(&s), "xx....xx");
        // Backwards, from a cleared shot: the range is selected.
        let mut s = with("x.x.x.x.");
        s.begin_drag(5);
        s.drag_to(1);
        s.end_drag();
        assert_eq!(shown(&s), "xxxxxxx.");
    }

    #[test]
    fn a_drag_goes_across_sessions_in_the_order_of_the_shots() {
        // Two sessions, 0..3 and 3..6: the range does not stop between.
        let mut s = with("xxxxxx");
        s.begin_drag(1);
        s.drag_to(4);
        assert_eq!(shown(&s), "x....x");
        assert_eq!(s.state_of(0..3), Mixed::Some);
        assert_eq!(s.state_of(3..6), Mixed::Some);
    }

    #[test]
    fn going_back_narrows_the_range_and_the_rest_comes_back() {
        let mut s = with("x.x.x.x.");
        s.begin_drag(1);
        s.drag_to(6);
        assert_eq!(shown(&s), "xxxxxxx.");
        s.drag_to(3);
        assert_eq!(shown(&s), "xxxxx.x.");
        // Past the first shot the range turns round.
        s.drag_to(0);
        assert_eq!(shown(&s), "xxx.x.x.");
    }

    #[test]
    fn between_two_shots_the_range_reaches_the_last_on_the_way() {
        // Forwards: up to the shot before the place.
        let mut s = with("xxxxxxxx");
        s.begin_drag(2);
        s.drag_between(6);
        assert_eq!(shown(&s), "xx....xx");
        // Past the last shot: all of them.
        s.drag_between(8);
        assert_eq!(shown(&s), "xx......");
        // Backwards: down to the shot after the place.
        s.drag_between(1);
        assert_eq!(shown(&s), "x..xxxxx");
        // Before the first shot: all of them.
        s.drag_between(0);
        assert_eq!(shown(&s), "...xxxxx");
        // Right before or after the first shot: only it.
        s.drag_between(2);
        assert_eq!(shown(&s), "xx.xxxxx");
        s.drag_between(3);
        assert_eq!(shown(&s), "xx.xxxxx");
        // Without a drag nothing changes.
        s.end_drag();
        assert!(!s.drag_between(8));
        assert_eq!(shown(&s), "xx.xxxxx");
    }

    #[test]
    fn a_drag_gives_shots_imported_already_the_state_of_its_first_too() {
        // Shots imported already are cleared at first (D46): a range from
        // a cleared shot selects them, one from a selected shot leaves
        // them cleared (D30, D48).
        let mut s = with("x..x..xx");
        s.begin_drag(0);
        s.drag_to(7);
        assert_eq!(shown(&s), "........");
        let mut s = with("x..x..x.");
        s.begin_drag(7);
        s.drag_to(1);
        assert_eq!(shown(&s), "xxxxxxxx");
    }

    #[test]
    fn esc_cancels_the_whole_drag() {
        let mut s = with("x.x.x.");
        s.begin_drag(0);
        s.drag_to(4);
        assert!(s.dragging());
        s.cancel_drag();
        assert!(!s.dragging());
        assert_eq!(shown(&s), "x.x.x.");
        // Nothing to cancel after the drag.
        s.cancel_drag();
        assert_eq!(shown(&s), "x.x.x.");
    }

    #[test]
    fn the_check_box_of_a_session_selects_all_unless_all_are() {
        let mut s = with("xxx.x.");
        assert_eq!(s.state_of(0..3), Mixed::All);
        assert_eq!(s.state_of(3..6), Mixed::Some);
        s.toggle_range(0..3);
        assert_eq!(shown(&s), "....x.");
        s.toggle_range(3..6);
        assert_eq!(shown(&s), "...xxx");
        s.toggle_range(0..3);
        assert_eq!(s.state_of(0..6), Mixed::All);
        s.set_all(false);
        assert_eq!(s.state_of(0..6), Mixed::None);
        assert_eq!(s.count(), 0);
    }

    #[test]
    fn shift_gives_the_range_from_the_anchor_its_state() {
        let mut s = with("xxxxxx");
        // No anchor yet: the shot toggles and becomes it.
        s.extend_to(1);
        assert_eq!(shown(&s), "x.xxxx");
        s.extend_to(4);
        assert_eq!(shown(&s), "x....x");
        // Backwards from the anchor, after a toggle elsewhere.
        s.toggle(5);
        assert_eq!(shown(&s), "x.....");
        s.toggle(3);
        s.extend_to(0);
        assert_eq!(shown(&s), "xxxx..");
        // A press sets the anchor too.
        s.begin_drag(5);
        s.end_drag();
        s.extend_to(4);
        assert_eq!(shown(&s), "xxxxxx");
    }

    #[test]
    fn a_refresh_keeps_the_state_by_path_and_a_new_shot_is_as_at_first() {
        let old_paths: Vec<PathBuf> = ["a", "b", "c"].iter().map(PathBuf::from).collect();
        let old = with("x.x");
        let paths: Vec<PathBuf> = ["b", "c", "d", "e"].iter().map(PathBuf::from).collect();
        // "c" is imported meanwhile, "e" imported already.
        let at_first = [true, false, true, false];
        let s = Selection::carried(
            paths.iter().map(PathBuf::as_path).zip(at_first),
            old_paths.iter().map(PathBuf::as_path),
            &old,
        );
        assert_eq!(shown(&s), ".xx.");
    }

    /// Recognized again (D46), shots the user changed nothing in get their
    /// selection at first again: here “b” and “c” are imported already now.
    #[test]
    fn shots_recognized_again_are_as_at_first_while_nothing_was_changed() {
        let paths: Vec<PathBuf> = ["a", "b", "c", "d"].iter().map(PathBuf::from).collect();
        let at_first = [true, false, false, true];
        let again = |old: &Selection| {
            shown(&Selection::again(
                paths.iter().map(PathBuf::as_path).zip(at_first),
                paths.iter().map(PathBuf::as_path),
                old,
            ))
        };
        let untouched = Selection::new(vec![true; 4]);
        assert!(!untouched.changed());
        assert_eq!(again(&untouched), "x..x");
        // A drag cancelled with Esc changed nothing.
        let mut cancelled = Selection::new(vec![true; 4]);
        cancelled.begin_drag(0);
        cancelled.drag_to(2);
        cancelled.cancel_drag();
        assert_eq!(again(&cancelled), "x..x");
        // Nor did the program, clearing the shots of an import.
        let mut imported = Selection::new(vec![true; 4]);
        imported.set(3, false);
        assert_eq!(again(&imported), "x..x");
    }

    /// Once the user changed the selection, recognizing the shots again
    /// leaves it as it is (D46), and it stays changed.
    #[test]
    fn shots_recognized_again_keep_a_selection_the_user_changed() {
        let paths: Vec<PathBuf> = ["a", "b", "c", "d"].iter().map(PathBuf::from).collect();
        let at_first = [true, false, false, true];
        let changes: [fn(&mut Selection); 6] = [
            |s| s.toggle(3),
            |s| s.set_all(true),
            |s| s.toggle_range(0..2),
            |s| {
                s.begin_drag(3);
                s.end_drag();
            },
            |s| s.set_each([true, false, true, true].into_iter()),
            |s| s.extend_to(2),
        ];
        for change in changes {
            let mut old = Selection::new(vec![true; 4]);
            change(&mut old);
            let expected = shown(&old);
            let again = Selection::again(
                paths.iter().map(PathBuf::as_path).zip(at_first),
                paths.iter().map(PathBuf::as_path),
                &old,
            );
            assert_eq!(shown(&again), expected);
            assert!(again.changed());
        }
    }
}
