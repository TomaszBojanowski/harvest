// SPDX-License-Identifier: GPL-3.0-or-later

//! The preferences in the window (D64): the dialog, and what the window
//! does when a setting of it changes.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use super::HarvestWindow;
use super::sidebar::space_text;
use crate::sources;
use crate::ui::preferences::Preferences;

impl HarvestWindow {
    pub(super) fn setup_preferences(&self) {
        self.settings().connect_changed(
            Some("session-break"),
            glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_, _| window.list_again()
            ),
        );
    }

    /// The longest break inside a session, in seconds (D21).
    pub(super) fn session_break(&self) -> i64 {
        i64::from(self.settings().int("session-break")) * 60
    }

    pub(super) fn show_preferences(&self) {
        let dialog = Preferences::new(self.settings());
        dialog.present(Some(self));
        self.update_preferences();
    }

    /// The preferences, while they are open.
    pub(super) fn open_preferences(&self) -> Option<Preferences> {
        self.visible_dialog().and_downcast()
    }

    /// Where the copies go and the free space there, in the preferences.
    pub(super) fn update_preferences(&self) {
        let Some(dialog) = self.open_preferences() else {
            return;
        };
        let folder = sources::display_path(&self.destination(), &glib::home_dir());
        let shown = match self.imp().destination_free.get() {
            Some(free) => format!("{folder} · {}", space_text(None, free)),
            None => folder,
        };
        dialog.show_destination(&shown);
    }
}
