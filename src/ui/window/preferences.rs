// SPDX-License-Identifier: GPL-3.0-or-later

//! The preferences in the window (D64): the dialog, and what the window
//! does when a setting of it changes.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use super::HarvestWindow;
use super::sidebar::space_text;
use crate::clock_shift::Shifts;
use crate::db::DbError;
use crate::sources;
use crate::ui::preferences::Preferences;

impl HarvestWindow {
    pub(super) fn setup_preferences(&self) {
        for key in ["session-break", "import-raw", "clock-shifts"] {
            self.settings().connect_changed(
                Some(key),
                glib::clone!(
                    #[weak(rename_to = window)]
                    self,
                    move |_, _| window.list_again()
                ),
            );
        }
        // The item of the menu of the bar, with its check mark (D85).
        self.add_action(&self.settings().create_action("hide-imported"));
        self.settings().connect_changed(
            Some("hide-imported"),
            glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_, _| window.hide_imported_changed()
            ),
        );
        self.remember_server();
        self.settings().connect_changed(
            Some("immich-server"),
            glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_, _| window.server_changed()
            ),
        );
        self.settings().connect_changed(
            Some("auto-import"),
            glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_, _| window.auto_import_changed()
            ),
        );
    }

    /// The shots imported already are hidden (D85).
    pub(super) fn hides_imported(&self) -> bool {
        self.settings().boolean("hide-imported")
    }

    /// “Hide Already Imported” was turned on or off. The button that did it
    /// may be gone with its page: the focus goes to what took its place.
    fn hide_imported_changed(&self) {
        let page = || self.imp().source_stack.visible_child_name();
        let before = page();
        self.list_again();
        if page() != before {
            self.focus_back_to_shots();
        }
    }

    /// The RAW files of RAW+JPEG pairs are imported (D65).
    pub(super) fn imports_raw(&self) -> bool {
        self.settings().boolean("import-raw")
    }

    /// The corrections of the clocks of the cameras (D79).
    pub(super) fn clock_shifts(&self) -> Shifts {
        Shifts::of_settings(self.settings())
    }

    /// The longest break inside a session, in seconds (D21).
    pub(super) fn session_break(&self) -> i64 {
        i64::from(self.settings().int("session-break")) * 60
    }

    /// Opens the preferences on the page `page`.
    pub(super) fn show_preferences(&self, page: &str) {
        let dialog = Preferences::new(self.settings());
        dialog.set_visible_page_name(page);
        dialog.present(Some(self));
        self.show_cameras(&dialog);
        self.update_preferences();
        // A key saved acts at once, also with the dialog open (D78).
        dialog.imp().key_saved.replace(Some(Box::new(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move || window.end_pass_after_files()
        ))));
        // The server or its key may be another one now.
        dialog.connect_closed(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| window.upload_again()
        ));
        dialog.imp().next_number.connect_value_notify(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |row| window.set_next_number(row.value() as u64)
        ));
    }

    /// Shows the cameras whose clocks can be corrected in `dialog` (D79):
    /// those of the photos imported before, of the source shown and of the
    /// folder in the Rename view.
    pub(super) fn show_cameras(&self, dialog: &Preferences) {
        let imported = self.with_database(|db| db.cameras());
        let imported = match imported {
            Some(Ok(cameras)) => cameras,
            Some(Err(e)) => {
                glib::g_warning!("harvest", "cannot read the cameras: {e}");
                Vec::new()
            }
            None => Vec::new(),
        };
        let cameras = (self.shown_cameras().into_iter())
            .chain(imported)
            .chain(self.imp().rename_page.cameras())
            .collect();
        dialog.show_cameras(cameras);
    }

    /// Sets the number the counter gives next (D67); during an import the
    /// row is off.
    fn set_next_number(&self, next: u64) {
        let set = self.with_database(|db| db.set_next_number(next));
        if let Some(Err(e)) = set {
            glib::g_warning!("harvest", "cannot set the counter: {e}");
        }
        self.show_next_number();
    }

    fn show_next_number(&self) {
        let Some(dialog) = self.open_preferences() else {
            return;
        };
        let numbers = self.with_database(|db| Ok((db.next_number()?, db.given_numbers()?)));
        match numbers {
            Some(Ok((next, given))) => dialog.show_next_number(next, given),
            Some(Err::<_, DbError>(e)) => {
                glib::g_warning!("harvest", "cannot read the counter: {e}");
            }
            None => {}
        }
    }

    /// The preferences, while they are open.
    pub(super) fn open_preferences(&self) -> Option<Preferences> {
        self.visible_dialog().and_downcast()
    }

    /// Where the copies go and the free space there, and the counter, in
    /// the preferences.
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
        self.show_next_number();
        dialog
            .imp()
            .next_number
            .set_sensitive(!self.import_is_running());
    }
}
