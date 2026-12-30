// SPDX-License-Identifier: GPL-3.0-or-later

//! A card inserted while the app runs, or for which the system started it
//! (PLAN.md 4.1, D59): it is shown, and with the setting auto-import its
//! new shots are imported by themselves with the latest settings. Only when
//! there is nothing to ask; otherwise the card has a banner that says why.
//! One inserted during an import, a deletion or a rename waits for its
//! turn, with a banner that says what for (D77, D110). Nothing is ever
//! deleted. An iPhone is only shown: it is plugged in to be charged too
//! (D104).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;

use super::HarvestWindow;
use super::bar::{files_of_selected, selected_files};
use super::content::Scan;
use super::job::refused_text;
use super::shot_list::ShotList;
use crate::import::{Refused, badly_named_files, empty_files};
use crate::portal;
use crate::sources::{self, Source};
use crate::ui::count;
use crate::ui::import_panel::badly_named_text;

mod queue;
use queue::{Doing, Queue, Wait};

/// The cards inserted.
#[derive(Default)]
pub(crate) struct AutoImport {
    /// What the system started the app for, until the cards mounted at the
    /// start are known.
    opened: RefCell<Option<Opened>>,
    /// The window says what to do with a camera that is not read, until a
    /// source is shown.
    camera: Cell<bool>,
    /// The cards whose new shots are imported by themselves, each in its
    /// turn.
    queue: RefCell<Queue>,
    /// The cards inserted that were looked at already: once is enough, also
    /// when the system tells of one that the app found by itself.
    known: RefCell<HashSet<PathBuf>>,
    /// Why the new shots of a card were not imported.
    refused: RefCell<HashMap<PathBuf, String>>,
    /// The cards that were in before the app started, but the one it was
    /// started for, until an import of them starts or they are removed.
    at_start: RefCell<HashSet<PathBuf>>,
}

enum Opened {
    Card(PathBuf),
    /// A camera over PTP.
    Camera,
}

/// Why nothing is imported by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Asks {
    /// An import of the card is not finished.
    Unfinished,
    /// So many files have 0 bytes.
    Empty(usize),
    /// The files with these names, not in UTF-8, cannot be imported.
    BadlyNamed(Vec<String>),
}

impl HarvestWindow {
    /// The system started the app for the card at `path`, or told it of one:
    /// the window shows it.
    pub(crate) fn open_card(&self, path: &Path) {
        // A card is listed by its own path; a folder of the portal is read
        // where the sandbox has it.
        let card = portal::host_path(path);
        let listed = (self.imp().sources.borrow().iter())
            .any(|e| e.source.is_card() && e.source.path == card);
        if listed {
            self.imp().auto_import.at_start.borrow_mut().remove(&card);
            self.show_source_at(&card);
            self.card_inserted(&card);
        } else if self.imp().ready.get() {
            self.add_folder(path.to_owned());
        } else {
            self.imp()
                .auto_import
                .opened
                .replace(Some(Opened::Card(path.to_owned())));
        }
    }

    /// The system started the app for a camera over PTP: nothing is read from
    /// it, and the window says to switch it to USB storage.
    pub(crate) fn open_camera(&self) {
        let auto_import = &self.imp().auto_import;
        if self.imp().ready.get() {
            auto_import.camera.set(true);
            self.show_no_source();
        } else {
            auto_import.opened.replace(Some(Opened::Camera));
        }
    }

    /// The window says what to do with a camera, when no source is shown.
    pub(super) fn is_told_of_camera(&self) -> bool {
        self.imp().auto_import.camera.get()
    }

    /// A source is shown in the place of what to do with a camera.
    pub(super) fn forget_camera(&self) {
        self.imp().auto_import.camera.set(false);
    }

    /// The cards mounted at the start are known: what the app was started for
    /// is shown.
    pub(super) fn show_opened(&self) {
        match self.imp().auto_import.opened.take() {
            Some(Opened::Card(path)) => self.open_card(&path),
            Some(Opened::Camera) => self.open_camera(),
            None => {}
        }
    }

    /// The source at `path` is an iPhone: nothing is imported from it by
    /// itself, nor offered to be (D104).
    fn is_phone_at(&self, path: &Path) -> bool {
        (self.imp().sources.borrow().iter()).any(|e| e.source.is_phone() && e.source.path == path)
    }

    /// The card at `path` was found before the window was ready.
    pub(super) fn found_at_start(&self, path: &Path) {
        if self.is_phone_at(path) {
            return;
        }
        (self.imp().auto_import.at_start.borrow_mut()).insert(path.to_owned());
    }

    /// “Import” of the banner of a card that was in before the app started:
    /// its new shots are imported as by themselves now, in its turn (D77).
    pub(super) fn import_new_of_shown(&self) {
        let Some(path) = self.shown_source().map(|source| source.path) else {
            return;
        };
        let auto = &self.imp().auto_import;
        auto.at_start.borrow_mut().remove(&path);
        auto.refused.borrow_mut().remove(&path);
        auto.known.borrow_mut().insert(path.clone());
        auto.queue.borrow_mut().insert(path);
        self.import_next();
        self.update_content();
    }

    /// The card at `path` was inserted: its new shots are imported in its
    /// turn, when that is set.
    pub(super) fn card_inserted(&self, path: &Path) {
        let auto = &self.imp().auto_import;
        if !self.settings().boolean("auto-import")
            || self.is_phone_at(path)
            || !auto.known.borrow_mut().insert(path.to_owned())
        {
            return;
        }
        auto.queue.borrow_mut().insert(path.to_owned());
        self.import_next();
        // One that has to wait says what for.
        self.update_content();
    }

    /// The card at `path` was removed.
    pub(super) fn forget_card(&self, path: &Path) {
        let auto = &self.imp().auto_import;
        auto.queue.borrow_mut().remove(path);
        auto.known.borrow_mut().remove(path);
        auto.refused.borrow_mut().remove(path);
        auto.at_start.borrow_mut().remove(path);
    }

    /// The setting changed: turned off, no card waits to be imported by
    /// itself any more.
    pub(super) fn auto_import_changed(&self) {
        if !self.settings().boolean("auto-import") {
            self.imp().auto_import.queue.borrow_mut().clear();
        }
        // A card in before the start offers its new shots, or no more.
        self.update_content();
    }

    /// What the window is at, for the cards that wait.
    fn doing(&self) -> Doing {
        if self.import_is_running() {
            Doing::Importing
        } else if self.deletion_is_running() {
            Doing::Deleting
        } else if self.files_are_renamed() {
            Doing::Renaming
        } else if self.job_source().is_some() {
            Doing::Summary
        } else {
            Doing::Nothing
        }
    }

    /// The first card that waits has its turn, unless the window is at
    /// what the cards wait for: it is shown, whatever view the window is
    /// at, and its new shots are imported once it is read (D77).
    pub(super) fn import_next(&self) {
        let turn = self.imp().auto_import.queue.borrow_mut().turn(self.doing());
        let Some((path, starts)) = turn else {
            return;
        };
        if starts {
            self.show_and_read(&path);
        }
        self.import_by_itself(&path);
    }

    /// Imports the new shots of the card at `path`, whose turn it is, once
    /// it is read; then, or with none imported, the next card has its turn.
    fn import_by_itself(&self, path: &Path) {
        let imp = self.imp();
        let read: Option<(Source, Rc<ShotList>)> = {
            let sources = imp.sources.borrow();
            match (sources.iter().find(|e| e.source.path == path)).map(|e| (&e.source, &e.scan)) {
                Some((source, Some(Scan::Done { list, .. }))) => {
                    Some((source.clone(), list.clone()))
                }
                // Its turn goes on once it is read.
                Some((_, Some(Scan::Running { .. }) | None)) => return,
                // It cannot be read, which its page says, or is gone.
                Some((_, Some(Scan::Failed(_)))) | None => None,
            }
        };
        // What deletions broken off left is being settled, also because
        // of this card: it is imported once that is written down. A card
        // that is to go by itself is ejected first.
        if read.is_some() && (self.settles() || self.ejects_after().is_some()) {
            return;
        }
        imp.auto_import.queue.borrow_mut().remove(path);
        if let Some((source, list)) = read
            && self.imports_by_itself(&source, &list)
        {
            return;
        }
        self.import_next();
    }

    /// Starts the import of the new shots of `source`, read into `list`;
    /// false with no new shot, or with something to ask, which the banner
    /// of the card says then.
    fn imports_by_itself(&self, source: &Source, list: &ShotList) -> bool {
        // As the scan left them: only the new ones (D46, D48).
        let (files, _) = selected_files(list.shots(), &list.selection());
        if files == 0 {
            return false;
        }
        let (empty, badly_named) = {
            let selection = list.selection();
            let selected = || files_of_selected(list.shots(), &selection);
            (empty_files(selected()).len(), badly_named_files(selected()))
        };
        match what_asks(self.unfinished_of(source).is_some(), empty, badly_named) {
            Some(asks) => {
                self.refuse_to_import(&source.path, &asks_text(asks));
                false
            }
            None => {
                self.start_import_of(source, list);
                true
            }
        }
    }

    /// An import from `source` ended, and its summary is open. With cards
    /// waiting, one that goes on `at_once` makes way for the first of them:
    /// its summary is left, and is in the Log. After any other they wait
    /// until its summary is closed (D77).
    pub(super) fn cards_after_import(
        &self,
        source: &Path,
        at_once: bool,
        import: i64,
        label: &str,
    ) {
        let queue = &self.imp().auto_import.queue;
        // The one imported from has no import to wait for.
        queue.borrow_mut().remove(source);
        queue.borrow_mut().import_ended(at_once);
        if queue.borrow().is_empty() {
            return;
        }
        if at_once {
            self.leave_summary_to_cards();
            self.toast_finished(import, label);
            self.import_next();
        }
        // They say what they wait for now.
        self.update_content();
    }

    /// The import `import` from the card `card` ended without problems and
    /// made way for a card that waited, so its summary is not shown: a
    /// toast says so, and its button shows the import in the Log (D77).
    fn toast_finished(&self, import: i64, card: &str) {
        // Translators: {card} is the name of a card; its summary is not
        // shown, the import of the next card starts.
        let title = gettext("Import from {card} finished").replace("{card}", card);
        let toast = adw::Toast::builder()
            .title(title)
            .use_markup(false)
            // Translators: the button of that toast, which shows the import in the Log.
            .button_label(gettext("_Show"))
            .action_name("app.show-import")
            .action_target(&import.to_variant())
            .build();
        self.imp().toast_overlay.add_toast(toast);
    }

    /// A deletion ended, `clean` when it deleted all it was to: the cards
    /// that waited for it go on, after any other end once the summary that
    /// is open is closed (D77).
    pub(super) fn cards_after_deletion(&self, clean: bool) {
        let queue = &self.imp().auto_import.queue;
        queue.borrow_mut().deletion_ended(clean);
        self.import_next();
        self.update_content();
    }

    /// Why the new shots of the card at `path` were not imported by
    /// themselves (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(super) fn refusal_of(&self, path: &Path) -> Option<String> {
        self.imp().auto_import.refused.borrow().get(path).cloned()
    }

    /// The card at `path` is read and its new shots wait to be imported by
    /// themselves (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(super) fn waits_to_import(&self, path: &Path) -> bool {
        let imp = self.imp();
        let read = (imp.sources.borrow().iter())
            .any(|e| e.source.path == path && matches!(e.scan, Some(Scan::Done { .. })));
        read && imp.auto_import.queue.borrow().contains(path)
    }

    /// The engine did not start the import of the card at `path`.
    pub(super) fn auto_import_refused(&self, path: &Path, refused: &Refused) {
        let why = match refused {
            Refused::NoAccess(destination) => no_access_text(destination),
            refused => refused_text(refused),
        };
        self.refuse_to_import(path, &why);
    }

    fn refuse_to_import(&self, path: &Path, why: &str) {
        glib::g_message!("harvest", "not imported automatically: {why}");
        // Translators: {why} is a whole sentence.
        let text = gettext("Not imported automatically. {why}").replace("{why}", why);
        let refused = &self.imp().auto_import.refused;
        refused.borrow_mut().insert(path.to_owned(), text);
        self.update_content();
    }

    /// An import of the card at `path` started: there is nothing to say.
    pub(super) fn forget_refusal(&self, path: &Path) {
        self.imp().auto_import.refused.borrow_mut().remove(path);
        self.imp().auto_import.at_start.borrow_mut().remove(path);
    }

    /// The banner over the shots of the source at `path`: why its new shots
    /// were not imported by themselves, or what it waits for.
    pub(super) fn show_auto_import(&self, path: &Path) {
        let auto = &self.imp().auto_import;
        let banner = &self.imp().auto_banner;
        let refused = auto.refused.borrow().get(path).cloned();
        let text = refused.or_else(|| {
            let wait = auto.queue.borrow().wait_of(path, self.doing());
            wait.map(wait_text)
        });
        // The new shots are offered (D77) with the import by itself on, for
        // a card that was in before the app started and is not the one it
        // was started for, while it is not imported.
        let offered = text.is_none()
            && self.settings().boolean("auto-import")
            && auto.at_start.borrow().contains(path)
            && self.new_shots_of(path) > 0
            && !self.job_source().is_some_and(|(source, _)| source == path);
        let text = text.or_else(|| offered.then(|| self.new_photos_text(path)));
        // Hidden, not only folded: a screen reader would read its text.
        banner.set_visible(text.is_some());
        banner.set_revealed(text.is_some());
        if let Some(text) = text {
            banner.set_title(&glib::markup_escape_text(&text));
        }
        // Translators: the button of the banner of a card that was in the
        // reader before the app started; it imports its new shots.
        let button = offered.then(|| gettext("_Import"));
        banner.set_button_label(button.as_deref());
        banner.set_action_name(offered.then_some("win.import-new"));
    }

    /// The new shots of the source at `path`, as it was read.
    pub(super) fn new_shots_of(&self, path: &Path) -> usize {
        let sources = self.imp().sources.borrow();
        let entry = sources.iter().find(|e| e.source.path == path);
        match entry.and_then(|e| e.scan.as_ref()) {
            Some(Scan::Done { list, .. }) => list.shots().iter().filter(|s| !s.imported()).count(),
            _ => 0,
        }
    }

    /// “New photos on LUMIX”, with the name of the card as the sidebar has it.
    fn new_photos_text(&self, path: &Path) -> String {
        let sources = self.imp().sources.borrow();
        let name = (sources.iter().find(|e| e.source.path == path))
            .map(|e| e.source.name.clone())
            .unwrap_or_default();
        // Translators: the title of a banner over the shots of a card that
        // was in the reader before the app started; {card} is its name.
        gettext("New photos on {card}").replace("{card}", &name)
    }
}

/// What has to be asked before an import, the first of it.
fn what_asks(unfinished: bool, empty: usize, badly_named: Vec<String>) -> Option<Asks> {
    if unfinished {
        Some(Asks::Unfinished)
    } else if empty > 0 {
        Some(Asks::Empty(empty))
    } else {
        (!badly_named.is_empty()).then_some(Asks::BadlyNamed(badly_named))
    }
}

/// What the banner of a card that waits says.
fn wait_text(wait: Wait) -> String {
    match wait {
        Wait::Import => gettext("Waiting for the current import to finish"),
        Wait::Deletion => gettext("Waiting for the current deletion to finish"),
        Wait::Rename => gettext("Waiting for the current rename to finish"),
        Wait::Summary => gettext("Waiting for the import summary to be closed"),
    }
}

/// What the banner of a card says of a destination the sandbox has no access
/// to: in a narrow window it has room for three lines.
fn no_access_text(destination: &Path) -> String {
    gettext(
        // Translators: in Flatpak, after “Not imported automatically.”;
        // {path} is the destination folder, such as “~/Pictures”.
        "Harvest has no access to {path}: choose the destination folder again.",
    )
    .replace(
        "{path}",
        &sources::display_path(destination, &glib::home_dir()),
    )
}

fn asks_text(asks: Asks) -> String {
    match asks {
        Asks::Unfinished => gettext("An earlier import from this card is not finished."),
        Asks::Empty(n) => ngettext(
            "{n} file has 0 bytes, usually a sign of a damaged card.",
            "{n} files have 0 bytes, usually a sign of a damaged card.",
            count(n),
        )
        .replace("{n}", &n.to_string()),
        Asks::BadlyNamed(names) => badly_named_text(&names),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_imported_by_itself_when_there_is_something_to_ask() {
        let odd = || vec!["100/\u{fffd}d.JPG".to_owned()];
        assert_eq!(what_asks(false, 0, vec![]), None);
        assert_eq!(what_asks(true, 0, vec![]), Some(Asks::Unfinished));
        assert_eq!(what_asks(false, 2, odd()), Some(Asks::Empty(2)));
        assert_eq!(what_asks(true, 2, odd()), Some(Asks::Unfinished));
        assert_eq!(what_asks(false, 0, odd()), Some(Asks::BadlyNamed(odd())));
    }

    #[test]
    fn each_reason_has_a_text_of_its_own() {
        let name = "P\u{fffd}.JPG";
        let texts = [
            Asks::Unfinished,
            Asks::Empty(1),
            Asks::Empty(2),
            Asks::BadlyNamed(vec![name.into()]),
        ]
        .map(asks_text);
        for (n, text) in texts.iter().enumerate() {
            assert!(!text.contains('{'), "{text}");
            assert!(!texts[..n].contains(text), "{text}");
        }
        assert!(texts[3].contains(name), "{}", texts[3]);
    }

    #[test]
    fn a_card_that_waits_says_what_for() {
        assert_eq!(
            [Wait::Import, Wait::Deletion, Wait::Rename, Wait::Summary].map(wait_text),
            [
                "Waiting for the current import to finish",
                "Waiting for the current deletion to finish",
                "Waiting for the current rename to finish",
                "Waiting for the import summary to be closed"
            ]
        );
    }
}
