// SPDX-License-Identifier: GPL-3.0-or-later

//! The keyboard on the shots of the source shown (PLAN.md 4.2, 5.1). The
//! arrows move between the shots, across rows and sessions; Up and Down
//! keep the column. Home and End go to the first and the last shot, Page
//! Up and Page Down a screen of rows. Space toggles the shot, Shift+Space
//! gives the shots from the one toggled last its state, Ctrl+Space selects
//! the whole session, or clears it when all of it is selected. Ctrl+A and
//! Ctrl+Shift+A act here before the list view's own Ctrl+A. Enter shows
//! the shot large (`large.rs`).
//!
//! One tile at a time takes the focus: the tile of the shot the keys or
//! the mouse reached last. Tab leaves the list from it and comes back to
//! it, into view; when the rows are made again, the focus stays on its
//! shot. When the row of that tile leaves the screen, GTK moves the focus
//! to the list, now and then by way of the window: the list stays where
//! it is then.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib};

use super::HarvestWindow;
use super::rows;
use crate::sessions::Move;
use crate::ui::thumbnails::after_next_frame;
use crate::ui::tile::{self, Tile};

impl HarvestWindow {
    pub(super) fn setup_keyboard(&self) {
        let list = &self.imp().shot_list;
        // Focus coming into the list goes back to the row it left; Tab
        // out of it is `leave_list`.
        list.set_tab_behavior(gtk::ListTabBehavior::Item);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = window)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, state| {
                if window.list_key(key, state) {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        list.add_controller(keys);

        // The focus on the list itself goes on to the tile that takes it,
        // once the window has it: it is set after this signal.
        let focus = gtk::EventControllerFocus::new();
        focus.connect_enter(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| {
                let by_tab = window.imp().tabbing.get();
                glib::idle_add_local_once(glib::clone!(
                    #[weak]
                    window,
                    move || window.focus_into_list(by_tab)
                ));
            }
        ));
        list.add_controller(focus);

        let tab = gtk::EventControllerKey::new();
        tab.set_propagation_phase(gtk::PropagationPhase::Capture);
        tab.connect_key_pressed(glib::clone!(
            #[weak(rename_to = window)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                if matches!(
                    key,
                    gdk::Key::Tab | gdk::Key::ISO_Left_Tab | gdk::Key::KP_Tab
                ) {
                    window.tab_pressed();
                }
                glib::Propagation::Proceed
            }
        ));
        self.add_controller(tab);
    }

    /// Tab or Shift+Tab: until the key is handled, the focus that comes to
    /// the list goes on to the tile that takes it, into view.
    pub(super) fn tab_pressed(&self) {
        self.imp().tabbing.set(true);
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move || window.imp().tabbing.set(false)
        ));
    }

    /// A key pressed on the list; true when it acts.
    pub(super) fn list_key(&self, key: gdk::Key, state: gdk::ModifierType) -> bool {
        let control = state.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
        if control && matches!(key, gdk::Key::a | gdk::Key::A) {
            let action = if shift {
                "win.select-none"
            } else {
                "win.select-all"
            };
            if let Err(e) = WidgetExt::activate_action(self, action, None) {
                glib::g_warning!("harvest", "cannot activate {action}: {e}");
            }
            return true;
        }
        let (Some(list), Some(shot)) = (self.shown_list(), self.focused_shot()) else {
            return false;
        };
        if matches!(
            key,
            gdk::Key::Tab | gdk::Key::ISO_Left_Tab | gdk::Key::KP_Tab
        ) {
            let back = shift || key == gdk::Key::ISO_Left_Tab;
            self.leave_list(if back {
                gtk::DirectionType::TabBackward
            } else {
                gtk::DirectionType::TabForward
            });
            return true;
        }
        let step = match key {
            gdk::Key::Left | gdk::Key::KP_Left => Move::Back,
            gdk::Key::Right | gdk::Key::KP_Right => Move::Forward,
            gdk::Key::Up | gdk::Key::KP_Up => Move::Up(1),
            gdk::Key::Down | gdk::Key::KP_Down => Move::Down(1),
            gdk::Key::Page_Up | gdk::Key::KP_Page_Up => Move::Up(self.rows_per_page()),
            gdk::Key::Page_Down | gdk::Key::KP_Page_Down => Move::Down(self.rows_per_page()),
            gdk::Key::Home | gdk::Key::KP_Home => Move::First,
            gdk::Key::End | gdk::Key::KP_End => Move::Last,
            gdk::Key::space | gdk::Key::KP_Space => {
                self.drag_cancel();
                if control {
                    if let Some(range) = list.session_of(shot) {
                        list.selection_mut().toggle_range(range);
                    }
                } else if shift {
                    list.selection_mut().extend_to(shot);
                } else {
                    list.selection_mut().toggle(shot);
                }
                self.show_selection();
                return true;
            }
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter if !control && !shift => {
                self.open_large(shot);
                return true;
            }
            _ => return false,
        };
        if let Some(target) = list.moved(shot, step) {
            self.focus_shot(target);
        }
        true
    }

    /// Tab from a tile: the focus goes to the widget after the list, or
    /// before it, not to another tile. The list takes no focus meanwhile.
    fn leave_list(&self, direction: gtk::DirectionType) {
        let list = &self.imp().shot_list;
        list.set_can_focus(false);
        self.child_focus(direction);
        list.set_can_focus(true);
    }

    /// The shot of the tile with the focus, in the list.
    pub(super) fn focused_shot(&self) -> Option<usize> {
        let focus = RootExt::focus(self)?;
        let tile = focus.downcast_ref::<Tile>()?;
        tile.is_ancestor(&*self.imp().shot_list)
            .then(|| tile.shot())
            .flatten()
    }

    /// Moves the focus to the tile of `shot`: its row comes into view, and
    /// the tile takes the focus once it is shown.
    pub(super) fn focus_shot(&self, shot: usize) {
        let Some(list) = self.shown_list() else {
            return;
        };
        list.set_focus(Some(shot));
        self.show_focus();
        let imp = self.imp();
        self.leave_start();
        if let Some(position) = list.position_of(shot) {
            imp.shot_list
                .scroll_to(position, gtk::ListScrollFlags::NONE, None);
        }
        if self.grab_tile(shot) {
            return;
        }
        let window = self.downgrade();
        after_next_frame(&*imp.shot_list, move || {
            if let Some(window) = window.upgrade() {
                window.grab_tile(shot);
            }
        });
    }

    /// The focus left with the button that had it: to the shot that had it
    /// before, or to the first one on screen, as Tab brings it into the
    /// list, when the shots are shown; with all of them hidden (D85), to the
    /// button that shows them.
    pub(super) fn focus_back_to_shots(&self) {
        let shown = self.imp().source_stack.visible_child_name();
        if shown.as_deref() == Some("all-imported") {
            self.imp().show_imported_button.grab_focus();
            return;
        }
        if let Some(list) = self.shown_list()
            && shown.as_deref() == Some("files")
        {
            let shot = list
                .focus()
                .or_else(|| self.top_visible_shot())
                .unwrap_or(0);
            self.focus_shot(shot);
        }
    }

    fn grab_tile(&self, shot: usize) -> bool {
        bound_tiles(self.imp().shot_list.upcast_ref())
            .into_iter()
            .find(|t| t.shot() == Some(shot) && t.is_mapped())
            .is_some_and(|t| t.grab_focus())
    }

    /// Only the tile of the shot with the focus takes it; a row off screen
    /// keeps its tiles only for that shot.
    pub(super) fn show_focus(&self) {
        let focus = self.shown_list().and_then(|l| l.focus());
        let list = &self.imp().shot_list;
        for tile in bound_tiles(list.upcast_ref()) {
            tile.set_focusable(tile.shot().is_some() && tile.shot() == focus);
        }
        for row in rows::bound_rows(list) {
            row.trim();
        }
    }

    /// The focus came to the list itself, not to a tile: on to the shot
    /// with the focus before, or to the first one on screen. Brought by
    /// Tab, the list scrolls to it; otherwise it was GTK, as the row of
    /// that tile left the screen, and the focus goes back to the tile only
    /// while it is on screen.
    fn focus_into_list(&self, by_tab: bool) {
        let imp = self.imp();
        let on_list =
            RootExt::focus(self).is_some_and(|f| f == *imp.shot_list.upcast_ref::<gtk::Widget>());
        if !on_list {
            return;
        }
        let Some(list) = self.shown_list() else {
            return;
        };
        let shot = list
            .focus()
            .or_else(|| self.top_visible_shot())
            .unwrap_or(0);
        if by_tab {
            self.focus_shot(shot);
        } else {
            self.grab_tile(shot);
        }
    }

    /// As many rows as the list shows at once.
    fn rows_per_page(&self) -> usize {
        let imp = self.imp();
        let row = bound_tiles(imp.shot_list.upcast_ref())
            .into_iter()
            .find(|t| t.is_mapped())
            .map_or(0, |t| t.height() + 2 * tile::MARGIN);
        let page = imp.list_scroll.vadjustment().page_size();
        if row <= 0 {
            return 1;
        }
        ((page / f64::from(row)).floor() as usize).max(1)
    }
}

/// The tiles of the rows bound under `root`, shown or not.
pub(super) fn bound_tiles(root: &gtk::Widget) -> Vec<Tile> {
    let mut found = Vec::new();
    let mut child = root.first_child();
    while let Some(widget) = child {
        match widget.clone().downcast::<Tile>() {
            Ok(tile) => found.push(tile),
            Err(widget) => found.extend(bound_tiles(&widget)),
        }
        child = widget.next_sibling();
    }
    found
}
