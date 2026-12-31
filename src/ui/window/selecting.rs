// SPDX-License-Identifier: GPL-3.0-or-later

//! Selecting the shots of the source shown with the mouse (PLAN.md 4.2,
//! D22, D23, D30). A press anywhere on a tile toggles its shot; dragging on
//! to other tiles gives the range the state the first shot got
//! (`selection.rs`). Near the top or bottom edge of the list, or past it,
//! the list scrolls by itself, faster closer to the edge, frame by frame,
//! and the range grows with it; the mouse wheel scrolls during a drag too.
//! Esc cancels a drag.
//!
//! The range reaches where the pointer is among the rows on screen, not
//! the tile it last passed: over a gap, a header or an empty place, the
//! last shot before it on the way from the first. A point past an edge is
//! as on the edge, so past the bottom edge of the list at its end, in its
//! margin, the range reaches the last shot, and past the top edge at its
//! start the first. When the list moves, the range follows once the list
//! view has laid out its rows where they are now.
//!
//! A double click shows the shot large (`large.rs`): its two clicks leave
//! the selection as it was.
//!
//! Shift and a press give the shots from the one toggled last to the tile
//! pressed its state.
//!
//! A finger scrolls the list; a tap toggles a shot. The check box of a
//! session selects all its shots, or none when all are; Ctrl+A and
//! Ctrl+Shift+A select all the shots of the source or none.
//!
//! Only the tiles and headers in the list view show the state: the rows
//! off screen have no tiles, and get theirs from the data when shown.

use std::ops::Range;
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib};

use super::HarvestWindow;
use super::rows::{self, TileRow};
use super::shot_list::ShotList;
use crate::selection::Mixed;
use crate::ui::thumbnails::after_next_frame;
use crate::ui::tile::Tile;

/// The band at the top and bottom edges of the list where a drag scrolls
/// it, in pixels.
const EDGE: f64 = 56.0;
/// How fast a drag scrolls at the edge, in pixels a second; past the edge
/// up to twice as fast.
const EDGE_SPEED: f64 = 1400.0;

/// A drag across the tiles of a list.
pub(crate) struct Dragging {
    list: Rc<ShotList>,
    /// The pointer, in the coordinates of the list view.
    x: f64,
    y: f64,
    /// Scrolls the list while the pointer is at an edge.
    tick: Option<gtk::TickCallbackId>,
    /// The time of the last frame that scrolled, in microseconds.
    frame: Option<i64>,
    /// The range follows the pointer after the next frame.
    following: bool,
}

/// Where a point of the list is in the order of the shots: on the tile of
/// a shot, or between two, `Before(n)` the shot `n` and after `n - 1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Spot {
    On(usize),
    Before(usize),
}

/// A row of the list on screen, from its top to its bottom in the list
/// view: its shots, and where the point looked for is in it.
#[derive(Clone, Debug)]
struct Line {
    top: f64,
    bottom: f64,
    shots: Range<usize>,
    spot: Spot,
}

impl HarvestWindow {
    pub(super) fn setup_selecting(&self) {
        let imp = self.imp();
        let list = &imp.shot_list;

        // The mouse: before the list view handles the press itself.
        let drag = gtk::GestureDrag::new();
        drag.set_button(gdk::BUTTON_PRIMARY);
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |gesture, x, y| {
                let touch = gesture
                    .current_event_device()
                    .is_some_and(|d| d.source() == gdk::InputSource::Touchscreen);
                let shift = gesture
                    .current_event_state()
                    .contains(gdk::ModifierType::SHIFT_MASK);
                let taken = if touch {
                    false
                } else if shift {
                    window.extend_at(x, y)
                } else {
                    window.drag_begin(x, y)
                };
                if !taken {
                    gesture.set_state(gtk::EventSequenceState::Denied);
                    return;
                }
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |gesture, dx, dy| {
                if let Some((x, y)) = gesture.start_point() {
                    window.drag_to(x + dx, y + dy);
                }
            }
        ));
        drag.connect_drag_end(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_, _, _| window.drag_end()
        ));
        let double = gtk::GestureClick::new();
        double.set_button(gdk::BUTTON_PRIMARY);
        double.set_propagation_phase(gtk::PropagationPhase::Capture);
        double.connect_released(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |gesture, presses, x, y| {
                let state = gesture.current_event_state();
                let held = gdk::ModifierType::SHIFT_MASK | gdk::ModifierType::CONTROL_MASK;
                let touch = (gesture.current_event_device())
                    .is_some_and(|d| d.source() == gdk::InputSource::Touchscreen);
                if presses == 2 && !touch && !state.intersects(held) {
                    window.double_click(x, y);
                }
            }
        ));
        list.add_controller(drag.clone());
        // Both see a press that the drag takes.
        list.add_controller(double.clone());
        double.group_with(&drag);

        // A finger: a tap toggles; a drag is the scrolled window's.
        let tap = gtk::GestureClick::new();
        tap.set_touch_only(true);
        tap.connect_released(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_, presses, x, y| {
                if presses == 1 && window.drag_begin(x, y) {
                    window.drag_end();
                }
            }
        ));
        list.add_controller(tap);

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = window)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                if key == gdk::Key::Escape && window.drag_cancel() {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        self.add_controller(keys);

        // The wheel during a drag: the range follows the pointer.
        imp.list_scroll
            .vadjustment()
            .connect_value_changed(glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_| window.follow_after_layout()
            ));
    }

    /// A press at `x`, `y` of the list view: on a tile, its shot toggles
    /// and a drag begins. False when there is no tile there.
    pub(super) fn drag_begin(&self, x: f64, y: f64) -> bool {
        let Some(list) = self.shown_list() else {
            return false;
        };
        let Some(shot) = self.shot_at(x, y) else {
            return false;
        };
        self.drag_cancel();
        list.selection_mut().begin_drag(shot);
        self.focus_shot(shot);
        self.imp().dragging.replace(Some(Dragging {
            list,
            x,
            y,
            tick: None,
            frame: None,
            following: false,
        }));
        self.show_selection();
        true
    }

    /// A double click at `x`, `y` of the list view is over: the shot there
    /// is shown large, once the drag of its second press has ended too.
    pub(super) fn double_click(&self, x: f64, y: f64) {
        let Some(shot) = self.shot_at(x, y) else {
            return;
        };
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move || {
                window.drag_end();
                window.open_large(shot);
            }
        ));
    }

    /// Shift and a press at `x`, `y` of the list view: the shots from the one
    /// toggled last to the tile there get its state. False when there is no
    /// tile there.
    pub(super) fn extend_at(&self, x: f64, y: f64) -> bool {
        let (Some(list), Some(shot)) = (self.shown_list(), self.shot_at(x, y)) else {
            return false;
        };
        self.drag_cancel();
        list.selection_mut().extend_to(shot);
        self.focus_shot(shot);
        self.show_selection();
        true
    }

    /// The pointer of a drag is at `x`, `y` of the list view: the range
    /// reaches where it is among the shots, and the list scrolls at its
    /// edges.
    pub(super) fn drag_to(&self, x: f64, y: f64) {
        {
            let mut dragging = self.imp().dragging.borrow_mut();
            let Some(drag) = dragging.as_mut() else {
                return;
            };
            drag.x = x;
            drag.y = y;
        }
        self.follow_pointer();
        self.scroll_at_edges();
    }

    pub(super) fn drag_end(&self) {
        let Some(drag) = self.imp().dragging.take() else {
            return;
        };
        if let Some(tick) = drag.tick {
            tick.remove();
        }
        drag.list.selection_mut().end_drag();
    }

    /// Esc: the shots go back to their state from before the drag. False
    /// when there is no drag.
    pub(super) fn drag_cancel(&self) -> bool {
        let Some(drag) = self.imp().dragging.take() else {
            return false;
        };
        if let Some(tick) = drag.tick {
            tick.remove();
        }
        drag.list.selection_mut().cancel_drag();
        self.show_selection();
        true
    }

    /// The range reaches where the pointer is among the shots.
    fn follow_pointer(&self) {
        let (list, x, y) = {
            let dragging = self.imp().dragging.borrow();
            let Some(drag) = dragging.as_ref() else {
                return;
            };
            (drag.list.clone(), drag.x, drag.y)
        };
        let Some(spot) = self.spot_at(x, y) else {
            return;
        };
        let changed = match spot {
            Spot::On(shot) => list.selection_mut().drag_to(shot),
            Spot::Before(next) => list.selection_mut().drag_between(next),
        };
        if changed {
            self.show_selection();
        }
    }

    /// The list moved during a drag: the range follows the pointer once
    /// the list view has laid out its rows where they are now, after the
    /// next frame.
    fn follow_after_layout(&self) {
        {
            let mut dragging = self.imp().dragging.borrow_mut();
            let Some(drag) = dragging.as_mut().filter(|d| !d.following) else {
                return;
            };
            drag.following = true;
        }
        let window = self.downgrade();
        after_next_frame(&*self.imp().shot_list, move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            if let Some(drag) = window.imp().dragging.borrow_mut().as_mut() {
                drag.following = false;
            }
            window.follow_pointer();
        });
    }

    /// Where the pointer of a drag at `x`, `y` of the list view is among
    /// the shots: a point past the top or bottom edge as on it.
    fn spot_at(&self, x: f64, y: f64) -> Option<Spot> {
        let height = f64::from(self.imp().shot_list.height());
        if height < 1.0 {
            return None;
        }
        let y = y.clamp(0.0, height - 1.0);
        spot(&self.lines(x, y), y)
    }

    /// The rows of the list view on screen, each with where the point `x`,
    /// `y` of the list view is in it.
    fn lines(&self, x: f64, y: f64) -> Vec<Line> {
        let view = &self.imp().shot_list;
        let rtl = view.direction() == gtk::TextDirection::Rtl;
        let point = gtk::graphene::Point::new(x as f32, y as f32);
        let mut lines = Vec::new();
        let mut child = view.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            let Some(bounds) = widget
                .compute_bounds(&**view)
                .filter(|_| widget.is_mapped())
            else {
                continue;
            };
            let Some(row) = widget.first_child().and_downcast::<TileRow>() else {
                continue;
            };
            let (Some(shots), Some(at)) = (row.shots(), view.compute_point(&row, &point)) else {
                continue;
            };
            let spot = rows::spot_in_row(
                (f64::from(at.x()), f64::from(at.y())),
                (row.width(), row.height()),
                row.columns(),
                rtl,
                shots.clone(),
            );
            let top = f64::from(bounds.y());
            lines.push(Line {
                top,
                bottom: top + f64::from(bounds.height()),
                shots,
                spot,
            });
        }
        lines
    }

    /// Scrolls the list frame by frame while the pointer of a drag is at
    /// its top or bottom edge, or past it.
    fn scroll_at_edges(&self) {
        let imp = self.imp();
        let mut dragging = imp.dragging.borrow_mut();
        let Some(drag) = dragging.as_mut() else {
            return;
        };
        if edge_speed(drag.y, f64::from(imp.shot_list.height())) == 0.0 {
            if let Some(tick) = drag.tick.take() {
                tick.remove();
            }
            drag.frame = None;
            return;
        }
        if drag.tick.is_some() {
            return;
        }
        let window = self.downgrade();
        drag.tick = Some(imp.shot_list.add_tick_callback(move |list, clock| {
            let Some(window) = window.upgrade() else {
                return glib::ControlFlow::Break;
            };
            window.scroll_frame(list, clock.frame_time());
            glib::ControlFlow::Continue
        }));
    }

    /// One frame of scrolling at an edge, as far as the time since the last
    /// frame and the speed there take it.
    fn scroll_frame(&self, list: &gtk::ListView, now: i64) {
        let imp = self.imp();
        let (speed, since) = {
            let mut dragging = imp.dragging.borrow_mut();
            let Some(drag) = dragging.as_mut() else {
                return;
            };
            let since = drag.frame.replace(now).map_or(0, |before| now - before);
            (edge_speed(drag.y, f64::from(list.height())), since)
        };
        if speed == 0.0 || since <= 0 {
            return;
        }
        let adjustment = imp.list_scroll.vadjustment();
        // At most a tenth of a second at once, after a slow frame.
        let seconds = (since as f64 / 1e6).min(0.1);
        let top = adjustment.upper() - adjustment.page_size();
        let value = (adjustment.value() + speed * seconds).clamp(adjustment.lower(), top);
        // The range follows through the change of the value.
        adjustment.set_value(value);
    }

    /// The shot of the tile at `x`, `y` of the list view, for a press.
    fn shot_at(&self, x: f64, y: f64) -> Option<usize> {
        let list = &self.imp().shot_list;
        let width = f64::from(list.width());
        let height = f64::from(list.height());
        if width < 2.0 || height < 2.0 {
            return None;
        }
        let picked = list.pick(
            x.clamp(1.0, width - 1.0),
            y.clamp(1.0, height - 1.0),
            gtk::PickFlags::DEFAULT,
        )?;
        let tile = picked
            .downcast_ref::<Tile>()
            .cloned()
            .or_else(|| picked.ancestor(Tile::static_type()).and_downcast())?;
        tile.shot()
    }

    /// Clears the shots `shots` of the source shown (debug builds).
    #[cfg(debug_assertions)]
    pub(crate) fn clear_shots(&self, shots: &[usize]) {
        let Some(list) = self.shown_list() else {
            return;
        };
        for &shot in shots {
            list.selection_mut().set(shot, false);
        }
        self.show_selection();
    }

    /// The text field with the keyboard focus, if it has it.
    pub(super) fn focused_text(&self) -> Option<gtk::Widget> {
        let focus = RootExt::focus(self)?;
        (focus.is::<gtk::Text>() || focus.is::<gtk::TextView>()).then_some(focus)
    }

    pub(super) fn select_all(&self, state: bool) {
        if self.shows_view("rename") {
            self.imp().rename_page.select_all(state);
            return;
        }
        // Not while the shots are out of sight.
        if self.imp().selection_bar.is_visible()
            && let Some(list) = self.shown_list()
        {
            self.drag_cancel();
            list.selection_mut().set_all(state);
            self.show_selection();
        }
    }

    /// “Select Only New”: the selection a scan leaves, the shots imported
    /// already cleared (D48).
    pub(super) fn select_new(&self) {
        if let Some(list) = self.shown_list() {
            self.drag_cancel();
            list.selection_mut()
                .set_each(list.shots().iter().map(|shot| !shot.imported()));
            self.show_selection();
        }
    }

    /// The check box of session `session`: all its shots, or none when all
    /// are selected.
    pub(super) fn toggle_session(&self, session: usize) {
        if let Some(list) = self.shown_list()
            && let Some(range) = list.session_range(session)
        {
            self.drag_cancel();
            list.selection_mut().toggle_range(range);
            self.show_selection();
        }
    }

    /// Shows the selection on the tiles and the check boxes of the
    /// sessions bound to rows.
    pub(super) fn show_selection(&self) {
        let Some(list) = self.shown_list() else {
            return;
        };
        let selection = list.selection();
        let mut child = self.imp().shot_list.first_child();
        let mut stack = Vec::new();
        while let Some(widget) = child {
            if let Some(tile) = widget.downcast_ref::<Tile>() {
                if let Some(shot) = tile.shot() {
                    tile.set_selected(selection.is_selected(shot));
                }
            } else if let Some(check) = widget.downcast_ref::<gtk::CheckButton>() {
                let session = check
                    .action_target_value()
                    .and_then(|v| v.get::<u32>())
                    .and_then(|s| usize::try_from(s).ok());
                if let Some(range) = session.and_then(|s| list.session_range(s)) {
                    show_mixed(check, selection.state_of(range));
                }
            } else if let Some(first) = widget.first_child() {
                stack.extend(widget.next_sibling());
                child = Some(first);
                continue;
            }
            child = widget.next_sibling().or_else(|| stack.pop());
        }
        drop(selection);
        self.update_bar();
    }
}

/// Where the point at `y` of the list view is among the rows `lines`: in
/// a row, where it says; between two, in a header or a gap, before the
/// shots of the row under it; under the last, after its shots.
fn spot(lines: &[Line], y: f64) -> Option<Spot> {
    if let Some(line) = lines.iter().find(|l| l.top <= y && y < l.bottom) {
        return Some(line.spot);
    }
    let under = lines
        .iter()
        .filter(|l| l.top > y)
        .min_by(|a, b| a.top.total_cmp(&b.top));
    if let Some(next) = under {
        return Some(Spot::Before(next.shots.start));
    }
    let last = lines.iter().max_by(|a, b| a.bottom.total_cmp(&b.bottom))?;
    Some(Spot::Before(last.shots.end))
}

/// The check box of a session as its shots are: checked, mixed or not.
pub(super) fn show_mixed(check: &gtk::CheckButton, state: Mixed) {
    check.set_inconsistent(state == Mixed::Some);
    check.set_active(state == Mixed::All);
}

/// How fast a drag scrolls with the pointer at `y` of a list `height`
/// high: up at the top edge, down at the bottom one, faster the closer it
/// is, up to twice as fast past the edge; 0 away from the edges.
fn edge_speed(y: f64, height: f64) -> f64 {
    let edge = EDGE.min(height / 4.0);
    if edge <= 0.0 {
        return 0.0;
    }
    let depth = if y < edge {
        (edge - y) / edge
    } else if y > height - edge {
        (y - (height - edge)) / edge
    } else {
        return 0.0;
    };
    let speed = EDGE_SPEED * depth.min(2.0);
    if y < edge { -speed } else { speed }
}

/// Leaves no text of `text`, a text field, selected.
pub(super) fn unselect_text(text: &gtk::Widget) {
    if let Some(editable) = text.downcast_ref::<gtk::Text>() {
        let at = editable.position();
        editable.select_region(at, at);
    } else if let Some(view) = text.downcast_ref::<gtk::TextView>() {
        let buffer = view.buffer();
        let at = buffer.iter_at_mark(&buffer.get_insert());
        buffer.select_range(&at, &at);
    }
}

#[cfg(test)]
mod tests {
    use super::{Line, Spot, edge_speed, spot};

    /// A row of 150 px with `shots`, at `top`, the point on `spot` in it.
    fn row(top: f64, shots: std::ops::Range<usize>, spot: Spot) -> Line {
        Line {
            top,
            bottom: top + 150.0,
            shots,
            spot,
        }
    }

    #[test]
    fn a_point_in_the_list_is_where_it_is_among_its_rows() {
        // A session ending with shots 920 to 925 and 926 to 931, the last
        // of the list, and 40 px of the list under it.
        let end = [
            row(300.0, 920..926, Spot::On(923)),
            row(450.0, 926..932, Spot::On(929)),
        ];
        assert_eq!(spot(&end, 320.0), Some(Spot::On(923)));
        assert_eq!(spot(&end, 500.0), Some(Spot::On(929)));
        // Under the last row: after the last shot.
        assert_eq!(spot(&end, 630.0), Some(Spot::Before(932)));
        // Above the first row on screen: before its shots.
        assert_eq!(spot(&end, 100.0), Some(Spot::Before(920)));
        // A header of 70 px between two sessions, the rows in any order.
        let middle = [
            row(290.0, 13..19, Spot::On(15)),
            row(-80.0, 7..10, Spot::On(8)),
            row(70.0, 10..13, Spot::On(11)),
        ];
        assert_eq!(spot(&middle, 300.0), Some(Spot::On(15)));
        assert_eq!(spot(&middle, 0.0), Some(Spot::On(8)));
        assert_eq!(spot(&middle, 219.9), Some(Spot::On(11)));
        assert_eq!(spot(&middle, 70.0), Some(Spot::On(11)));
        assert_eq!(spot(&middle, 220.0), Some(Spot::Before(13)));
        assert_eq!(spot(&middle, 289.9), Some(Spot::Before(13)));
        assert_eq!(spot(&middle, 460.0), Some(Spot::Before(19)));
        assert_eq!(spot(&middle, -100.0), Some(Spot::Before(7)));
        // Nothing on screen: nowhere.
        assert_eq!(spot(&[], 10.0), None);
    }

    #[test]
    fn a_drag_scrolls_faster_closer_to_an_edge() {
        let height = 600.0;
        assert_eq!(edge_speed(300.0, height), 0.0);
        assert!(edge_speed(40.0, height) < 0.0);
        assert!(edge_speed(10.0, height) < edge_speed(40.0, height));
        assert!(edge_speed(-200.0, height) <= edge_speed(-20.0, height));
        assert_eq!(edge_speed(-500.0, height), -2.0 * super::EDGE_SPEED);
        assert!(edge_speed(570.0, height) > edge_speed(550.0, height));
        assert!(edge_speed(550.0, height) > 0.0);
        assert_eq!(edge_speed(2000.0, height), 2.0 * super::EDGE_SPEED);
    }
}
