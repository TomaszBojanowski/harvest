// SPDX-License-Identifier: GPL-3.0-or-later

//! A destination a sandbox has no access to, in the tour with two cards,
//! whose root is in memory as that of a Flatpak (`tests/memory-root.sh`):
//! the card is not imported by itself and its banner says why, an import
//! started by hand says it too, and with a folder on the disk chosen in the
//! panel the import goes there.

use std::path::{Path, PathBuf};

use super::*;
use crate::copy::is_in_sandbox_memory;
use crate::sources::Source;

/// Where the sandbox has nothing; with a mark of markup in its name.
pub(super) const NO_ACCESS: &str = "/no-access/R&D";

/// What is said of it when an import is started by hand, in English and in
/// Polish; the banner of a card says it in fewer words.
pub(super) fn told() -> [String; 2] {
    [
        format!(
            "Harvest has no access to {NO_ACCESS}. The copies would be gone once it closes, so nothing was imported. Choose the destination folder again, or allow Harvest to access it."
        ),
        format!(
            "Harvest nie ma dostępu do katalogu {NO_ACCESS}. Kopie zniknęłyby po zamknięciu programu, więc nic nie zaimportowano. Wybierz miejsce docelowe jeszcze raz albo zezwól Harvest na dostęp do niego."
        ),
    ]
}

impl Tour {
    /// `card` is shown with its shots and nothing runs; so it is at the end.
    pub(super) async fn no_access(&self, card: &Source) {
        let settings = self.window.settings().clone();
        self.another_photo(card);
        let set = settings.set_string("destination-folder", NO_ACCESS);
        let on = settings.set_boolean("auto-import", true);
        self.check(
            set.is_ok()
                && on.is_ok()
                && is_in_sandbox_memory(Path::new("/")).is_ok_and(|memory| memory),
            "the destination is a folder that a sandbox has no access to",
        );
        self.not_by_itself(card).await;
        let off = settings.set_boolean("auto-import", false);
        self.check(off.is_ok(), "the setting is off again");
        self.chosen_again(card).await;
        let back = settings.set_string("destination-folder", "");
        self.check(back.is_ok(), "the destination is put back");
    }

    /// The card inserted is not imported by itself, and its banner says why.
    async fn not_by_itself(&self, card: &Source) {
        let banner = self
            .refused(card, "to a folder there is no access to", "")
            .await;
        // As it reads, with the mark in the path.
        let texts = [
            format!(
                "Not imported automatically. Harvest has no access to {NO_ACCESS}: choose the destination folder again."
            ),
            format!(
                "Import nie ruszył automatycznie. Harvest nie ma dostępu do katalogu {NO_ACCESS}: wybierz miejsce docelowe jeszcze raz."
            ),
        ];
        self.check(
            texts.contains(&banner),
            &format!("the banner says that there is no access, and what to do: {banner:?}"),
        );
        // The lines of a text that is new are those of the width before, if
        // any, until the next frame.
        self.expect(
            "the text of the banner is whole",
            || {
                find_all::<gtk::Label>(self.imp().auto_banner.upcast_ref())
                    .into_iter()
                    .find(|label| label.label().contains("/no-access/"))
                    .map(|label| (label.width() > 0, label.layout().is_ellipsized()))
            },
            |laid| *laid == Some((true, false)),
        )
        .await;
        self.check(
            !Path::new(NO_ACCESS).exists(),
            "nothing is made where there is no access",
        );
    }

    /// An import started by hand is refused with the same words; with a
    /// folder on the disk chosen in the panel, it goes there.
    async fn chosen_again(&self, card: &Source) {
        let imports = self.imports();
        self.activate("win.import");
        let panel = self.window.import_panel();
        let start = &panel.imp().start_button;
        until(WAIT, || start.is_mapped() && start.is_sensitive()).await;
        panel.imp().presets.set_active_name(Some("date"));
        start.activate();
        let alert = || {
            let dialog = self.window.visible_dialog();
            dialog.and_downcast::<adw::AlertDialog>()
        };
        until(WAIT, || alert().is_some()).await;
        let body = alert().map(|alert| (alert.body().to_string(), alert.is_body_use_markup()));
        self.check(
            (body.as_ref()).is_some_and(|(body, markup)| told().contains(body) && !markup)
                && self.imports() == imports
                && !Path::new(NO_ACCESS).exists(),
            &format!("an import started by hand does not start, and says the same: {body:?}"),
        );
        if let Some(alert) = alert() {
            alert.close();
        }
        until(WAIT, || alert().is_none()).await;

        let pictures = glib::user_special_dir(glib::UserDirectory::Pictures);
        let chosen = pictures.unwrap_or_default().join("chosen R&D");
        let made = std::fs::create_dir_all(&chosen);
        let change = find_all::<gtk::Button>(panel.upcast_ref())
            .into_iter()
            .find(|b| b.action_name().as_deref() == Some("win.choose-destination"));
        self.check(
            made.is_ok() && change.is_some(),
            "the panel stays, with the button that changes the destination",
        );
        if let Some(change) = change {
            change.emit_clicked();
        }
        self.choose_in_the_chooser(&chosen).await;
        self.expect(
            "the folder chosen is the destination",
            || self.window.destination(),
            |destination| *destination == chosen,
        )
        .await;
        start.activate();
        let done = until(WAIT, || {
            self.page() == "summary" && self.imports() == imports + 1
        })
        .await;
        let copies: Vec<PathBuf> = (self.latest_files().iter())
            .map(|file| chosen.join(&file.target_path))
            .collect();
        self.check(
            done && !copies.is_empty()
                && self.all_copies_right(&card.path, &chosen)
                && (copies.iter()).all(|copy| is_in_sandbox_memory(copy).is_ok_and(|m| !m)),
            &format!(
                "the import goes to the folder chosen, and its copy is on the disk: {copies:?}"
            ),
        );
        if done {
            self.leave_summary().await;
        }
    }

    /// Chooses `folder` in the folder chooser of GTK, once it is open.
    #[expect(
        deprecated,
        reason = "the dialog of GtkFileDialog is a GtkFileChooserDialog"
    )]
    async fn choose_in_the_chooser(&self, folder: &Path) {
        let chooser = || {
            let toplevels = gtk::Window::toplevels();
            (0..toplevels.n_items())
                .filter_map(|i| toplevels.item(i).and_downcast::<gtk::FileChooserDialog>())
                .find(|dialog| dialog.is_visible())
        };
        until(WAIT, || chooser().is_some()).await;
        let Some(dialog) = chooser() else {
            self.check(false, "a folder chooser opens");
            return;
        };
        // It opens at the destination, which is not there: GTK goes to the
        // nearest folder that is, and would leave one set before that. Then
        // the bar of its path is made (GTK#8534).
        until(WAIT, || {
            dialog.current_folder().is_some() && path_made(dialog.upcast_ref())
        })
        .await;
        let file = gio::File::for_path(folder);
        let set = dialog.set_current_folder(Some(&file));
        let there = until(WAIT, || {
            let at = dialog.current_folder().and_then(|at| at.path());
            at.as_deref() == Some(folder) && path_made(dialog.upcast_ref())
        })
        .await;
        dialog.response(gtk::ResponseType::Accept);
        let closed = until(WAIT, || chooser().is_none()).await;
        self.check(
            set.is_ok() && there && closed,
            "a folder is chosen in the folder chooser, which closes",
        );
    }
}
