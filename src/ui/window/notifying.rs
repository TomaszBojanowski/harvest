// SPDX-License-Identifier: GPL-3.0-or-later

//! Notifications of what ended while nobody looked at the window (PLAN.md
//! 4.10): an import, a deletion from a card, a card that was ejected. A click
//! shows the import; they go once the window is looked at.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};

use super::HarvestWindow;

/// What a notification is of: another one of the same replaces it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Of {
    Import(i64),
    Deletion(i64),
    Card,
}

impl Of {
    const NAMES: [&str; 3] = ["import", "deletion", "card"];

    fn name(self) -> &'static str {
        match self {
            Self::Import(_) => Self::NAMES[0],
            Self::Deletion(_) => Self::NAMES[1],
            Self::Card => Self::NAMES[2],
        }
    }

    /// The import a click shows.
    fn import(self) -> Option<i64> {
        match self {
            Self::Import(import) | Self::Deletion(import) => Some(import),
            Self::Card => None,
        }
    }
}

impl HarvestWindow {
    pub(super) fn setup_notifying(&self) {
        self.connect_is_active_notify(|window| {
            if let Some(app) = window.application().filter(|_| window.is_active()) {
                for name in Of::NAMES {
                    app.withdraw_notification(name);
                }
            }
        });
    }

    /// Notifications are wanted, and nobody looks at the window.
    pub(super) fn is_unseen(&self) -> bool {
        !self.is_active() && self.settings().boolean("notify")
    }

    /// Tells what ended, when it is not seen.
    pub(super) fn tell(&self, of: Of, title: &str, body: Option<&str>) {
        let Some(app) = self.application().filter(|_| self.is_unseen()) else {
            return;
        };
        let notification = gio::Notification::new(title);
        if let Some(body) = body {
            notification.set_body(Some(body));
        }
        if let Some(import) = of.import() {
            notification
                .set_default_action_and_target_value("app.show-import", Some(&import.to_variant()));
        }
        app.send_notification(Some(of.name()), &notification);
    }

    /// Shows the import `import`: its summary, or its details in the Log.
    pub(crate) fn show_import(&self, import: i64) {
        let imp = self.imp();
        self.present();
        if self.summary_import() == Some(import) {
            self.show_job_source();
            return;
        }
        imp.view_stack.set_visible_child_name("log");
        if let Some(position) = self.journal_position_of(import) {
            // “Back” from it leads to the list, not to a rename shown before.
            if imp.journal_view.visible_page_tag().as_deref() == Some("rename") {
                imp.journal_view.pop_to_tag("imports");
            }
            self.open_import_at(position);
        } else {
            glib::g_message!("harvest", "no import {import} to show");
        }
    }
}
