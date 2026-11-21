// SPDX-License-Identifier: GPL-3.0-or-later

//! Selecting the shots of the source shown with the mouse (PLAN.md 4.2,
//! D22, D23, D30). A press anywhere on a tile toggles its shot; dragging on
//! to other tiles gives the range the state the first shot got
//! (`selection.rs`). Near the top or bottom edge of the list, or past it,
//! the list scrolls by itself, faster closer to the edge, frame by frame,
//! and the range grows with it; the mouse wheel scrolls during a drag too.
//! Esc cancels a drag.
//!
//! Shift and a press give the shots from the one toggled last to the tile
//! pressed its state.
//!
//! A finger scrolls the list; a tap toggles a shot. The check box of a
//! session selects all its shots, or none when all are; Ctrl+A and
//! Ctrl+Shift+A select all the shots of the source or none.
//!
//! Only the tiles and headers bound to rows show the state: the rows off
//! screen have no widgets, and get theirs from the data when bound.

use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib};

use super::HarvestWindow;
use super::shot_list::ShotList;
use crate::selection::Mixed;
use crate::ui::tile::Tile;

/// The band at the top and bottom edges of the list where a drag scrolls
/// it, in pixels.
const EDGE: f64 = 56.0;
/// How fast a drag scrolls at the edge, in pixels a second; past the edge
/// up to twice as fast.
const EDGE_SPEED: f64 = 1400.0;

/// A drag across the tiles of a list.
pub struct Dragging {
    list: Rc<ShotList>,
    /// The pointer, in the coordinates of the list view.
    x: f64,
    y: f64,
    /// Scrolls the list while the pointer is at an edge.
    tick: Option<gtk::TickCallbackId>,
    /// The time of the last frame that scrolled, in microseconds.
    frame: Option<i64>,
    /// The time between the frames that scrolled, in microseconds
    /// (`HARVEST_DEBUG_FRAMES`, debug builds).
    #[cfg(debug_assertions)]
    frames: Vec<i64>,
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
        list.add_controller(drag);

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
                move |_| window.follow_pointer()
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
            #[cfg(debug_assertions)]
            frames: Vec::new(),
        }));
        self.show_selection();
        true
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
    /// reaches the tile there, and the list scrolls at its edges.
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
        #[cfg(debug_assertions)]
        report_frames(&drag.frames);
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
        #[cfg(debug_assertions)]
        report_frames(&drag.frames);
        self.show_selection();
        true
    }

    /// The range reaches the tile under the pointer; over a gap, a header
    /// or an empty place it stays as it is.
    fn follow_pointer(&self) {
        let (list, x, y) = {
            let dragging = self.imp().dragging.borrow();
            let Some(drag) = dragging.as_ref() else {
                return;
            };
            (drag.list.clone(), drag.x, drag.y)
        };
        let Some(shot) = self.shot_at(x, y) else {
            return;
        };
        if list.selection_mut().drag_to(shot) {
            self.show_selection();
        }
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
            #[cfg(debug_assertions)]
            if since > 0 {
                drag.frames.push(since);
            }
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

    /// The shot of the tile at `x`, `y` of the list view; a point past an
    /// edge counts as on it.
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
    pub fn clear_shots(&self, shots: &[usize]) {
        let Some(list) = self.shown_list() else {
            return;
        };
        for &shot in shots {
            if list.selection().is_selected(shot) {
                list.selection_mut().toggle(shot);
            }
        }
        self.show_selection();
    }

    pub(super) fn select_all(&self, state: bool) {
        if let Some(list) = self.shown_list() {
            self.drag_cancel();
            list.selection_mut().set_all(state);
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

/// Debug builds only: with `HARVEST_DEBUG_FRAMES=FOLDER`, the time between
/// the frames in which a drag scrolled the list goes, one a line in
/// milliseconds, to `FOLDER/frames-SECONDS.txt`, with the median, the 95th
/// percentile and the longest on stderr. Frames come one after another
/// only while the list scrolls, so only those count.
#[cfg(debug_assertions)]
fn report_frames(frames: &[i64]) {
    let Some(folder) = std::env::var_os("HARVEST_DEBUG_FRAMES") else {
        return;
    };
    if frames.is_empty() {
        return;
    }
    let mut ms: Vec<f64> = frames.iter().map(|us| *us as f64 / 1000.0).collect();
    let lines: String = ms.iter().map(|m| format!("{m:.3}\n")).collect();
    let seconds = glib::DateTime::now_local().map_or(0, |now| now.to_unix());
    let path = std::path::Path::new(&folder).join(format!("frames-{seconds}.txt"));
    if let Err(e) = std::fs::write(&path, lines) {
        eprintln!("harvest: cannot write {}: {e}", path.display());
    }
    ms.sort_by(f64::total_cmp);
    let at = |q: f64| ms[((ms.len() - 1) as f64 * q).round() as usize];
    eprintln!(
        "harvest: {} frames scrolled: median {:.1} ms, p95 {:.1} ms, longest {:.1} ms ({})",
        ms.len(),
        at(0.5),
        at(0.95),
        at(1.0),
        path.display()
    );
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

#[cfg(test)]
mod tests {
    use super::edge_speed;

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
