// SPDX-License-Identifier: GPL-3.0-or-later

//! The shots of the source shown, one at a time and large (D83): Enter or a
//! double click on a tile opens the dialog, the arrows go to the shot before
//! and after, Space toggles the one shown as on its tile, and Escape closes
//! it. The tile of the shot shown last has the focus then.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib};

use super::HarvestWindow;
use super::content::large_content;
use crate::sessions::Move;
use crate::ui::large_preview::LargePreview;

impl HarvestWindow {
    /// The dialog, while it is open.
    pub(super) fn large_preview(&self) -> Option<LargePreview> {
        self.imp().large_preview.upgrade()
    }

    /// Shows `shot` large. While the files of the source are imported its
    /// tiles are not there, and neither is this.
    pub(crate) fn open_large(&self, shot: usize) -> bool {
        let files = self.imp().source_stack.visible_child_name();
        if files.as_deref() != Some("files") || self.large_preview().is_some() {
            return false;
        }
        let dialog = LargePreview::new();
        if !self.show_large(&dialog, shot) {
            return false;
        }
        self.drag_cancel();
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = window)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                if window.large_key(key) {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        dialog.add_controller(keys);
        dialog.connect_closed(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |dialog| {
                window.imp().large_preview.set(None);
                if let Some(shot) = window.shot_of_large(dialog) {
                    window.focus_shot(shot);
                }
            }
        ));
        self.imp().large_preview.set(Some(&dialog));
        dialog.present(Some(self));
        // libadwaita gives it the focus only with a later frame: a key
        // pressed until then would be lost.
        dialog.child_focus(gtk::DirectionType::TabForward);
        true
    }

    /// A key pressed in the dialog; true when it acts.
    pub(super) fn large_key(&self, key: gdk::Key) -> bool {
        let step = match key {
            gdk::Key::Left | gdk::Key::KP_Left => Move::Back,
            gdk::Key::Right | gdk::Key::KP_Right => Move::Forward,
            gdk::Key::space | gdk::Key::KP_Space => {
                self.toggle_large();
                return true;
            }
            // The binding of libadwaita is on the sheet in the dialog, which
            // takes no keys before its first frame.
            gdk::Key::Escape => {
                return self.large_preview().is_some_and(|dialog| dialog.close());
            }
            _ => return false,
        };
        let (Some(dialog), Some(list)) = (self.large_preview(), self.shown_list()) else {
            return false;
        };
        let next = (self.shot_of_large(&dialog)).and_then(|shot| list.moved(shot, step));
        if let Some(next) = next {
            self.show_large(&dialog, next);
        }
        true
    }

    /// Toggles the shot shown large.
    pub(super) fn toggle_large(&self) {
        let Some(dialog) = self.large_preview() else {
            return;
        };
        if let (Some(list), Some(shot)) = (self.shown_list(), self.shot_of_large(&dialog)) {
            list.selection_mut().toggle(shot);
            self.show_selection();
            dialog.set_selected(list.selection().is_selected(shot));
        }
    }

    /// The source shown, or its files, changed: the dialog goes when its
    /// shot is not among the tiles any more.
    pub(super) fn update_large(&self) {
        let Some(dialog) = self.large_preview() else {
            return;
        };
        let page = self.imp().source_stack.visible_child_name();
        match self.shot_of_large(&dialog) {
            Some(shot) if page.as_deref() == Some("files") => {
                self.show_large(&dialog, shot);
            }
            _ => dialog.force_close(),
        }
    }

    fn show_large(&self, dialog: &LargePreview, shot: usize) -> bool {
        let Some(list) = self.shown_list() else {
            return false;
        };
        let Some(content) = list.shots().get(shot).map(|s| large_content(shot, s)) else {
            return false;
        };
        dialog.show(crate::ui::large_preview::Shown {
            selected: list.selection().is_selected(shot),
            ..content
        });
        true
    }

    /// Shows `shot` in `dialog` again (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(super) fn large_over(&self, dialog: &LargePreview, shot: usize) {
        self.show_large(dialog, shot);
    }

    /// The place of the shot of `dialog` in the list shown now.
    fn shot_of_large(&self, dialog: &LargePreview) -> Option<usize> {
        self.shown_list()?.shot_of(&dialog.key()?.path)
    }
}
