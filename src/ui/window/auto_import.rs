// SPDX-License-Identifier: GPL-3.0-or-later

//! A card inserted while the app runs, or for which the system started it
//! (PLAN.md 4.1, D59): it is shown, and with the setting auto-import its
//! new shots are imported by themselves with the latest settings. Only when
//! there is nothing to ask; otherwise the card has a banner that says why.
//! Nothing is ever deleted.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;

use super::HarvestWindow;
use super::bar::selected_files;
use super::content::Scan;
use super::job::refused_text;
use super::shot_list::ShotList;
use crate::import::{Refused, empty_files};
use crate::portal;
use crate::sources::Source;

/// The cards inserted.
#[derive(Default)]
pub(crate) struct AutoImport {
    /// The card the system started the app for, until it is found.
    opened: RefCell<Option<PathBuf>>,
    /// The cards whose new shots are imported once they are read.
    waiting: RefCell<HashSet<PathBuf>>,
    /// The cards inserted that were looked at already: once is enough, also
    /// when the system tells of one that the app found by itself.
    known: RefCell<HashSet<PathBuf>>,
    /// Why the new shots of a card were not imported.
    refused: RefCell<HashMap<PathBuf, String>>,
}

/// Why nothing is imported by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asks {
    /// Another import or a deletion is under way.
    Busy,
    /// An import of the card is not finished.
    Unfinished,
    /// So many files have 0 bytes.
    Empty(usize),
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
            self.show_source_at(&card);
            self.card_inserted(&card);
        } else if self.imp().ready.get() {
            self.add_folder(path.to_owned());
        } else {
            self.imp().auto_import.opened.replace(Some(path.to_owned()));
        }
    }

    /// The cards mounted at the start are known: the one the app was started
    /// for is shown.
    pub(super) fn show_opened(&self) {
        if let Some(path) = self.imp().auto_import.opened.take() {
            self.open_card(&path);
        }
    }

    /// The card at `path` was inserted: its new shots are imported once it
    /// is read, when that is set.
    pub(super) fn card_inserted(&self, path: &Path) {
        let auto = &self.imp().auto_import;
        if !self.settings().boolean("auto-import")
            || !auto.known.borrow_mut().insert(path.to_owned())
        {
            return;
        }
        auto.waiting.borrow_mut().insert(path.to_owned());
        self.import_by_itself(path);
    }

    /// The card at `path` was removed.
    pub(super) fn forget_card(&self, path: &Path) {
        let auto = &self.imp().auto_import;
        auto.waiting.borrow_mut().remove(path);
        auto.known.borrow_mut().remove(path);
        auto.refused.borrow_mut().remove(path);
    }

    /// Imports the new shots of the card at `path`, if that is what it
    /// waits for and it is read.
    pub(super) fn import_by_itself(&self, path: &Path) {
        let imp = self.imp();
        let auto = &imp.auto_import;
        if !auto.waiting.borrow().contains(path) {
            return;
        }
        let read: Option<(Source, Rc<ShotList>)> = (imp.sources.borrow().iter())
            .find(|e| e.source.path == path)
            .and_then(|e| match &e.scan {
                Some(Scan::Done { list, .. }) => Some((e.source.clone(), list.clone())),
                _ => None,
            });
        let Some((source, list)) = read else {
            return;
        };
        auto.waiting.borrow_mut().remove(path);
        // As the scan left them: only the new ones (D46, D48).
        let (files, _) = selected_files(list.shots(), &list.selection());
        if files == 0 {
            return;
        }
        let empty = {
            let selection = list.selection();
            let shots = list.shots().iter().enumerate();
            let selected = shots.filter(|(i, _)| selection.is_selected(*i));
            empty_files(selected.flat_map(|(_, shot)| shot.files())).len()
        };
        let asks = what_asks(
            self.import_is_running() || self.deletes_or_settles(),
            self.unfinished_of(&source).is_some(),
            empty,
        );
        match asks {
            Some(asks) => self.refuse_to_import(path, &asks_text(asks)),
            None => self.start_import_of(&source, &list),
        }
    }

    /// The engine did not start the import of the card at `path`.
    pub(super) fn auto_import_refused(&self, path: &Path, refused: &Refused) {
        self.refuse_to_import(path, &refused_text(refused));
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
    }

    /// The banner over the shots of the source at `path`.
    pub(super) fn show_auto_import(&self, path: &Path) {
        let banner = &self.imp().auto_banner;
        let refused = self.imp().auto_import.refused.borrow();
        let text = refused.get(path);
        // Hidden, not only folded: a screen reader would read its text.
        banner.set_visible(text.is_some());
        banner.set_revealed(text.is_some());
        if let Some(text) = text {
            banner.set_title(&glib::markup_escape_text(text));
        }
    }
}

/// What has to be asked before an import, the first of it.
fn what_asks(busy: bool, unfinished: bool, empty: usize) -> Option<Asks> {
    if busy {
        Some(Asks::Busy)
    } else if unfinished {
        Some(Asks::Unfinished)
    } else {
        (empty > 0).then_some(Asks::Empty(empty))
    }
}

fn asks_text(asks: Asks) -> String {
    match asks {
        Asks::Busy => gettext("Another import or a deletion is under way."),
        Asks::Unfinished => gettext("An earlier import from this card is not finished."),
        Asks::Empty(n) => ngettext(
            "{n} file has 0 bytes, usually a sign of a damaged card.",
            "{n} files have 0 bytes, usually a sign of a damaged card.",
            u32::try_from(n).unwrap_or(u32::MAX),
        )
        .replace("{n}", &n.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_imported_by_itself_when_there_is_something_to_ask() {
        assert_eq!(what_asks(false, false, 0), None);
        assert_eq!(what_asks(true, false, 0), Some(Asks::Busy));
        assert_eq!(what_asks(false, true, 0), Some(Asks::Unfinished));
        assert_eq!(what_asks(false, false, 2), Some(Asks::Empty(2)));
        assert_eq!(what_asks(true, true, 2), Some(Asks::Busy));
    }

    #[test]
    fn each_reason_has_a_text_of_its_own() {
        let texts = [Asks::Busy, Asks::Unfinished, Asks::Empty(1), Asks::Empty(2)].map(asks_text);
        for (n, text) in texts.iter().enumerate() {
            assert!(!text.contains('{'), "{text}");
            assert!(!texts[..n].contains(text), "{text}");
        }
    }
}
